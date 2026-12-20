use crate::{
    AppError,
    model::{State, Track},
    persistence::{ChangeSet, Settings},
    ports::PlayerSnapshot,
    tasks::{Operation, RequestId},
};
use gramwave_domain::QueueEntryId;
use gramwave_domain::playback::QueueRangeEdit;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackState {
    #[default]
    Stopped,
    Loading {
        paused: bool,
    },
    Playing,
    Paused,
    Failed,
}
impl PlaybackState {
    pub fn loading(self) -> bool {
        matches!(self, Self::Loading { .. })
    }
    pub fn paused(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::Paused | Self::Failed | Self::Loading { paused: true }
        )
    }
    pub fn set_loading(&mut self, loading: bool) {
        if loading {
            *self = Self::Loading {
                paused: self.paused(),
            };
        } else if let Self::Loading { paused } = *self {
            *self = if paused { Self::Paused } else { Self::Playing };
        }
    }
    pub fn set_paused(&mut self, paused: bool) {
        *self = if self.loading() {
            Self::Loading { paused }
        } else if paused {
            Self::Paused
        } else {
            Self::Playing
        };
    }
}

#[derive(Default)]
pub struct PlaybackCore {
    speed: f32,
    last_speed: f32,
    pub(crate) state: PlaybackState,
    pub(crate) generation: u64,
    pub(crate) active: Option<Operation>,
    pub(crate) target: Option<Track>,
    pub(crate) revision: u64,
    pub(crate) streamed_next: bool,
    pub(crate) promoting_next: bool,
    pub(crate) waiting_for_next_pcm: bool,
    pub(crate) queue_reverse_generation: u64,
    queue_start_generation: u64,
    queue_shuffle_generation: u64,
    pub(crate) shuffle_sample_generation: u64,
    pub(crate) repeat_cycle: Option<Vec<gramwave_domain::QueueEntryId>>,
    pub(crate) snapshot: PlayerSnapshot,
    pub(crate) queue_removals: Vec<PendingQueueRemoval>,
    pub(crate) removal_serial: u64,
}

#[derive(Clone, Copy)]
pub struct QueueRemovalNotice {
    pub id: u64,
    pub count: usize,
    pub expires: Instant,
}

pub(crate) struct PendingQueueRemoval {
    pub notice: QueueRemovalNotice,
    pub rows: gramwave_domain::playback::QueueRemoval,
    pub paused: bool,
}

impl PlaybackCore {
    pub fn speed(&self) -> f32 {
        if self.speed == 0. { 1. } else { self.speed }
    }
    pub fn speed_enabled(&self) -> bool {
        self.speed() != 1.0
    }
    pub(crate) fn set_speed(&mut self, value: f32) -> f32 {
        let value = ((value.clamp(0.5, 2.5) * 10.).round() / 10.).clamp(0.5, 2.5);
        if value == 1.0 {
            self.speed = 1.0;
        } else {
            self.speed = value;
            self.last_speed = value;
        }
        self.speed
    }
    pub(crate) fn toggle_speed(&mut self) -> f32 {
        if self.speed() == 1.0 {
            self.speed = if self.last_speed == 0. {
                1.5
            } else {
                self.last_speed
            };
        } else {
            self.speed = 1.0;
        }
        self.speed
    }
    pub fn state(&self) -> PlaybackState {
        self.state
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn queue_start_generation(&self) -> u64 {
        self.queue_start_generation
    }

    pub fn queue_shuffle_generation(&self) -> u64 {
        self.queue_shuffle_generation
    }

    pub fn shuffle_sample_generation(&self) -> u64 {
        self.shuffle_sample_generation
    }

    pub(crate) fn queue_started(&mut self) {
        self.queue_start_generation = self.queue_start_generation.wrapping_add(1);
        self.queue_removals.clear();
    }
    pub fn promoting_next(&self) -> bool {
        self.promoting_next
    }
    pub fn shows_loading(&self) -> bool {
        self.state.loading() && (!self.promoting_next || self.waiting_for_next_pcm)
    }
    pub fn queue_removals(&self, now: Instant) -> impl Iterator<Item = QueueRemovalNotice> + '_ {
        self.queue_removals
            .iter()
            .map(|removal| removal.notice)
            .filter(move |notice| notice.expires > now)
    }

    pub(crate) fn expire_queue_removals(&mut self, now: Instant) {
        self.queue_removals
            .retain(|removal| removal.notice.expires > now);
    }
    pub(crate) fn begin(&mut self, track: Track, revision: u64) -> Operation {
        self.cancel();
        self.state = PlaybackState::Loading { paused: false };
        self.target = Some(track);
        self.revision = revision;
        let operation = Operation::new(self.generation);
        self.active = Some(operation.clone());
        operation
    }
    pub(crate) fn accepts(&self, key: RequestId) -> bool {
        self.active.as_ref().is_some_and(|op| op.key() == key)
    }
    pub(crate) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.repeat_cycle = None;
        self.promoting_next = false;
        self.waiting_for_next_pcm = false;
        if let Some(op) = self.active.take() {
            op.cancel.cancel();
        }
    }
    pub(crate) fn fail(&mut self, error: AppError) -> super::workflow::Effect {
        self.cancel();
        self.state = PlaybackState::Failed;
        super::workflow::Effect::Error(error)
    }
}

pub(crate) enum PlaybackMutation {
    Volume(f32),
    Shuffle(bool),
    Repeat(gramwave_domain::RepeatMode),
    Start(Vec<Track>, usize),
    Insert(Track, bool),
    InsertTracks(Vec<Track>, bool),
    EditQueueRange(usize, Vec<QueueEntryId>, QueueRangeEdit),
    MoveQueueRow(usize, QueueEntryId, usize),
    Remove(usize),
    Clear,
    Jump(QueueEntryId),
    PlayQueueRow(usize, QueueEntryId),
    Advance(bool),
    Previous,
    Stop,
    Current(Track),
}
impl PlaybackCore {
    /// Apply queue and playback preferences to the persistent read model.
    /// Domain Session owns occurrence IDs, ordering and navigation invariants.
    pub(crate) fn reduce_playback(
        &mut self,
        state: &mut State,
        command: PlaybackMutation,
    ) -> (Option<Track>, ChangeSet) {
        let session = !matches!(
            &command,
            PlaybackMutation::Volume(_) | PlaybackMutation::Repeat(_)
        );
        let settings = matches!(
            &command,
            PlaybackMutation::Volume(_)
                | PlaybackMutation::Shuffle(_)
                | PlaybackMutation::Repeat(_)
                | PlaybackMutation::Clear
        );
        if !matches!(
            &command,
            PlaybackMutation::Advance(_)
                | PlaybackMutation::Volume(_)
                | PlaybackMutation::Current(_)
        ) {
            self.repeat_cycle = None;
        }
        let mut play = None;
        match command {
            PlaybackMutation::Volume(value) => {
                if !value.is_finite() {
                    return (None, ChangeSet::default());
                }
                state.volume = value.clamp(0., 100.);
                if state.volume > 0. {
                    state.unmuted_volume = state.volume;
                }
            }
            PlaybackMutation::Shuffle(value) => {
                if state.shuffle == value {
                    return (None, ChangeSet::default());
                }
                state.shuffle = value;
                state.session.set_shuffle(value);
                self.queue_shuffle_generation = self.queue_shuffle_generation.wrapping_add(1);
            }
            PlaybackMutation::Repeat(value) => state.repeat = value,
            PlaybackMutation::Start(tracks, index) => {
                play = state
                    .session
                    .start(&tracks, index, state.shuffle)
                    .map(Into::into)
            }
            PlaybackMutation::Insert(track, next) => state.session.insert(track, next),
            PlaybackMutation::InsertTracks(tracks, next) => {
                if tracks.is_empty() {
                    return (None, ChangeSet::default());
                }
                state.session.insert_many(tracks, next);
            }
            PlaybackMutation::EditQueueRange(start, ids, edit) => {
                if !state.session.edit_timeline_range(start, &ids, edit) {
                    return (None, ChangeSet::default());
                }
            }
            PlaybackMutation::MoveQueueRow(from, id, to) => {
                state.session.move_timeline_row(from, id, to)
            }
            PlaybackMutation::Remove(index) => state.session.remove(index),
            PlaybackMutation::Clear => {
                state.session.clear();
                state.repeat = gramwave_domain::RepeatMode::Off;
            }
            PlaybackMutation::Jump(id) => {
                let index = state
                    .session
                    .remaining()
                    .iter()
                    .position(|t| t.entry_id == id);
                play = index
                    .and_then(|index| {
                        if state.session.deferred(index) {
                            state.session.play_deferred(index)
                        } else {
                            state.session.jump_to(index)
                        }
                    })
                    .map(Into::into);
            }
            PlaybackMutation::PlayQueueRow(index, id) => {
                play = state.session.play_timeline_row(index, id).map(Into::into)
            }
            PlaybackMutation::Advance(eof) => {
                play = state
                    .session
                    .advance_with_cycle(state.repeat, state.shuffle, eof, self.repeat_cycle.take())
                    .map(Into::into)
            }
            PlaybackMutation::Previous => play = state.session.previous().map(Into::into),
            PlaybackMutation::Stop => state.session.stop(),
            PlaybackMutation::Current(track) => {
                let id = track.entry_id;
                state.session.set_current(track.into(), id);
            }
        }
        let changes = ChangeSet {
            settings: settings.then(|| Settings::from(&*state)),
            session: session.then(|| state.session.clone()),
            ..Default::default()
        };
        (play, changes)
    }
}

#[cfg(test)]
mod mutation_tests {
    use super::*;
    use crate::core::{AppCore, CoreCommand};
    #[test]
    fn playback_preferences_persist_without_library_or_offline_snapshots() {
        let mut core = AppCore::new(State::default());
        core.handle(CoreCommand::Volume(42.));
        let delta = core.take_changes();
        assert_eq!(delta.settings.unwrap().volume, 42.);
        assert!(
            delta.session.is_none() && delta.offline.is_none() && delta.library_order.is_none()
        );
        assert!(
            delta.headers.is_empty() && delta.tracks.is_empty() && delta.track_order.is_empty()
        );
        core.handle(CoreCommand::Volume(f32::NAN));
        assert!(core.take_changes().is_empty());
        core.handle(CoreCommand::Start(
            vec![
                Track {
                    chat: 42,
                    message: 7,
                    ..Default::default()
                };
                3
            ],
            1,
        ));
        let delta = core.take_changes();
        let session = delta.session.unwrap();
        assert_eq!(session.snapshot().len(), 3);
        assert!(delta.settings.is_none() && delta.tracks.is_empty() && delta.headers.is_empty());
        core.handle(CoreCommand::Shuffle(true));
        let delta = core.take_changes();
        assert!(delta.settings.unwrap().shuffle);
        assert!(delta.session.is_some());
        assert!(delta.tracks.is_empty() && delta.headers.is_empty() && delta.offline.is_none());
    }

    #[test]
    fn playback_speed_toggle_remembers_last_non_normal_speed() {
        let mut playback = PlaybackCore::default();
        assert_eq!(playback.speed(), 1.);
        assert!(!playback.speed_enabled());
        assert_eq!(playback.toggle_speed(), 1.5);
        assert_eq!(playback.toggle_speed(), 1.);
        assert_eq!(playback.set_speed(1.), 1.);
        assert_eq!(playback.toggle_speed(), 1.5);
        assert_eq!(playback.set_speed(2.56), 2.5);
        assert_eq!(playback.set_speed(1.), 1.);
        assert_eq!(playback.toggle_speed(), 2.5);
    }
}
