use super::audio_decode::{Decode, Pcm};
use fastframe_shell::Waker;
use gramwave_application::{
    AppError,
    ports::{PlaybackEvent, PlayerBackend, PlayerCommand, PlayerSnapshot, QueuedPlayback},
    tasks::RequestId,
};
use rodio::{CpalErrorKind, DeviceSinkBuilder, Source, mixer::Mixer};
use std::{
    fs::File,
    num::{NonZeroU16, NonZeroU32},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::Semaphore};
use tokio_util::sync::CancellationToken;

mod resample;

type OutputFormat = (NonZeroU16, NonZeroU32);

const POLL: Duration = Duration::from_millis(10);
const OUTPUT_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub(crate) struct Player {
    messages: mpsc::Sender<Message>,
    worker: Option<thread::JoinHandle<()>>,
    generation: Arc<AtomicU64>,
    next_epoch: Arc<AtomicU64>,
    events: mpsc::Receiver<(u64, PlaybackEvent)>,
    snapshot: Arc<Mutex<(u64, PlayerSnapshot, bool)>>,
}

enum Message {
    Command(u64, u64, PlayerCommand),
    Ready(u64, Prepared),
    Failed(u64, String),
    OutputError(u64, CpalErrorKind, String),
    Shutdown,
}

struct OpenAttempt<T> {
    id: u64,
    started: Instant,
    result: mpsc::Receiver<Result<(Mixer, OutputFormat, T), String>>,
    worker: thread::JoinHandle<()>,
}

fn start_open<T, F>(
    id: u64,
    messages: mpsc::Sender<Message>,
    open: Arc<Mutex<F>>,
) -> Result<OpenAttempt<T>, String>
where
    T: Send + 'static,
    F: FnMut(mpsc::Sender<Message>, u64) -> Result<(Mixer, OutputFormat, T), String>
        + Send
        + 'static,
{
    let started = Instant::now();
    let (send, result) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("gramwave-audio-open".into())
        .spawn(move || {
            let result = (open.lock().unwrap())(messages, id);
            let _ = send.send(result);
        })
        .map_err(|error| error.to_string())?;
    Ok(OpenAttempt {
        id,
        started,
        result,
        worker,
    })
}

fn output_error_callback(
    messages: mpsc::Sender<Message>,
    sink_id: u64,
) -> impl FnMut(rodio::cpal::Error) + Clone + Send + 'static {
    let mut report = Some(messages);
    move |error| {
        if !matches!(
            error.kind(),
            CpalErrorKind::Xrun | CpalErrorKind::DeviceChanged
        ) && let Some(messages) = report.take()
        {
            let _ = messages.send(Message::OutputError(
                sink_id,
                error.kind(),
                error.to_string(),
            ));
        }
    }
}

fn take_deferred_load(commands: &mut Vec<Message>) -> Option<Message> {
    let index = commands.iter().position(|message| {
        matches!(message, Message::Command(_, _, PlayerCommand::Load { .. }))
    })?;
    Some(commands.remove(index))
}

impl Player {
    pub(crate) fn new(wake: Waker, runtime: Handle) -> Result<Self, String> {
        Self::start(wake, runtime, true, |messages, sink_id| {
            // shortcut: restore from_default_device() once PipeWire a2386d0f reaches supported systems and removes the cold-probe delay.
            #[cfg(target_os = "linux")]
            let mut output = {
                use rodio::cpal::traits::HostTrait;
                let selection = Instant::now();
                let device = rodio::cpal::default_host()
                    .default_output_device()
                    .ok_or_else(|| "No default audio output device".to_owned())?;
                eprintln!(
                    "timestamp_unix_ms={} component=audio operation=select_output_device outcome=ready elapsed_ms={}",
                    unix_ms(),
                    selection.elapsed().as_millis()
                );
                let started = Instant::now();
                match DeviceSinkBuilder::default()
                    .with_device(device.clone())
                    .with_channels(NonZeroU16::new(2).unwrap())
                    .with_sample_rate(NonZeroU32::new(48_000).unwrap())
                    .with_sample_format(rodio::cpal::SampleFormat::F32)
                    .with_error_callback(output_error_callback(messages.clone(), sink_id))
                    .open_stream()
                {
                    Ok(output) => {
                        eprintln!(
                            "timestamp_unix_ms={} component=audio operation=open_preferred_output outcome=ready elapsed_ms={}",
                            unix_ms(),
                            started.elapsed().as_millis()
                        );
                        output
                    }
                    Err(_) => {
                        eprintln!(
                            "timestamp_unix_ms={} component=audio operation=open_preferred_output outcome=failed elapsed_ms={} error_kind=unsupported_preferred_config",
                            unix_ms(),
                            started.elapsed().as_millis()
                        );
                        let probe = Instant::now();
                        let builder = DeviceSinkBuilder::from_device(device).map_err(|_| {
                            "Could not inspect default audio output device".to_owned()
                        })?;
                        eprintln!(
                            "timestamp_unix_ms={} component=audio operation=probe_output_config outcome=ready elapsed_ms={}",
                            unix_ms(),
                            probe.elapsed().as_millis()
                        );
                        let fallback = Instant::now();
                        let output = builder
                            .with_error_callback(output_error_callback(messages, sink_id))
                            .open_sink_or_fallback()
                            .map_err(|_| "Could not open default audio output device".to_owned())?;
                        eprintln!(
                            "timestamp_unix_ms={} component=audio operation=open_fallback_output outcome=ready elapsed_ms={}",
                            unix_ms(),
                            fallback.elapsed().as_millis()
                        );
                        output
                    }
                }
            };
            #[cfg(not(target_os = "linux"))]
            let mut output = {
                let probe = Instant::now();
                let builder = DeviceSinkBuilder::from_default_device().map_err(|_| {
                    eprintln!("timestamp_unix_ms={} component=audio operation=probe_output_config outcome=failed elapsed_ms={} error_kind=device_probe_failed", unix_ms(), probe.elapsed().as_millis());
                    "Could not inspect default audio output device".to_owned()
                })?;
                eprintln!(
                    "timestamp_unix_ms={} component=audio operation=probe_output_config outcome=ready elapsed_ms={}",
                    unix_ms(),
                    probe.elapsed().as_millis()
                );
                let started = Instant::now();
                let output = builder
                    .with_error_callback(output_error_callback(messages, sink_id))
                    .open_sink_or_fallback()
                    .map_err(|_| "Could not open default audio output device".to_owned())?;
                eprintln!(
                    "timestamp_unix_ms={} component=audio operation=open_output_stream outcome=ready elapsed_ms={}",
                    unix_ms(),
                    started.elapsed().as_millis()
                );
                output
            };
            output.log_on_drop(false);
            let format = (
                output.config().channel_count(),
                output.config().sample_rate(),
            );
            Ok((output.mixer().clone(), format, output))
        })
    }

    #[cfg(test)]
    pub(super) fn with_test_mixer(
        runtime: Handle,
        mixer: Mixer,
        format: OutputFormat,
    ) -> Result<Self, String> {
        Self::start(Waker::default(), runtime, false, move |_, _| {
            Ok((mixer.clone(), format, ()))
        })
    }

    fn start<T: Send + 'static>(
        wake: Waker,
        runtime: Handle,
        lazy_open: bool,
        mut open: impl FnMut(mpsc::Sender<Message>, u64) -> Result<(Mixer, OutputFormat, T), String>
        + Send
        + 'static,
    ) -> Result<Self, String> {
        let (messages, input) = mpsc::channel();
        let (notify, events) = mpsc::channel();
        let worker_messages = messages.clone();
        let snapshot = Arc::new(Mutex::new((0, PlayerSnapshot::default(), true)));
        let values = snapshot.clone();
        let generation = Arc::new(AtomicU64::new(0));
        let next_epoch = Arc::new(AtomicU64::new(0));
        let playback_generation = generation.clone();
        let playback_next_epoch = next_epoch.clone();
        let worker = thread::Builder::new()
            .name("gramwave-audio".into())
            .spawn(move || {
                let (mixer, format, sink) = if lazy_open {
                        let format = (
                            NonZeroU16::new(2).unwrap(),
                            NonZeroU32::new(48_000).unwrap(),
                        );
                        let (mixer, _) = rodio::mixer::mixer(format.0, format.1);
                        (mixer, format, None)
                    } else {
                        match open(worker_messages.clone(), 0) {
                            Ok((mixer, format, sink)) => (mixer, format, Some(sink)),
                            Err(_) => {
                                eprintln!("timestamp_unix_ms={} component=audio operation=open_output outcome=failed error_kind=device_open_failed", unix_ms());
                                return;
                            }
                        }
                    };
                Owner::new(
                    mixer,
                    format,
                    runtime,
                    worker_messages,
                    playback_generation,
                    playback_next_epoch,
                )
                .run(input, notify, values, wake, sink, open);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            messages,
            worker: Some(worker),
            generation,
            next_epoch,
            events,
            snapshot,
        })
    }
}

impl PlayerBackend for Player {
    fn prepares_streamed_next(&self) -> bool {
        true
    }

    fn command(&self, command: PlayerCommand) -> Result<(), AppError> {
        match &command {
            PlayerCommand::Load { path, .. } if path.contains('\0') => {
                return Err(AppError::Player("Invalid media path".into()));
            }
            PlayerCommand::Seek(seconds) if !seconds.is_finite() => {
                return Err(AppError::Player("Invalid seek position".into()));
            }
            PlayerCommand::Speed(speed) if !speed.is_finite() || !(0.5..=2.5).contains(speed) => {
                return Err(AppError::Player("Invalid playback speed".into()));
            }
            _ => {}
        }
        let generation = match command {
            PlayerCommand::Load { .. } | PlayerCommand::Seek(_) | PlayerCommand::Stop => {
                self.generation.fetch_add(1, Relaxed) + 1
            }
            _ => self.generation.load(Relaxed),
        };
        let next_epoch = if matches!(
            command,
            PlayerCommand::QueueNext(_) | PlayerCommand::QueueNextPending
        ) {
            self.next_epoch.fetch_add(1, Relaxed) + 1
        } else {
            self.next_epoch.load(Relaxed)
        };
        self.messages
            .send(Message::Command(generation, next_epoch, command))
            .map_err(|_| AppError::Player("Audio output is closed".into()))
    }

    fn drain(&self) -> Vec<PlaybackEvent> {
        let generation = self.generation.load(Relaxed);
        self.events
            .try_iter()
            .filter_map(|(id, event)| (id == generation).then_some(event))
            .collect()
    }

    fn snapshot(&self) -> PlayerSnapshot {
        let (generation, mut snapshot, _) = *self.snapshot.lock().unwrap();
        if generation != self.generation.load(Relaxed) {
            snapshot.checkpoint_position = None;
            snapshot.buffering = false;
        }
        snapshot
    }

    fn is_idle(&self) -> bool {
        let (generation, _, idle) = *self.snapshot.lock().unwrap();
        idle && generation == self.generation.load(Relaxed)
    }

    fn shutdown(&mut self, timeout: Duration) -> Result<(), AppError> {
        let _ = self.messages.send(Message::Shutdown);
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        let start = std::time::Instant::now();
        while !worker.is_finished() {
            if start.elapsed() >= timeout {
                return Err(AppError::Timeout("Audio shutdown"));
            }
            thread::sleep(Duration::from_millis(2));
        }
        worker
            .join()
            .map_err(|_| AppError::Player("Audio thread panicked".into()))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.messages.send(Message::Shutdown);
    }
}

struct Owner {
    output: rtrb::Producer<OutputTrack>,
    retired: rtrb::Consumer<OutputTrack>,
    format: OutputFormat,
    next_epoch: u64,
    runtime: Handle,
    messages: mpsc::Sender<Message>,
    slots: Arc<Semaphore>,
    generation: u64,
    serial: u64,
    controls: Arc<Controls>,
    current: Option<Track>,
    current_queued: Option<QueuedPlayback>,
    next: Option<(QueuedPlayback, Track)>,
    promoting: Option<(RequestId, u64)>,
    resolving_next: bool,
    recovered_output: bool,
    snapshot: PlayerSnapshot,
}

struct Track {
    id: u64,
    path: String,
    cancel: CancellationToken,
    prepared: Option<Prepared>,
    seeking: bool,
    checkpoint: Option<f64>,
    promote: Option<CancellationToken>,
    file: Option<Arc<File>>,
}

impl Drop for Track {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Prepared {
    source: Option<Buffered>,
    pcm: Pcm,
    duration: f64,
    progress: Arc<Progress>,
    file: Option<Arc<File>>,
}

#[derive(Default)]
struct Progress {
    /// Source timeline time emitted to the device, in nanoseconds.
    played: AtomicU64,
    eof: AtomicBool,
    drained: AtomicBool,
    starved: AtomicBool,
}

struct Controls {
    generation: Arc<AtomicU64>,
    next_epoch: Arc<AtomicU64>,
    paused: AtomicBool,
    volume: AtomicU32,
    speed: Arc<AtomicU32>,
    promote: AtomicU64,
}

struct Buffered {
    cancel: CancellationToken,
    progress: Arc<Progress>,
    ring: rtrb::Consumer<f32>,
    timing: rtrb::Consumer<u64>,
}

struct OutputTrack {
    id: u64,
    generation: u64,
    next_epoch: Option<u64>,
    audio: Buffered,
}

struct Output {
    incoming: rtrb::Consumer<OutputTrack>,
    retired: rtrb::Producer<OutputTrack>,
    current: Option<OutputTrack>,
    next: Option<OutputTrack>,
    format: OutputFormat,
    controls: Arc<Controls>,
    remaining: u16,
    play_frame: bool,
}

impl Output {
    fn begin_frame(&mut self) -> bool {
        let generation = self.controls.generation.load(Relaxed);
        let epoch = self.controls.next_epoch.load(Relaxed);
        let promote = self
            .controls
            .promote
            .load(std::sync::atomic::Ordering::Acquire);
        let valid = |track: &OutputTrack| {
            track.generation == generation
                && !track.audio.cancel.is_cancelled()
                && track.next_epoch.is_none_or(|candidate| candidate == epoch)
        };
        if self.current.as_ref().is_some_and(|track| !valid(track)) {
            let _ = self.retired.push(self.current.take().unwrap());
        }
        if self.next.as_ref().is_some_and(|track| !valid(track)) {
            let _ = self.retired.push(self.next.take().unwrap());
        }
        while let Ok(track) = self.incoming.pop() {
            if valid(&track) {
                let slot = if track.next_epoch.is_some() {
                    &mut self.next
                } else {
                    &mut self.current
                };
                if let Some(old) = slot.replace(track) {
                    let _ = self.retired.push(old);
                }
            } else {
                let _ = self.retired.push(track);
            }
        }
        if self.controls.paused.load(Relaxed) {
            return false;
        }
        if promote != 0 {
            if self
                .current
                .as_ref()
                .is_some_and(|track| track.id != promote)
            {
                let _ = self.retired.push(self.current.take().unwrap());
            }
            if self.next.as_ref().is_some_and(|track| track.id == promote) {
                let mut next = self.next.take().unwrap();
                next.next_epoch = None;
                self.current = Some(next);
            }
        } else if let Some(current) = &self.current {
            let audio = &current.audio;
            if audio
                .progress
                .eof
                .load(std::sync::atomic::Ordering::Acquire)
                && audio.ring.is_empty()
            {
                audio.progress.drained.store(true, Relaxed);
                if let Some(mut next) = self.next.take() {
                    next.next_epoch = None;
                    let old = self.current.replace(next).unwrap();
                    let _ = self.retired.push(old);
                }
            }
        }
        self.current.as_ref().is_some_and(|track| {
            let ready = track.audio.ring.slots() >= usize::from(self.format.0.get())
                && track.audio.timing.slots() > 0;
            track.audio.progress.starved.store(!ready, Relaxed);
            ready
        })
    }
}

impl Iterator for Output {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.remaining == 0 {
            self.play_frame = self.begin_frame();
            self.remaining = self.format.0.get();
        }
        self.remaining -= 1;
        if self.play_frame {
            let audio = &mut self.current.as_mut().unwrap().audio;
            let sample = audio.ring.pop().expect("PCM frame was available");
            if self.remaining == 0 {
                let elapsed = audio.timing.pop().expect("PCM timing was available");
                audio.progress.played.fetch_add(elapsed, Relaxed);
            }
            Some(sample * f32::from_bits(self.controls.volume.load(Relaxed)))
        } else {
            Some(0.)
        }
    }
}

impl Source for Output {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZeroU16 {
        self.format.0
    }
    fn sample_rate(&self) -> NonZeroU32 {
        self.format.1
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

impl Owner {
    fn new(
        mixer: Mixer,
        format: OutputFormat,
        runtime: Handle,
        messages: mpsc::Sender<Message>,
        generation: Arc<AtomicU64>,
        next_epoch: Arc<AtomicU64>,
    ) -> Self {
        let controls = Arc::new(Controls {
            generation,
            next_epoch,
            paused: AtomicBool::new(false),
            volume: AtomicU32::new(1f32.to_bits()),
            speed: Arc::new(AtomicU32::new(1f32.to_bits())),
            promote: AtomicU64::new(0),
        });
        let (output, retired) = Self::connect_output(mixer, format, &controls);
        Self {
            output,
            retired,
            format,
            next_epoch: 0,
            runtime,
            messages,
            slots: Arc::new(Semaphore::new(2)),
            generation: 0,
            serial: 0,
            controls,
            current: None,
            current_queued: None,
            next: None,
            promoting: None,
            resolving_next: false,
            recovered_output: false,
            snapshot: PlayerSnapshot {
                volume: 100.,
                ..Default::default()
            },
        }
    }

    fn connect_output(
        mixer: Mixer,
        format: OutputFormat,
        controls: &Arc<Controls>,
    ) -> (rtrb::Producer<OutputTrack>, rtrb::Consumer<OutputTrack>) {
        let (output, incoming) = rtrb::RingBuffer::new(4);
        let (retire, retired) = rtrb::RingBuffer::new(8);
        mixer.add(Output {
            incoming,
            retired: retire,
            current: None,
            next: None,
            format,
            controls: controls.clone(),
            remaining: 0,
            play_frame: false,
        });
        (output, retired)
    }

    fn start(
        &mut self,
        path: String,
        seconds: f64,
        seeking: bool,
        mut file: Option<Arc<File>>,
        speculative: bool,
    ) -> Track {
        self.serial += 1;
        let id = self.serial;
        let cancel = CancellationToken::new();
        let job_cancel = cancel.clone();
        let promote = (speculative && path.starts_with("http://")).then(CancellationToken::new);
        let job_promote = promote.clone();
        let job_path = path.clone();
        let format = self.format;
        let messages = self.messages.clone();
        let runtime = self.runtime.clone();
        let slots = self.slots.clone();
        let speed = self.controls.speed.clone();
        self.runtime.spawn(async move {
            let slot = tokio::select! {
                biased;
                _ = job_cancel.cancelled() => return,
                slot = slots.acquire_owned() => slot.expect("audio semaphore stays open"),
            };
            let job = job_cancel.clone();
            let error_sender = messages.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                if job.is_cancelled() {
                    return Ok(());
                }
                if file.is_none() && !job_path.starts_with("http://") {
                    file = Some(Arc::new(File::open(&job_path).map_err(|e| e.to_string())?));
                }
                decode(
                    id,
                    &job_path,
                    seconds,
                    file,
                    runtime,
                    job,
                    job_promote,
                    format,
                    messages,
                    speed,
                )
            })
            .await;
            let error = match outcome {
                Ok(Ok(())) => return,
                Ok(Err(error)) => error,
                Err(error) => error.to_string(),
            };
            if !job_cancel.is_cancelled() {
                let _ = error_sender.send(Message::Failed(id, error));
            }
        });
        Track {
            id,
            path,
            cancel,
            prepared: None,
            seeking,
            checkpoint: None,
            promote,
            file: None,
        }
    }

    fn restart_current(
        &mut self,
        current: Track,
        position: f64,
        seeking: bool,
        checkpoint: Option<f64>,
    ) {
        current.cancel.cancel();
        let mut replacement = self.start(
            current.path.clone(),
            position,
            seeking,
            current.file.clone(),
            false,
        );
        replacement.file = current.file.clone();
        replacement.checkpoint = checkpoint;
        self.current = Some(replacement);
        if let Some((queued, _)) = self.next.take() {
            let next = self.start(queued.path.clone(), 0., false, None, true);
            self.next = Some((queued, next));
        }
        self.reset_position(position, self.snapshot.duration, seeking);
    }

    fn apply(&mut self, message: Message, events: &mut Vec<PlaybackEvent>) -> bool {
        match message {
            Message::Shutdown => return false,
            Message::Command(generation, next_epoch, command) => {
                self.set_generation(generation, events);
                match command {
                    PlayerCommand::Load { path, start_ms } => {
                        self.recovered_output = false;
                        self.current.take();
                        self.next.take();
                        self.resolving_next = false;
                        self.reset_position(start_ms as f64 / 1000., 0., start_ms != 0);
                        self.current =
                            Some(self.start(path, self.snapshot.position, false, None, false));
                    }
                    PlayerCommand::Seek(seconds) => {
                        if let Some(current) = self.current.take() {
                            let seconds = if self.snapshot.duration > 0. {
                                seconds.clamp(0., (self.snapshot.duration - 0.001).max(0.))
                            } else {
                                seconds.max(0.)
                            };
                            let checkpoint = self.checkpoint(&current);
                            self.restart_current(current, seconds, true, checkpoint);
                        }
                    }
                    PlayerCommand::Stop => {
                        self.current.take();
                        self.next.take();
                        self.resolving_next = false;
                        self.reset_position(0., 0., false);
                        events.push(PlaybackEvent::Stopped);
                    }
                    PlayerCommand::QueueNextPending => {
                        self.next_epoch = next_epoch;
                        self.next.take();
                        self.resolving_next = true;
                    }
                    PlayerCommand::QueueNext(next) => {
                        self.resolving_next = false;
                        self.next_epoch = next_epoch;
                        self.next.take();
                        if let Some(next) = next.filter(|_| self.current.is_some()) {
                            let track = self.start(next.path.clone(), 0., false, None, true);
                            self.next = Some((next, track));
                        }
                    }
                    PlayerCommand::PromoteNext {
                        request,
                        entry_id,
                        revision,
                    } => {
                        let matches = |next: &QueuedPlayback| {
                            next.entry_id == entry_id && next.revision == revision
                        };
                        if let Some((_, track)) =
                            self.next.as_ref().filter(|(next, _)| matches(next))
                        {
                            if let Some(promote) = &track.promote {
                                promote.cancel();
                            }
                            self.promoting = Some((request, track.id));
                            self.reset_position(0., 0., false);
                        } else if let Some(next) =
                            self.current_queued.as_ref().filter(|next| matches(next))
                        {
                            events.push(PlaybackEvent::NextPromoted(request, next.clone()));
                        } else {
                            events.push(PlaybackEvent::NextUnavailable(request));
                            return true;
                        }
                        self.controls.paused.store(false, Relaxed);
                        self.snapshot.paused = false;
                    }
                    PlayerCommand::Pause(paused) => {
                        self.controls.paused.store(paused, Relaxed);
                        self.snapshot.paused = paused;
                    }
                    PlayerCommand::Volume(volume) if volume.is_finite() => {
                        let volume = volume.clamp(0., 100.);
                        self.controls
                            .volume
                            .store((volume / 100.).to_bits(), Relaxed);
                        self.snapshot.volume = f64::from(volume);
                    }
                    PlayerCommand::Volume(_) => {}
                    PlayerCommand::Speed(speed) if speed.is_finite() => {
                        self.controls
                            .speed
                            .store(speed.clamp(0.5, 2.5).to_bits(), Relaxed);
                    }
                    PlayerCommand::Speed(_) => {}
                }
            }
            Message::Ready(id, prepared) => {
                if let Some(current) = self.current.as_mut().filter(|track| track.id == id) {
                    current.file = prepared.file.clone();
                    current.prepared = Some(prepared);
                    if !current.seeking {
                        events.push(PlaybackEvent::Loaded);
                    }
                } else if let Some((_, next)) = self.next.as_mut().filter(|(_, next)| next.id == id)
                {
                    next.prepared = Some(prepared);
                }
            }
            Message::Failed(id, error) => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|current| current.id == id && self.promoting.is_none())
                {
                    self.fail(error, events);
                } else if self.next.as_ref().is_some_and(|(_, next)| next.id == id) {
                    self.next.take();
                    if let Some((request, _)) = self.promoting.take() {
                        self.current.take();
                        self.current_queued = None;
                        events.push(PlaybackEvent::NextUnavailable(request));
                    }
                }
            }
            Message::OutputError(..) => unreachable!("output errors are handled by the sink owner"),
        }
        true
    }

    fn set_generation(&mut self, generation: u64, events: &mut Vec<PlaybackEvent>) {
        if generation != self.generation {
            events.clear();
            self.generation = generation;
            self.current_queued = None;
            self.promoting = None;
            self.controls.promote.store(0, Relaxed);
        }
    }

    fn checkpoint(&self, track: &Track) -> Option<f64> {
        track
            .prepared
            .as_ref()
            .and_then(|ready| {
                let played = ready.progress.played.load(Relaxed);
                (played > 0).then(|| ready.pcm.position + played as f64 / 1_000_000_000.)
            })
            .or(track.checkpoint)
    }

    fn fail(&mut self, error: String, events: &mut Vec<PlaybackEvent>) {
        let checkpoint = self
            .current
            .as_ref()
            .filter(|_| self.promoting.is_none())
            .and_then(|track| self.checkpoint(track));
        self.current.take();
        self.current_queued = None;
        self.next.take();
        self.promoting = None;
        self.resolving_next = false;
        self.reset_position(0., 0., false);
        events.push(PlaybackEvent::Failed {
            error: AppError::Player(error),
            checkpoint,
        });
    }

    fn reset_position(&mut self, position: f64, duration: f64, seeking: bool) {
        self.snapshot.position = position;
        self.snapshot.duration = duration;
        self.snapshot.seeking = seeking;
        self.snapshot.audio_position = None;
        self.snapshot.checkpoint_position = None;
    }

    fn reconcile_output(&mut self, events: &mut Vec<PlaybackEvent>) {
        if self
            .next
            .as_ref()
            .and_then(|(_, track)| track.prepared.as_ref())
            .is_some_and(|ready| ready.progress.played.load(Relaxed) != 0)
        {
            let (next, mut track) = self.next.take().unwrap();
            if let Some(promote) = &track.promote {
                promote.cancel();
            }
            track.file = track.prepared.as_ref().and_then(|ready| ready.file.clone());
            self.recovered_output = false;
            self.current = Some(track);
            self.current_queued = Some(next.clone());
            events.push(match self.promoting.take() {
                Some((request, _)) => PlaybackEvent::NextPromoted(request, next),
                None => PlaybackEvent::Advanced(next),
            });
        }
    }

    fn update(&mut self, events: &mut Vec<PlaybackEvent>) {
        while self.retired.pop().is_ok() {}
        self.reconcile_output(events);
        if self.promoting.is_none()
            && self
                .current
                .as_ref()
                .and_then(|track| track.prepared.as_ref())
                .is_some_and(|ready| ready.progress.drained.load(Relaxed))
        {
            if let Some((_, next)) = &self.next {
                if let Some(promote) = &next.promote {
                    promote.cancel();
                }
            } else if !self.resolving_next {
                self.current.take();
                self.current_queued = None;
                self.reset_position(0., 0., false);
                events.push(PlaybackEvent::Finished);
            }
        }
        self.snapshot.buffering = !self.snapshot.paused
            && self.current.as_ref().is_some_and(|track| {
                track.prepared.as_ref().is_none_or(|ready| {
                    ready.progress.played.load(Relaxed) == 0
                        || ready.progress.starved.load(Relaxed)
                        || ready.progress.drained.load(Relaxed)
                })
            });
        let current = self.current.as_mut().filter(|_| self.promoting.is_none());
        let next = self.next.as_mut().map(|(_, track)| track);
        for (track, epoch) in [(current, None), (next, Some(self.next_epoch))] {
            if let Some((id, ready)) =
                track.and_then(|track| Some((track.id, track.prepared.as_mut()?)))
            {
                if let Some(audio) = ready.source.take() {
                    let track = OutputTrack {
                        id,
                        generation: self.generation,
                        next_epoch: epoch,
                        audio,
                    };
                    if let Err(rtrb::PushError::Full(track)) = self.output.push(track) {
                        ready.source = Some(track.audio);
                    }
                }
                if epoch.is_none() {
                    let played = ready.progress.played.load(Relaxed);
                    self.snapshot.duration = ready.duration;
                    if played > 0 || self.snapshot.paused {
                        let position = ready.pcm.position + played as f64 / 1_000_000_000.;
                        self.snapshot.seeking = false;
                        self.snapshot.position = position;
                        self.snapshot.audio_position = Some(position);
                        self.snapshot.checkpoint_position = Some(position);
                    }
                }
            }
        }
        let promote = self.promoting.filter(|_| {
            self.next.as_ref().is_some_and(|(_, track)| {
                track
                    .prepared
                    .as_ref()
                    .is_none_or(|ready| ready.source.is_none())
            })
        });
        if let Some((request, id)) = promote
            && self.controls.promote.load(Relaxed) != id
            && self
                .next
                .as_ref()
                .is_some_and(|(_, track)| track.prepared.is_none())
        {
            events.push(PlaybackEvent::NextBuffering(request));
        }
        self.controls.promote.store(
            promote.map_or(0, |(_, id)| id),
            std::sync::atomic::Ordering::Release,
        );
    }

    fn run<T: Send + 'static>(
        &mut self,
        input: mpsc::Receiver<Message>,
        notify: mpsc::Sender<(u64, PlaybackEvent)>,
        snapshot: Arc<Mutex<(u64, PlayerSnapshot, bool)>>,
        wake: Waker,
        sink: Option<T>,
        open: impl FnMut(mpsc::Sender<Message>, u64) -> Result<(Mixer, OutputFormat, T), String>
        + Send
        + 'static,
    ) {
        let mut sink = sink;
        let mut sink_id = 0;
        let open = Arc::new(Mutex::new(open));
        let mut next_sink_id = 0;
        let mut pending_open = None;
        let mut deferred_commands = Vec::new();
        let mut recovery = None;
        let mut recovery_error = None;
        let mut timeout_reported = false;
        let mut initial_open_error = None;
        let mut unavailable_error = None;
        if sink.is_none() {
            next_sink_id = 1;
            match start_open(next_sink_id, self.messages.clone(), open.clone()) {
                Ok(attempt) => pending_open = Some(attempt),
                Err(error) => initial_open_error = Some(error),
            }
        }
        loop {
            let mut open_error = initial_open_error.take();
            if let Some(attempt) = pending_open.as_ref() {
                match attempt.result.try_recv() {
                    Ok(result) => {
                        let attempt = pending_open.take().unwrap();
                        let _ = attempt.worker.join();
                        match result {
                            Ok((mixer, format, output)) => {
                                sink_id = attempt.id;
                                (self.output, self.retired) =
                                    Self::connect_output(mixer, format, &self.controls);
                                self.format = format;
                                sink = Some(output);
                                recovery_error = None;
                                eprintln!(
                                    "timestamp_unix_ms={} component=audio operation=open_output outcome=ready elapsed_ms={}",
                                    unix_ms(),
                                    attempt.started.elapsed().as_millis()
                                );
                                if let Some((position, seeking, checkpoint)) = recovery.take()
                                    && let Some(current) = self.current.take()
                                {
                                    self.recovered_output = true;
                                    self.restart_current(current, position, seeking, checkpoint);
                                }
                            }
                            Err(error) => open_error = Some(error),
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        pending_open.take();
                        open_error = Some(
                            "Audio output worker exited before initializing the device".into(),
                        );
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            let mut events = Vec::new();
            if let Some(error) = open_error.take() {
                if let Some(Message::Command(generation, _, _)) =
                    take_deferred_load(&mut deferred_commands)
                {
                    deferred_commands.clear();
                    if generation == self.controls.generation.load(Relaxed) {
                        self.set_generation(generation, &mut events);
                        self.fail(error, &mut events);
                    }
                } else if recovery.take().is_some() {
                    self.fail(
                        recovery_error
                            .take()
                            .map(|reason| {
                                format!("{reason}. Could not reopen audio output: {error}")
                            })
                            .unwrap_or_else(|| "Audio output could not be reopened".into()),
                        &mut events,
                    );
                } else {
                    unavailable_error = Some(error);
                }
            }
            if sink.is_some() {
                for command in std::mem::take(&mut deferred_commands) {
                    if let Message::Command(generation, _, PlayerCommand::Load { .. }) = &command
                        && *generation != self.controls.generation.load(Relaxed)
                    {
                        continue;
                    }
                    if !self.apply(command, &mut events) {
                        return;
                    }
                }
            }
            let first = if !events.is_empty() {
                None
            } else if self.current.is_some()
                || !deferred_commands.is_empty()
                || pending_open.is_some()
            {
                match input.recv_timeout(POLL) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                let Ok(message) = input.recv() else {
                    break;
                };
                Some(message)
            };
            let commanded = first.is_some();
            self.reconcile_output(&mut events);
            for message in first.into_iter().chain(input.try_iter()) {
                if matches!(&message, Message::Shutdown) {
                    return;
                }
                let load_generation = match &message {
                    Message::Command(generation, _, PlayerCommand::Load { .. }) => {
                        Some(*generation)
                    }
                    _ => None,
                };
                if let Some(generation) = load_generation.filter(|_| sink.is_none()) {
                    if let Some(error) = unavailable_error.take() {
                        self.set_generation(generation, &mut events);
                        self.fail(error, &mut events);
                        continue;
                    }
                    deferred_commands.clear();
                    deferred_commands.push(message);
                    recovery = None;
                    recovery_error = None;
                    timeout_reported = false;
                    if pending_open.is_none() {
                        next_sink_id = next_sink_id.max(sink_id) + 1;
                        match start_open(next_sink_id, self.messages.clone(), open.clone()) {
                            Ok(attempt) => pending_open = Some(attempt),
                            Err(error) => open_error = Some(error),
                        }
                        timeout_reported = false;
                    }
                    if generation != self.generation {
                        events.clear();
                    }
                    continue;
                }
                if matches!(message, Message::Command(_, _, PlayerCommand::Stop)) {
                    deferred_commands.clear();
                    recovery = None;
                }
                if sink.is_none() {
                    match &message {
                        Message::Command(generation, _, PlayerCommand::Seek(_)) => {
                            if let Some(Message::Command(load_generation, _, _)) =
                                deferred_commands.iter_mut().find(|queued| {
                                    matches!(
                                        queued,
                                        Message::Command(_, _, PlayerCommand::Load { .. })
                                    )
                                })
                            {
                                *load_generation = *generation;
                            }
                            deferred_commands.push(message);
                            continue;
                        }
                        Message::Command(
                            _,
                            _,
                            PlayerCommand::Volume(_) | PlayerCommand::Speed(_),
                        ) => {
                            if !self.apply(message, &mut events) {
                                return;
                            }
                            continue;
                        }
                        Message::Command(_, _, PlayerCommand::Stop) => {
                            if !self.apply(message, &mut events) {
                                return;
                            }
                            continue;
                        }
                        Message::Command(..) => {
                            deferred_commands.push(message);
                            continue;
                        }
                        Message::Ready(..) | Message::Failed(..) | Message::OutputError(..) => {
                            continue;
                        }
                        Message::Shutdown => return,
                    }
                }
                match &message {
                    Message::OutputError(id, kind, reason) => {
                        if *id != sink_id || sink.is_none() {
                            continue;
                        }
                        drop(sink.take());
                        eprintln!(
                            "timestamp_unix_ms={} component=audio operation=output_stream outcome=interrupted error_kind={kind:?}",
                            unix_ms()
                        );
                        if let Some((request, _)) = self.promoting.take() {
                            self.current.take();
                            self.current_queued = None;
                            self.next.take();
                            self.resolving_next = false;
                            events.push(PlaybackEvent::NextUnavailable(request));
                        } else if let Some(current) = self.current.as_ref() {
                            if *kind == CpalErrorKind::StreamInvalidated && !self.recovered_output {
                                let checkpoint = self.checkpoint(current);
                                let position = if self.snapshot.seeking {
                                    self.snapshot.position
                                } else {
                                    checkpoint.unwrap_or(self.snapshot.position)
                                };
                                if !self.snapshot.paused {
                                    self.snapshot.buffering = true;
                                    *snapshot.lock().unwrap() =
                                        (self.generation, self.snapshot, false);
                                    wake.wake();
                                }
                                recovery = Some((
                                    position,
                                    current.seeking || current.prepared.is_some(),
                                    checkpoint,
                                ));
                                recovery_error = Some(reason.clone());
                                if pending_open.is_none() {
                                    next_sink_id = next_sink_id.max(sink_id) + 1;
                                    match start_open(
                                        next_sink_id,
                                        self.messages.clone(),
                                        open.clone(),
                                    ) {
                                        Ok(attempt) => pending_open = Some(attempt),
                                        Err(error) => open_error = Some(error),
                                    }
                                    timeout_reported = false;
                                }
                                eprintln!(
                                    "timestamp_unix_ms={} component=audio operation=reopen_output outcome=pending error_kind={kind:?}",
                                    unix_ms()
                                );
                            } else {
                                self.fail(reason.clone(), &mut events);
                            }
                        }
                        continue;
                    }
                    _ => {}
                }
                if !self.apply(message, &mut events) {
                    return;
                }
            }
            if let Some(error) = open_error {
                if let Some(Message::Command(generation, _, _)) =
                    take_deferred_load(&mut deferred_commands)
                {
                    deferred_commands.clear();
                    if generation == self.controls.generation.load(Relaxed) {
                        self.set_generation(generation, &mut events);
                        self.fail(error, &mut events);
                    }
                } else if recovery.take().is_some() {
                    self.fail(
                        recovery_error
                            .take()
                            .map(|reason| {
                                format!("{reason}. Could not reopen audio output: {error}")
                            })
                            .unwrap_or_else(|| "Audio output could not be reopened".into()),
                        &mut events,
                    );
                }
            }
            if !timeout_reported
                && pending_open
                    .as_ref()
                    .is_some_and(|attempt| attempt.started.elapsed() >= OUTPUT_OPEN_TIMEOUT)
            {
                timeout_reported = true;
                eprintln!(
                    "timestamp_unix_ms={} component=audio operation=open_output outcome=timeout elapsed_ms={} timeout_ms={} error_kind=channel_timeout",
                    unix_ms(),
                    pending_open.as_ref().unwrap().started.elapsed().as_millis(),
                    OUTPUT_OPEN_TIMEOUT.as_millis()
                );
                if let Some(Message::Command(generation, _, _)) =
                    take_deferred_load(&mut deferred_commands)
                {
                    deferred_commands.clear();
                    if generation == self.controls.generation.load(Relaxed) {
                        self.set_generation(generation, &mut events);
                        self.fail(
                            crate::tr(
                                "Audio output device initialization timed out. Try Play again.",
                            ),
                            &mut events,
                        );
                    }
                } else if recovery.take().is_some() {
                    self.fail(
                        crate::tr("Audio output device initialization timed out. Try Play again."),
                        &mut events,
                    );
                }
            }
            self.update(&mut events);
            let buffering_changed = {
                let mut previous = snapshot.lock().unwrap();
                let changed = previous.1.buffering != self.snapshot.buffering;
                *previous = (self.generation, self.snapshot, self.current.is_none());
                changed
            };
            if commanded || buffering_changed || !events.is_empty() {
                for event in events {
                    let _ = notify.send((self.generation, event));
                }
                wake.wake();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode(
    id: u64,
    path: &str,
    seconds: f64,
    file: Option<Arc<File>>,
    runtime: Handle,
    cancel: CancellationToken,
    promote: Option<CancellationToken>,
    format: OutputFormat,
    messages: mpsc::Sender<Message>,
    speed: Arc<AtomicU32>,
) -> Result<(), String> {
    let mut decoder = Decode::open(path, file.clone(), runtime, cancel.clone(), promote)
        .map_err(|e| e.to_string())?;
    if seconds > 0. {
        decoder.seek(seconds).map_err(|e| e.to_string())?;
    }
    let mut samples = Vec::new();
    let pcm = decoder
        .next(seconds, &mut samples)
        .map_err(|e| e.to_string())?
        .ok_or("Empty audio stream")?;
    let channels = NonZeroU16::new(pcm.channels).ok_or("Invalid channel count")?;
    let rate = NonZeroU32::new(pcm.rate).ok_or("Invalid sample rate")?;
    let duration = decoder.duration;
    let mut decoded = Decoded {
        decoder,
        samples,
        at: 0,
        channels: pcm.channels,
        rate: pcm.rate,
        error: None,
    };
    let mut resampler = (rate != format.1)
        .then(|| resample::Resampled::new(rate, format.1, channels))
        .transpose()?;
    let mut samples = std::iter::from_fn(|| {
        let Some(resampler) = &mut resampler else {
            return decoded.next();
        };
        match resampler.next(&mut decoded, &cancel) {
            Ok(sample) => sample,
            Err(error) => {
                decoded.error = Some(error);
                None
            }
        }
    })
    .fuse();
    let downmix = channels.get() == 2 && format.0.get() == 1;
    let mixed = std::iter::from_fn(|| {
        let sample = samples.next()?;
        if downmix {
            Some((sample + samples.next()?) * 0.5)
        } else {
            Some(sample)
        }
    });
    let mixed_channels = if downmix { format.0 } else { channels };
    let mut converted =
        rodio::conversions::ChannelCountConverter::new(mixed, mixed_channels, format.0);
    let channels = usize::from(format.0.get());
    let frame_capacity = (format.1.get() as usize / 5).max(1);
    let (mut producer, ring) = rtrb::RingBuffer::new(channels * frame_capacity);
    let (mut timing_producer, timing) = rtrb::RingBuffer::new(frame_capacity);
    let progress = Arc::new(Progress::default());
    let source = Buffered {
        cancel: cancel.clone(),
        progress: progress.clone(),
        ring,
        timing,
    };
    let mut chunk = Vec::with_capacity(channels * 256);
    let mut ready = Some(Prepared {
        source: Some(source),
        pcm,
        duration,
        progress: progress.clone(),
        file,
    });
    let mut stretch = wsola::TimeStretch::new(format.1, format.0).map_err(|e| e.to_string())?;
    let mut input = vec![0.; channels * (format.1.get() as usize / 10).max(1)];
    let mut stretched = vec![0.; stretch.min_output_buff_size()];
    let mut fallback = Vec::with_capacity(channels * (format.1.get() as usize / 5).max(1));
    let mut stretched_once = false;
    let mut stretching = false;
    let mut stretched_tempo = 1.;
    let (mut output_at, mut output_len) = (0, 0);
    let mut draining = false;
    while !cancel.is_cancelled() {
        let tempo = f32::from_bits(speed.load(Relaxed));
        if tempo == 1.0 && !stretching {
            let count = producer
                .slots()
                .min(timing_producer.slots() * channels)
                .min(chunk.capacity())
                / channels
                * channels;
            if count == 0 {
                thread::sleep(POLL);
                continue;
            }
            chunk.clear();
            chunk.extend(converted.by_ref().take(count));
            if chunk.is_empty() {
                break;
            }
            producer
                .push_entire_slice(&chunk)
                .expect("PCM slots were available");
            let frame_time = (1_000_000_000f64 / f64::from(format.1.get())) as u64;
            for _ in 0..count / channels {
                timing_producer
                    .push(frame_time)
                    .expect("timing slots were available");
            }
            if let Some(ready) = ready.take() {
                messages
                    .send(Message::Ready(id, ready))
                    .map_err(|_| "Audio output is closed")?;
            }
            continue;
        }
        stretching = true;
        stretch.set_tempo(tempo);
        if output_at == output_len {
            match stretch.pull(&mut stretched) {
                Ok(count) if count > 0 => {
                    stretched_tempo = tempo;
                    stretched_once = true;
                    fallback.clear();
                    output_at = 0;
                    output_len = count;
                    continue;
                }
                Ok(_) => unreachable!(),
                Err(wsola::Error::NotEnoughInput) => {}
                Err(error) => return Err(error.to_string()),
            }
            if draining {
                if !stretched_once && !fallback.is_empty() {
                    stretched = std::mem::take(&mut fallback);
                    stretched_tempo = 1.;
                    output_at = 0;
                    output_len = stretched.len();
                    stretched_once = true;
                    continue;
                }
                break;
            }
            input.clear();
            input.extend(converted.by_ref().take(input.capacity()));
            if input.is_empty() {
                stretch.set_draining();
                draining = true;
            } else {
                if fallback.capacity() - fallback.len() >= input.len() {
                    fallback.extend_from_slice(&input);
                }
                stretch.push(&input);
            }
            continue;
        }
        let count = (producer.slots().min(chunk.capacity()) / channels * channels)
            .min(timing_producer.slots() * channels)
            .min(output_len - output_at);
        if count == 0 {
            thread::sleep(POLL);
            continue;
        }
        chunk.clear();
        chunk.extend_from_slice(&stretched[output_at..output_at + count]);
        output_at += count;
        producer
            .push_entire_slice(&chunk)
            .expect("PCM slots were available");
        let frame_time =
            (f64::from(stretched_tempo) * 1_000_000_000. / f64::from(format.1.get())) as u64;
        for _ in 0..count / channels {
            timing_producer
                .push(frame_time)
                .expect("timing slots were available");
        }
        if let Some(ready) = ready.take() {
            messages
                .send(Message::Ready(id, ready))
                .map_err(|_| "Audio output is closed")?;
        }
    }
    if let Some(error) = decoded.error {
        return Err(error);
    }
    if !cancel.is_cancelled() && ready.is_some() {
        return Err("Empty audio stream".into());
    }
    progress
        .eof
        .store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

struct Decoded {
    decoder: Decode,
    samples: Vec<f32>,
    at: usize,
    channels: u16,
    rate: u32,
    error: Option<String>,
}

impl Iterator for Decoded {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at == self.samples.len() {
            if self.error.is_some() {
                return None;
            }
            match self.decoder.next(0., &mut self.samples) {
                Ok(Some(pcm)) if pcm.channels == self.channels && pcm.rate == self.rate => {
                    self.at = 0
                }
                Ok(Some(_)) => self.error = Some("Audio format changed within the track".into()),
                Ok(None) => return None,
                Err(error) => self.error = Some(error.to_string()),
            }
            if self.error.is_some() {
                return None;
            }
        }
        let value = self.samples[self.at];
        self.at += 1;
        Some(value)
    }
}

#[cfg(test)]
mod tests;
