use super::*;
use gramwave_application::tasks::Scheduler;
use gramwave_domain::QueueEntryId;
use rodio::mixer::MixerSource;
use std::time::Instant;

#[test]
fn wsola_preserves_sine_pitch_and_changes_duration() {
    let rate = 48_000u32;
    let samples: Vec<_> = (0..rate)
        .map(|i| (std::f32::consts::TAU * 440. * i as f32 / rate as f32).sin())
        .collect();
    for tempo in [0.5, 1.5, 2.5] {
        let output = wsola::stretch(
            &samples,
            NonZeroU32::new(rate).unwrap(),
            NonZeroU16::new(1).unwrap(),
            tempo,
        )
        .unwrap();
        let duration = output.len() as f32 / rate as f32;
        assert!(
            (duration - 1. / tempo).abs() < 0.04,
            "tempo {tempo}: {duration}s"
        );
        let middle = &output[output.len() / 4..output.len() * 3 / 4];
        let crossings = middle
            .windows(2)
            .filter(|pair| pair[0] <= 0. && pair[1] > 0.)
            .count();
        let measured = crossings as f32 / (middle.len() as f32 / rate as f32);
        assert!(
            (measured - 440.).abs() < 25.,
            "tempo {tempo}: {measured} Hz"
        );
    }
}

#[test]
fn stretched_playback_checkpoint_and_seek_use_source_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    let rate = 48_000u32;
    write_wav(
        &path,
        rate,
        1,
        (0..rate * 4).map(|i| {
            ((std::f32::consts::TAU * 440. * i as f32 / rate as f32).sin() * 12_000.) as i16
        }),
    );
    let tasks = Scheduler::new();
    let (player, mut output) = player(&tasks);
    player.command(PlayerCommand::Speed(1.5)).unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);

    let wait_for_position = |player: &Player, output: &mut MixerSource, target: f64| {
        let deadline = Instant::now() + Duration::from_secs(4);
        while player.snapshot().position < target {
            assert!(
                Instant::now() < deadline,
                "position stalled at {}",
                player.snapshot().position
            );
            output.by_ref().take(512).for_each(drop);
            let _ = player.drain();
            thread::sleep(Duration::from_millis(1));
        }
    };
    wait_for_position(&player, &mut output, 0.15);
    let before_seek = player.snapshot().position;
    assert!(
        (0.15..0.35).contains(&before_seek),
        "checkpoint {before_seek}"
    );
    player.command(PlayerCommand::Speed(1.)).unwrap();
    wait_for_position(&player, &mut output, 0.3);
    let after_switch = player.snapshot().position;
    assert!(
        (0.3..0.5).contains(&after_switch),
        "1x transition {after_switch}"
    );
    player.command(PlayerCommand::Speed(1.5)).unwrap();
    player.command(PlayerCommand::Seek(1.)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !player.snapshot().seeking {
        assert!(Instant::now() < deadline);
        let _ = player.drain();
        thread::sleep(Duration::from_millis(1));
    }
    wait_for_position(&player, &mut output, 1.15);
    let after_seek = player.snapshot().position;
    assert!(
        (1.15..1.35).contains(&after_seek),
        "seek position {after_seek}"
    );
}

fn player(scheduler: &Scheduler) -> (Player, MixerSource) {
    let (mixer, output) = rodio::mixer::mixer(
        NonZeroU16::new(1).unwrap(),
        NonZeroU32::new(48_000).unwrap(),
    );
    let player = Player::with_test_mixer(
        scheduler.handle(),
        mixer,
        (1.try_into().unwrap(), 48_000.try_into().unwrap()),
    )
    .unwrap();
    (player, output)
}

fn events_until(
    player: &Player,
    mixer: &mut MixerSource,
    required: &PlaybackEvent,
) -> Vec<PlaybackEvent> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        mixer.by_ref().take(512).for_each(drop);
        seen.extend(player.drain());
        if seen.contains(required) {
            return seen;
        }
        thread::sleep(Duration::from_millis(4));
    }
    panic!(
        "expected {required:?}, got {seen:?}, snapshot {:?}",
        player.snapshot()
    );
}

#[test]
fn output_error_closes_the_stream_and_play_can_retry() {
    for kind in [
        CpalErrorKind::DeviceNotAvailable,
        CpalErrorKind::StreamInvalidated,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("voice.ogg");
        std::fs::write(&path, include_bytes!("../audio_decode/fixtures/voice.ogg")).unwrap();
        let tasks = Scheduler::new();
        let (mixers, output) = mpsc::channel();
        let initial_sink = Arc::new(());
        let mut sink = Some(initial_sink.clone());
        let mut attempts = 0;
        let player = Player::start(Waker::default(), tasks.handle(), false, move |_, _| {
            attempts += 1;
            if attempts == 2 {
                return Err("device unavailable".into());
            }
            let format = if attempts == 1 {
                (1.try_into().unwrap(), 48_000.try_into().unwrap())
            } else {
                (2.try_into().unwrap(), 44_100.try_into().unwrap())
            };
            let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
            mixers.send(source).unwrap();
            Ok((mixer, format, sink.take().unwrap_or_default()))
        })
        .unwrap();
        let mut initial_output = output.recv_timeout(Duration::from_secs(1)).unwrap();
        let load = || {
            player
                .command(PlayerCommand::Load {
                    path: path.display().to_string(),
                    start_ms: 0,
                })
                .unwrap();
        };
        player.command(PlayerCommand::Volume(35.)).unwrap();
        load();
        events_until(&player, &mut initial_output, &PlaybackEvent::Loaded);
        let deadline = Instant::now() + Duration::from_secs(4);
        while initial_output.by_ref().take(512).all(|sample| sample == 0.) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(4));
        }
        player
            .messages
            .send(Message::OutputError(0, kind, "stream failed".into()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            assert!(Instant::now() < deadline);
            if let Some(PlaybackEvent::Failed { error, checkpoint }) =
                player.drain().into_iter().next()
            {
                let expected = if kind == CpalErrorKind::StreamInvalidated {
                    "stream failed. Could not reopen audio output: device unavailable"
                } else {
                    "stream failed"
                };
                assert_eq!(error, AppError::Player(expected.into()));
                assert!(checkpoint.is_some_and(|position| position > 0.));
                break;
            }
            thread::sleep(Duration::from_millis(4));
        }
        assert_eq!(Arc::strong_count(&initial_sink), 1);

        if kind == CpalErrorKind::DeviceNotAvailable {
            load();
            events_until(
                &player,
                &mut initial_output,
                &PlaybackEvent::Failed {
                    error: AppError::Player("device unavailable".into()),
                    checkpoint: None,
                },
            );
        }
        load();
        let mut reopened = output.recv_timeout(Duration::from_secs(1)).unwrap();
        events_until(&player, &mut reopened, &PlaybackEvent::Finished);
        assert_eq!(player.snapshot().volume, 35.);
    }
}

#[test]
fn failed_initial_device_open_can_retry_on_the_next_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 48_000, 8192);
    let tasks = Scheduler::new();
    let (_outputs, outputs) = mpsc::channel();
    let attempts = Arc::new(AtomicU64::new(0));
    let open_attempts = attempts.clone();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        if open_attempts.fetch_add(1, Relaxed) == 0 {
            return Err("device unavailable".into());
        }
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        _outputs.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    let load = || {
        player
            .command(PlayerCommand::Load {
                path: path.display().to_string(),
                start_ms: 0,
            })
            .unwrap();
    };
    load();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut failed = false;
    while Instant::now() < deadline && !failed {
        failed = player
            .drain()
            .iter()
            .any(|event| matches!(event, PlaybackEvent::Failed { .. }));
        thread::sleep(Duration::from_millis(2));
    }
    assert!(failed, "the failed open must be reported against the load");
    load();
    let mut output = outputs.recv_timeout(Duration::from_secs(2)).unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
}

#[test]
fn timed_out_open_is_reused_by_next_load_and_never_starts_late() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 48_000, 8192);
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let (output_tx, output_rx) = mpsc::channel();
    let attempts = Arc::new(AtomicU64::new(0));
    let opener_attempts = attempts.clone();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        opener_attempts.fetch_add(1, Relaxed);
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        output_tx.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    let load = || {
        player
            .command(PlayerCommand::Load {
                path: path.display().to_string(),
                start_ms: 0,
            })
            .unwrap();
    };
    load();
    let deadline = Instant::now() + OUTPUT_OPEN_TIMEOUT + Duration::from_secs(2);
    let mut failed = false;
    while Instant::now() < deadline && !failed {
        failed = player
            .drain()
            .iter()
            .any(|event| matches!(event, PlaybackEvent::Failed { .. }));
        thread::sleep(Duration::from_millis(2));
    }
    assert!(failed, "slow open must report a timeout");
    release.send(()).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert!(
        !player
            .drain()
            .iter()
            .any(|event| matches!(event, PlaybackEvent::Loaded))
    );
    load();
    let mut output = output_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    assert_eq!(
        attempts.load(Relaxed),
        1,
        "late sink must be reused, not reopened"
    );
}

#[test]
fn load_waits_for_slow_startup_open_and_plays_without_a_second_command() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 48_000, 8192);
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let (output_tx, output_rx) = mpsc::channel();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        output_tx.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    thread::sleep(Duration::from_secs(6));
    assert!(
        player.drain().is_empty(),
        "the pending load must not fail at five seconds"
    );
    release.send(()).unwrap();
    let mut output = output_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    assert!(
        player.drain().is_empty(),
        "startup load must not require a second Play"
    );
}

#[test]
fn stop_during_startup_open_cancels_the_queued_load_without_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 48_000, 8192);
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let (output_tx, output_rx) = mpsc::channel();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        output_tx.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    let started = Instant::now();
    player.command(PlayerCommand::Stop).unwrap();
    assert!(started.elapsed() < Duration::from_millis(100));
    thread::sleep(Duration::from_millis(50));
    release.send(()).unwrap();
    let mut output = output_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    thread::sleep(Duration::from_millis(50));
    output.by_ref().take(512).for_each(drop);
    assert!(
        !player
            .drain()
            .iter()
            .any(|event| matches!(event, PlaybackEvent::Loaded))
    );
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
}

#[test]
fn seek_during_startup_open_keeps_the_queued_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 96_000, 8192);
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let (output_tx, output_rx) = mpsc::channel();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        output_tx.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    player.command(PlayerCommand::Seek(0.5)).unwrap();
    release.send(()).unwrap();
    let mut output = output_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while player.snapshot().position < 0.45 || player.is_idle() {
        assert!(Instant::now() < deadline, "seeked load did not start");
        output.by_ref().take(512).for_each(drop);
        let _ = player.drain();
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn latest_load_during_startup_open_replaces_the_cancelled_load() {
    let dir = tempfile::tempdir().unwrap();
    let first_path = dir.path().join("first.wav");
    let latest_path = dir.path().join("latest.wav");
    constant_wav(&first_path, 48_000, 1, 96_000, 8192);
    constant_wav(&latest_path, 48_000, 1, 48_000, 8192);
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let (output_tx, output_rx) = mpsc::channel();
    let player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        output_tx.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    for path in [&first_path, &latest_path] {
        player
            .command(PlayerCommand::Load {
                path: path.display().to_string(),
                start_ms: 0,
            })
            .unwrap();
    }
    release.send(()).unwrap();
    let mut output = output_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    let deadline = Instant::now() + Duration::from_secs(2);
    while (player.snapshot().duration - 1.).abs() > 0.02 {
        assert!(Instant::now() < deadline, "latest load was not applied");
        let _ = player.drain();
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn shutdown_during_startup_open_does_not_wait_for_device_open() {
    let tasks = Scheduler::new();
    let (release, wait) = mpsc::channel();
    let mut player = Player::start(Waker::default(), tasks.handle(), true, move |_, _| {
        wait.recv().unwrap();
        let format = (1.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, _) = rodio::mixer::mixer(format.0, format.1);
        Ok((mixer, format, ()))
    })
    .unwrap();
    player
        .command(PlayerCommand::Load {
            path: "ignored.wav".into(),
            start_ms: 0,
        })
        .unwrap();
    let started = Instant::now();
    player.shutdown(Duration::from_millis(100)).unwrap();
    assert!(started.elapsed() < Duration::from_millis(100));
    release.send(()).unwrap();
}

#[test]
fn invalidated_output_resumes_once_with_the_current_position_and_controls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    constant_wav(&path, 48_000, 1, 96_000, 12_000);
    let tasks = Scheduler::new();
    let (mixers, output) = mpsc::channel();
    let player = Player::start(Waker::default(), tasks.handle(), false, move |_, id| {
        let format = (
            1.try_into().unwrap(),
            if id == 0 { 48_000 } else { 44_100 }.try_into().unwrap(),
        );
        let (mixer, source) = rodio::mixer::mixer(format.0, format.1);
        mixers.send(source).unwrap();
        Ok((mixer, format, ()))
    })
    .unwrap();
    let mut first = output.recv_timeout(Duration::from_secs(1)).unwrap();
    player.command(PlayerCommand::Volume(35.)).unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 700,
        })
        .unwrap();
    events_until(&player, &mut first, &PlaybackEvent::Loaded);
    player.command(PlayerCommand::Pause(true)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !player.snapshot().paused {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let before = player.snapshot().position;
    let invalidate = |id| {
        player
            .messages
            .send(Message::OutputError(
                id,
                CpalErrorKind::StreamInvalidated,
                "invalidated".into(),
            ))
            .unwrap()
    };
    invalidate(0);
    let mut reopened = output.recv_timeout(Duration::from_secs(4)).unwrap();
    invalidate(0); // A callback from the disposed output.
    assert!(reopened.by_ref().take(2048).all(|sample| sample == 0.));
    assert!(player.snapshot().paused);
    player.command(PlayerCommand::Pause(false)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(Instant::now() < deadline);
        assert!(player.drain().is_empty());
        if reopened.by_ref().take(256).any(|sample| sample > 0.) {
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    invalidate(1);
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(Instant::now() < deadline);
        if let Some(PlaybackEvent::Failed { error, checkpoint }) = player.drain().into_iter().next()
        {
            assert_eq!(error, AppError::Player("invalidated".into()));
            assert!(
                checkpoint.is_some_and(|position| position >= before && position - before < 0.05)
            );
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(player.snapshot().volume, 35.);
    assert!(output.try_recv().is_err());
}

#[test]
fn corrupt_media_fails_instead_of_finishing_or_advancing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("corrupt.mp3");
    let next = dir.path().join("next.wav");
    std::fs::write(&path, b"ID3").unwrap();
    constant_wav(&next, 48_000, 1, 48_000, 12_000);
    let tasks = Scheduler::new();
    let (player, mut output) = player(&tasks);
    player
        .command(PlayerCommand::Load {
            path: path.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    player
        .command(PlayerCommand::QueueNext(Some(QueuedPlayback {
            entry_id: QueueEntryId(2),
            revision: 0,
            path: next.display().to_string(),
        })))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(Instant::now() < deadline);
        assert!(output.by_ref().take(512).all(|sample| sample == 0.));
        let events = player.drain();
        if !events.is_empty() {
            assert!(matches!(
                events.as_slice(),
                [PlaybackEvent::Failed {
                    checkpoint: None,
                    ..
                }]
            ));
            assert!(player.is_idle());
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn opus_eof_uses_the_latest_preloaded_occurrence() {
    let dir = tempfile::tempdir().unwrap();
    let opus = dir.path().join("voice.ogg");
    let mp3 = dir.path().join("next.mp3");
    std::fs::write(&opus, include_bytes!("../audio_decode/fixtures/voice.ogg")).unwrap();
    std::fs::write(
        &mp3,
        include_bytes!("../audio_decode/fixtures/seek-cbr.mp3"),
    )
    .unwrap();
    let tasks = Scheduler::new();
    let (mut player, mut output) = player(&tasks);
    player.command(PlayerCommand::Pause(true)).unwrap();
    player
        .command(PlayerCommand::Load {
            path: opus.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    let next = QueuedPlayback {
        path: mp3.display().to_string(),
        entry_id: QueueEntryId(3),
        revision: 5,
    };
    let older = QueuedPlayback {
        entry_id: QueueEntryId(2),
        revision: 4,
        ..next.clone()
    };
    player
        .command(PlayerCommand::QueueNext(Some(older)))
        .unwrap();
    player
        .command(PlayerCommand::QueueNext(Some(next.clone())))
        .unwrap();
    player.command(PlayerCommand::Pause(false)).unwrap();
    let events = events_until(&player, &mut output, &PlaybackEvent::Advanced(next));
    assert_eq!(events.len(), 1);
    assert!(
        player
            .snapshot()
            .checkpoint_position
            .is_some_and(|position| position < 0.2)
    );
    player.shutdown(Duration::from_secs(1)).unwrap();
}

#[test]
fn stop_and_replacement_discard_an_already_emitted_eof() {
    let dir = tempfile::tempdir().unwrap();
    let opus = dir.path().join("voice.ogg");
    let mp3 = dir.path().join("next.mp3");
    std::fs::write(&opus, include_bytes!("../audio_decode/fixtures/voice.ogg")).unwrap();
    std::fs::write(
        &mp3,
        include_bytes!("../audio_decode/fixtures/seek-cbr.mp3"),
    )
    .unwrap();
    let tasks = Scheduler::new();
    let (player, mut output) = player(&tasks);
    player
        .command(PlayerCommand::Load {
            path: opus.display().to_string(),
            start_ms: 0,
        })
        .unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !player.is_idle() {
        assert!(Instant::now() < deadline);
        output.by_ref().take(512).for_each(drop);
        thread::sleep(Duration::from_millis(4));
    }
    player.command(PlayerCommand::Stop).unwrap();
    player
        .command(PlayerCommand::Load {
            path: mp3.display().to_string(),
            start_ms: 2200,
        })
        .unwrap();
    let events = events_until(&player, &mut output, &PlaybackEvent::Loaded);
    assert_eq!(events, vec![PlaybackEvent::Loaded]);
    let deadline = Instant::now() + Duration::from_secs(3);
    while player.snapshot().checkpoint_position.is_none() {
        assert!(Instant::now() < deadline);
        output.by_ref().take(512).for_each(drop);
        thread::sleep(Duration::from_millis(4));
    }
    assert!(
        player
            .snapshot()
            .checkpoint_position
            .is_some_and(|position| (position - 2.2).abs() < 0.2)
    );
    std::fs::remove_file(mp3).unwrap();
    player.command(PlayerCommand::Seek(5.)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(Instant::now() < deadline);
        assert!(player.drain().is_empty());
        if player
            .snapshot()
            .checkpoint_position
            .is_some_and(|position| (position - 5.).abs() < 0.2)
        {
            break;
        }
        output.by_ref().take(512).for_each(drop);
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
#[ignore = "requires a CPAL output device"]
fn cpal_plays_a_local_opus_track() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("voice.ogg");
    std::fs::write(&path, include_bytes!("../audio_decode/fixtures/voice.ogg")).unwrap();
    let tasks = Scheduler::new();
    let mut player = Player::new(Waker::default(), tasks.handle()).unwrap();
    player
        .command(PlayerCommand::Load {
            path: path.to_string_lossy().into_owned(),
            start_ms: 0,
        })
        .unwrap();
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !events.contains(&PlaybackEvent::Finished) {
        assert!(
            Instant::now() < deadline,
            "{events:?}, {:?}",
            player.snapshot()
        );
        events.extend(player.drain());
        thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(events, vec![PlaybackEvent::Loaded, PlaybackEvent::Finished]);
    player.shutdown(Duration::from_secs(1)).unwrap();
}

fn constant_wav(path: &std::path::Path, rate: u32, channels: u16, frames: u32, sample: i16) {
    write_wav(
        path,
        rate,
        channels,
        std::iter::repeat_n(sample, frames as usize * usize::from(channels)),
    );
}

fn write_wav(
    path: &std::path::Path,
    rate: u32,
    channels: u16,
    samples: impl ExactSizeIterator<Item = i16>,
) {
    let bytes = u32::try_from(samples.len()).unwrap() * 2;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((bytes + 36).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * u32::from(channels) * 2).to_le_bytes());
    wav.extend((channels * 2).to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for sample in samples {
        wav.extend(sample.to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}

fn local_pcm(path: &std::path::Path, rate: u32, start_ms: u64, samples: usize) -> Vec<f32> {
    let tasks = Scheduler::new();
    let format = (1.try_into().unwrap(), rate.try_into().unwrap());
    let (mixer, output) = rodio::mixer::mixer(format.0, format.1);
    let (send, receive) = mpsc::channel();
    let mut owner = Owner::new(
        mixer,
        format,
        tasks.handle(),
        send,
        Arc::default(),
        Arc::default(),
    );
    let mut events = Vec::new();
    owner.apply(
        Message::Command(
            0,
            0,
            PlayerCommand::Load {
                path: path.display().to_string(),
                start_ms,
            },
        ),
        &mut events,
    );
    owner.apply(
        receive.recv_timeout(Duration::from_secs(2)).unwrap(),
        &mut events,
    );
    assert_eq!(events, [PlaybackEvent::Loaded]);
    let progress = &owner
        .current
        .as_ref()
        .unwrap()
        .prepared
        .as_ref()
        .unwrap()
        .progress;
    let deadline = Instant::now() + Duration::from_secs(2);
    // These fixtures all fit in the PCM ring before the mixer starts reading it.
    while !progress.eof.load(std::sync::atomic::Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    owner.update(&mut events);
    output.take(samples).collect()
}

fn tone_amplitude(samples: &[f32], rate: u32, frequency: f64) -> f64 {
    let mut sin = 0.;
    let mut cos = 0.;
    for (i, sample) in samples.iter().enumerate() {
        let (s, c) = (std::f64::consts::TAU * frequency * i as f64 / f64::from(rate)).sin_cos();
        sin += f64::from(*sample) * s;
        cos += f64::from(*sample) * c;
    }
    2. * sin.hypot(cos) / samples.len() as f64
}

#[test]
fn resampling_suppresses_aliases_and_preserves_high_frequencies() {
    let dir = tempfile::tempdir().unwrap();
    for (rate, output_rate, tone, alias) in [
        (44_100, 48_000, 15_000., 18_900.),
        (48_000, 44_100, 23_000., 21_100.),
        (96_000, 48_000, 30_000., 18_000.),
    ] {
        let path = dir.path().join("tone.wav");
        let input = (0..rate * 3 / 20).map(|i| {
            (16_384. * (std::f64::consts::TAU * tone * f64::from(i) / f64::from(rate)).sin())
                .round() as i16
        });
        write_wav(&path, rate, 1, input);
        let frames = output_rate as usize * 3 / 20;
        let output = local_pcm(&path, output_rate, 0, frames + 1);
        let steady = &output[output_rate as usize / 20..output_rate as usize / 10];
        let alias_db = 20. * (tone_amplitude(steady, output_rate, alias) / 0.5).log10();
        assert!(alias_db < -60., "{rate} Hz input: alias was {alias_db} dB");
        if tone < f64::from(output_rate) / 2. {
            let tone_db = 20. * (tone_amplitude(steady, output_rate, tone) / 0.5).log10();
            assert!(tone_db.abs() < 0.5, "passband gain was {tone_db} dB");
        }
        assert_eq!(output[frames], 0.);
    }
}

#[test]
fn matching_rates_preserve_pcm_and_stereo_to_mono_keeps_the_right_channel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("track.wav");
    let samples = [-32_768, -8192, 0, 8192, 32_767];
    write_wav(&path, 48_000, 1, samples.into_iter());
    assert_eq!(
        local_pcm(&path, 48_000, 0, 5),
        samples.map(|sample| f32::from(sample) / 32_768.)
    );
    write_wav(&path, 48_000, 2, [0, 16_384, -8192, 0].into_iter());
    assert_eq!(local_pcm(&path, 48_000, 0, 3), [0.25, -0.125, 0.]);
}

#[test]
fn resampling_after_seek_outputs_the_remaining_short_track() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("track.wav");
    let input = (0..2400).map(|i| if i < 2160 { -8192 } else { 16_384 });
    write_wav(&path, 24_000, 1, input);
    let output = local_pcm(&path, 48_000, 90, 481);
    assert!(output[..479].iter().all(|&sample| sample > 0.2));
    assert!(output[479].abs() > 0.001);
    assert_eq!(output[480], 0.);
}

#[test]
fn ready_tracks_join_without_waiting_for_the_owner() {
    for (next_rate, channels, manual) in [(48_000, 1, false), (24_000, 2, false), (24_000, 2, true)]
    {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.wav");
        let next = dir.path().join("next.wav");
        constant_wav(&first, 48_000, 1, 480, 8192);
        constant_wav(&next, next_rate, channels, next_rate / 100, 16384);
        let tasks = Scheduler::new();
        let format = (2.try_into().unwrap(), 48_000.try_into().unwrap());
        let (mixer, mut output) = rodio::mixer::mixer(format.0, format.1);
        let (send, receive) = mpsc::channel();
        let mut owner = Owner::new(
            mixer,
            format,
            tasks.handle(),
            send,
            Arc::default(),
            Arc::default(),
        );
        let mut events = Vec::new();
        let next = QueuedPlayback {
            entry_id: QueueEntryId(2),
            revision: 1,
            path: next.display().to_string(),
        };
        owner.apply(
            Message::Command(
                0,
                0,
                PlayerCommand::Load {
                    path: first.display().to_string(),
                    start_ms: 0,
                },
            ),
            &mut events,
        );
        owner.apply(
            Message::Command(0, 0, PlayerCommand::QueueNext(Some(next.clone()))),
            &mut events,
        );
        for _ in 0..2 {
            owner.apply(
                receive.recv_timeout(Duration::from_secs(2)).unwrap(),
                &mut events,
            );
        }
        owner.update(&mut events);
        let deadline = Instant::now() + Duration::from_secs(2);
        let progress = &owner
            .current
            .as_ref()
            .unwrap()
            .prepared
            .as_ref()
            .unwrap()
            .progress;
        while !progress.eof.load(Relaxed) {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        let boundary = if manual { 64 } else { 960 };
        assert!(output.by_ref().take(boundary).all(|value| value == 0.25));
        let request = gramwave_application::tasks::Operation::new(1).key();
        if manual {
            owner.apply(
                Message::Command(
                    0,
                    0,
                    PlayerCommand::PromoteNext {
                        request,
                        entry_id: next.entry_id,
                        revision: next.revision,
                    },
                ),
                &mut events,
            );
            owner.update(&mut events);
        }
        let mut successor = output.by_ref().take(64);
        if next_rate == 48_000 {
            assert!(successor.all(|value| value == 0.5));
        } else {
            assert!(successor.all(|value| value > 0.3));
        }
        assert_eq!(events, vec![PlaybackEvent::Loaded]);
        owner.update(&mut events);
        assert_eq!(
            events,
            vec![
                PlaybackEvent::Loaded,
                if manual {
                    PlaybackEvent::NextPromoted(request, next)
                } else {
                    PlaybackEvent::Advanced(next)
                }
            ]
        );
    }
}

#[test]
fn pending_successor_can_resolve_after_current_pcm_ends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("track.wav");
    constant_wav(&path, 48_000, 1, 480, 8192);
    let path = path.display().to_string();
    let tasks = Scheduler::new();
    let (player, mut output) = player(&tasks);
    player
        .command(PlayerCommand::Load {
            path: path.clone(),
            start_ms: 0,
        })
        .unwrap();
    player.command(PlayerCommand::QueueNextPending).unwrap();
    events_until(&player, &mut output, &PlaybackEvent::Loaded);
    for _ in 0..8 {
        output.by_ref().take(512).for_each(drop);
        thread::sleep(Duration::from_millis(4));
    }
    assert!(player.drain().is_empty());
    assert!(!player.is_idle());
    let next = QueuedPlayback {
        path,
        entry_id: QueueEntryId(2),
        revision: 4,
    };
    player
        .command(PlayerCommand::QueueNext(Some(next.clone())))
        .unwrap();
    let advanced = PlaybackEvent::Advanced(next);
    assert_eq!(
        events_until(&player, &mut output, &advanced).first(),
        Some(&advanced)
    );
}
