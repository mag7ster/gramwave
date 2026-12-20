use crate::{Track, application, streaming, telegram, tr};
use eframe::egui;
use gramwave_application::AppCore;
use gramwave_application::telegram::TelegramUpdate;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

mod artwork;
pub(crate) mod covers;
pub(crate) struct PendingChatPin {
    id: i64,
    pinned: bool,
}
fn desktop_error_diagnostic(
    component: &str,
    operation: &str,
    error: &gramwave_application::AppError,
) -> Option<String> {
    use gramwave_application::AppError;
    let stage = |label: &str| match label {
        "Telegram" | "Telegram RPC" => Some("telegram_request"),
        "Message link" => Some("message_link"),
        "Offline download" | "download" => Some("offline_download"),
        "Audio shutdown" => Some("audio_shutdown"),
        "Artwork" | "artwork" => Some("artwork"),
        "System proxy listener" => Some("proxy_listener"),
        "Downloaded media file" => Some("offline_media_file"),
        "tasks" => Some("task_schedule"),
        _ => None,
    };
    let (kind, context, telegram_code) = match error {
        AppError::Cancelled => return None,
        AppError::Timeout(label) => ("timeout", stage(label), None),
        AppError::Overloaded(label) => ("overloaded", stage(label), None),
        AppError::Unavailable(label) => ("unavailable", stage(label), None),
        AppError::Storage(_) => ("storage", None, None),
        AppError::Telegram { code, .. } => ("telegram", None, Some(*code)),
        AppError::Player(_) => ("player", None, None),
        AppError::Protocol(_) => ("protocol", None, None),
        AppError::Panicked => ("task_panicked", None, None),
    };
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut record = format!(
        "timestamp_unix_ms={timestamp} component={component} operation={operation} outcome=failed error_kind={kind}"
    );
    if let Some(context) = context {
        record.push_str(&format!(" context={context}"));
    }
    if let Some(code) = telegram_code {
        record.push_str(&format!(" telegram_code={code}"));
    }
    Some(record)
}
pub(crate) enum Event {
    Noop,
    ConnectionInitialized {
        connection: u64,
        request: application::tasks::RequestId,
        result: Result<(), gramwave_application::AppError>,
    },
    ConnectionApplied(u64, Result<(), gramwave_application::AppError>),
    NextPlaybackPrepared(
        application::tasks::RequestId,
        Option<application::ports::QueuedPlayback>,
    ),
    Cache {
        connection: u64,
        job: super::cache::CacheJob,
        result: Result<crate::telegram::CacheReport, gramwave_application::AppError>,
        offline_sizes: Option<std::collections::HashMap<String, u64>>,
    },
    Application(gramwave_application::workflow::AppEvent),
    CacheHandoff {
        id: crate::domain::TrackId,
        path: String,
        result: Result<(), gramwave_application::AppError>,
    },
    Error(gramwave_application::AppError),
    Link(String),
    SourceChatError(String),
    ForgetArtwork(String),
    CoverDecoded(u64, String, Result<covers::DecodedCover, covers::CoverMiss>),
    PlaylistHead(
        u64,
        i64,
        usize,
        gramwave_application::tasks::RequestId,
        Result<Vec<gramwave_application::media::MediaTrack>, gramwave_application::AppError>,
    ),
    Emoji(
        gramwave_application::tasks::RequestId,
        Vec<(i64, crate::adapters::emoji::EmojiAsset)>,
    ),
}
pub(crate) enum RetryAction {
    Playback(gramwave_application::model::Track),
    Chat(i64),
    Reindex(i64),
    Offline(gramwave_application::model::Track),
    Catalog,
}
#[derive(Clone, PartialEq, Eq)]
struct PlaylistCacheKey {
    id: i64,
    library: u64,
    filters: [bool; 3],
    search: String,
    order: gramwave_domain::PlaylistOrder,
}
const RECENT_PLAYLIST_VIEWS: usize = 4;
const RECENT_PLAYLIST_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub(crate) struct PlaylistRow {
    pub(crate) source: usize,
    pub(crate) playlist_number: usize,
    pub(crate) library_id: u64,
    pub(crate) id: gramwave_domain::TrackId,
}

struct PlaylistCache {
    key: PlaylistCacheKey,
    rows: Arc<Vec<PlaylistRow>>,
    used: Instant,
}
pub(crate) struct DesktopApp {
    pub(crate) wake: fastframe_shell::Waker,
    playlist_cache: std::cell::RefCell<Vec<PlaylistCache>>,
    artwork_view: Option<artwork::PlaylistView>,
    artwork_prefetch: artwork::Prefetch,
    pub(crate) covers: std::cell::RefCell<covers::Covers>,
    pub(crate) options: crate::launch::LaunchOptions,
    pub(crate) progress: std::sync::Arc<crate::adapters::offline::Progress>,
    pub(crate) tasks: application::tasks::Scheduler,
    #[cfg(test)]
    pub(crate) test_rows: std::collections::BTreeMap<i64, (egui::Rect, egui::Rect)>,
    #[cfg(test)]
    pub(crate) test_row_ids: std::collections::BTreeMap<i64, egui::Id>,
    #[cfg(test)]
    pub(crate) test_play_buttons: std::collections::BTreeMap<i64, egui::Rect>,
    #[cfg(test)]
    pub(crate) test_queue_rows: std::collections::BTreeMap<
        gramwave_domain::QueueEntryId,
        (egui::Rect, egui::Rect, egui::Id),
    >,
    #[cfg(test)]
    pub(crate) test_seek: Option<(egui::Rect, egui::Id)>,
    #[cfg(test)]
    pub(crate) test_seeks: Vec<f64>,
    pub(crate) state: AppCore,
    pub(crate) db: Option<Box<dyn application::ports::Repository>>,
    pub(crate) root: PathBuf,
    pub(crate) tg: Option<telegram::Telegram>,
    pub(crate) updates: Option<mpsc::Receiver<TelegramUpdate>>,
    pub(crate) tx: mpsc::Sender<Event>,
    pub(crate) rx: mpsc::Receiver<Event>,
    pub(crate) control: Option<mpsc::Receiver<application::control::Pending>>,
    pub(crate) player: Option<Box<dyn application::ports::PlayerBackend>>,
    pub(crate) cache_playback: super::cache::CachePlayback,
    pub(crate) local_playback: Option<(crate::domain::TrackId, String)>,
    pub(crate) preparing_next: Option<(
        crate::domain::QueueEntryId,
        u64,
        application::tasks::Operation,
    )>,
    pub(crate) handoff_running: bool,
    pub(crate) handoff_retry: std::collections::HashMap<String, std::time::Instant>,
    pub(crate) offline_selected: std::collections::BTreeSet<i64>,
    pub(crate) offline_confirm: Option<Vec<i64>>,
    pub(crate) stream_base: String,
    pub(crate) server: Option<streaming::Server>,
    pub(crate) opened_chat: Option<i64>,
    pub(crate) playlist_order: gramwave_domain::PlaylistOrder,
    pub(crate) chat_query: String,
    pub(crate) chat_search_active: bool,
    pub(crate) pending_chat_pins: Vec<PendingChatPin>,
    pub(crate) image_wanted: Vec<i64>,
    pub(crate) custom_emoji: crate::emoji::CustomEmoji,
    pub(crate) track_wanted: Vec<Track>,
    pub(crate) search: String,
    pub(crate) status: String,
    pub(crate) inline_notice: Option<crate::ui::InlineNotice>,
    pub(crate) phone: String,
    pub(crate) code: String,
    pub(crate) password: String,
    pub(crate) seek_preview: Option<f64>,
    pub(crate) show_remaining_time: bool,
    pub(crate) error: String,
    pub(crate) error_retry: Option<RetryAction>,
    pub(crate) pane: crate::screens::WorkspacePane,
    pub(crate) keyboard: crate::screens::Keyboard,
    pub(crate) selection: crate::screens::Selection,
    pub(crate) demo: bool,
    pub(crate) demo_artwork: Option<tempfile::TempDir>,
    pub(crate) media: Option<fastframe_now_playing::NowPlaying>,
    pub(crate) tray: Option<crate::adapters::tray::Tray>,
    pub(crate) hidden: bool,
    pub(crate) wayland: bool,
    pub(crate) reopen_token: Option<String>,
    pub(crate) tray_focus: Option<crate::ui::TrayFocus>,
    pub(crate) show_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) last_auth_step: String,
    pub(crate) auth_error: String,
    pub(crate) connection_settings: crate::adapters::telegram_connection::ConnectionSettings,
    pub(crate) connection_draft: crate::adapters::telegram_connection::ConnectionSettings,
    pub(crate) connection_error: Option<String>,
    pub(crate) connection_applying: bool,
    pub(crate) reconnect_for_proxy: bool,
    connection_initializing: bool,
    deferred_authorization: Option<gramwave_application::telegram::AuthorizationState>,
    pub(crate) resend_at: Option<std::time::Instant>,
    pub(crate) quitting: bool,
    pub(crate) shutdown_finished: bool,
    pub(crate) shutdown_error: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    pub(crate) player_error: String,
    pub(crate) frames: usize,
    pub(crate) preview_started: std::time::Instant,
    pub(crate) preview_captured: bool,
    pub(crate) settings_open: bool,
    pub(crate) cache: super::cache::CacheState,
    pub(crate) last_link: String,
}
impl DesktopApp {
    pub(crate) fn new(wake: fastframe_shell::Waker) -> Result<Self, String> {
        let options = crate::launch::options().clone();
        let services = crate::bootstrap::Services::for_launch(&options, wake)?;
        Ok(Self::from_services(services, options))
    }
    #[cfg(test)]
    pub(crate) fn new_at(root: PathBuf, demo: bool) -> Self {
        let services =
            crate::bootstrap::Services::open(root, demo, false, false, Default::default()).unwrap();
        Self::from_services(services, Default::default())
    }
    fn from_services(
        services: crate::bootstrap::Services,
        options: crate::launch::LaunchOptions,
    ) -> Self {
        let crate::bootstrap::Services {
            wake,
            root,
            core: mut state,
            repository: db,
            player,
            player_error,
            tasks,
            media,
            tray,
            demo,
        } = services;
        state.enable_streamed_next(
            player
                .as_ref()
                .is_some_and(|player| player.prepares_streamed_next()),
        );
        let opened_chat = state.view().startup_chat();
        let (tx, rx) = mpsc::channel();
        let (connection_settings, connection_error) = if demo {
            (Default::default(), None)
        } else {
            match crate::adapters::telegram_connection::ConnectionSettings::load(&root) {
                Ok(settings) => (settings, None),
                Err(error) => (Default::default(), Some(error)),
            }
        };
        Self {
            progress: std::sync::Arc::new(crate::adapters::offline::Progress::new(wake.clone())),
            wake,
            playlist_cache: Default::default(),
            artwork_view: None,
            artwork_prefetch: Default::default(),
            covers: std::cell::RefCell::new(covers::Covers::open(&root, demo)),
            options: options.clone(),
            tasks,
            #[cfg(test)]
            test_rows: Default::default(),
            #[cfg(test)]
            test_row_ids: Default::default(),
            #[cfg(test)]
            test_play_buttons: Default::default(),
            #[cfg(test)]
            test_queue_rows: Default::default(),
            #[cfg(test)]
            test_seek: None,
            #[cfg(test)]
            test_seeks: vec![],
            state,
            db,
            root,
            tg: None,
            updates: None,
            tx,
            rx,
            control: None,
            player,
            player_error,
            cache_playback: Default::default(),
            local_playback: None,
            preparing_next: None,
            handoff_running: false,
            handoff_retry: Default::default(),
            offline_selected: Default::default(),
            offline_confirm: None,
            shutdown_finished: false,
            shutdown_error: Default::default(),
            stream_base: String::new(),
            server: None,
            opened_chat,
            chat_query: String::new(),
            chat_search_active: false,
            pending_chat_pins: Vec::new(),
            image_wanted: Vec::new(),
            custom_emoji: Default::default(),
            track_wanted: Vec::new(),
            search: String::new(),
            playlist_order: Default::default(),
            inline_notice: None,
            status: if demo {
                tr("Demo mode · not connected to Telegram")
            } else {
                tr("Connect Telegram to discover your music")
            },
            phone: String::new(),
            code: String::new(),
            password: String::new(),
            seek_preview: None,
            show_remaining_time: false,
            error: String::new(),
            error_retry: None,
            pane: Default::default(),
            keyboard: Default::default(),
            selection: Default::default(),
            demo,
            demo_artwork: None,
            media,
            tray,
            hidden: false,
            wayland: false,
            reopen_token: None,
            tray_focus: None,
            show_requested: Default::default(),
            last_auth_step: String::new(),
            connection_draft: connection_settings.clone(),
            connection_settings,
            connection_error,
            connection_applying: false,
            reconnect_for_proxy: false,
            connection_initializing: false,
            deferred_authorization: None,
            auth_error: if options.preview_auth.as_deref() == Some("error") {
                tr("That code is incorrect. Please try again.")
            } else {
                String::new()
            },
            resend_at: None,
            quitting: false,
            frames: 0,
            preview_started: std::time::Instant::now(),
            preview_captured: false,
            settings_open: false,
            cache: Default::default(),
            last_link: String::new(),
        }
    }
    pub(crate) fn persist(&mut self) {
        let changes = self.state.take_changes();
        if let Some(db) = &self.db
            && let Err(error) = db.apply(changes.clone())
        {
            self.state.retain_changes(changes);
            self.error = error.to_string();
        }
    }
    pub(crate) fn library_command(
        &mut self,
        command: gramwave_application::library::LibraryCommand,
    ) {
        let effects = self.state.library_command(command);
        self.run_effects(effects);
    }
    pub(crate) fn connect(&mut self) {
        self.core_command(gramwave_application::commands::AppCommand::Connect);
    }
    pub(crate) fn connect_native(&mut self) {
        self.auth_error.clear();
        self.error.clear();
        self.stream_base.clear();
        if let Some(server) = self.server.take() {
            server.stop();
        }
        match crate::bootstrap::connect(self.tasks.handle(), self.wake.clone()) {
            Ok(connection) => {
                match connection.streaming {
                    Ok((base, server)) => {
                        self.stream_base = base;
                        self.server = Some(server);
                    }
                    Err(error) => self.error = error,
                }
                self.library_command(gramwave_application::library::LibraryCommand::Connected(
                    connection.telegram.connection,
                ));
                self.connection_initializing = true;
                self.deferred_authorization = None;
                self.tg = Some(connection.telegram);
                self.cache = Default::default();
                self.updates = Some(connection.updates);
                self.status = tr("Connecting…");
            }
            Err(error) => self.error = error,
        }
    }
    pub(crate) fn chat_search_indices(&self, searching: bool, query: &str) -> Vec<usize> {
        let state = self.state.view();
        let mut indices = state.sidebar_chats(searching, query);
        let mut seen = std::collections::HashSet::new();
        indices.retain(|&i| seen.insert(state.playlists[i].id));
        let search = self.state.library().search();
        if searching && !query.is_empty() && search.query == query {
            indices.extend(
                state
                    .playlists
                    .iter()
                    .enumerate()
                    .filter_map(|(i, playlist)| {
                        (playlist.in_chat_search()
                            && search.ids.contains(&playlist.id)
                            && seen.insert(playlist.id))
                        .then_some(i)
                    }),
            );
        }
        indices
    }

    pub(crate) fn poll_chat_search(&mut self, ctx: &egui::Context) {
        let query = if self.chat_search_active {
            self.chat_query.clone()
        } else {
            String::new()
        };
        self.library_command(gramwave_application::library::LibraryCommand::Search {
            query,
            now: std::time::Instant::now(),
            force: false,
        });
        if let Some(at) = self.state.library().search_deadline() {
            ctx.request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
        }
    }
    pub(crate) fn request_visible_media(&mut self, ctx: &egui::Context) {
        use gramwave_application::library::LibraryCommand;
        let artwork_view = self.artwork_view.take();
        self.request_custom_emoji(ctx);
        if self.settings_open {
            return;
        }
        if self.cache.clearing_images {
            return;
        }
        let now = std::time::Instant::now();
        let mut tracks = std::mem::take(&mut self.track_wanted);
        let mut images = std::mem::take(&mut self.image_wanted);
        let mut retry = None;
        for id in images.drain(..) {
            let force = self
                .artwork_path(id)
                .is_some_and(|path| self.cover_needs_file(path));
            if self.state.library().media_requests_in_flight() < 4 {
                self.library_command(LibraryCommand::RequestArtwork { id, now, force });
            }
            retry = retry
                .into_iter()
                .chain(
                    self.state
                        .library()
                        .artwork_retry_at(id)
                        .filter(|at| *at > now),
                )
                .min();
        }
        for track in tracks.drain(..) {
            let id = track.id();
            if self.state.library().media_requests_in_flight() < 4 {
                self.library_command(LibraryCommand::RequestMedia {
                    track: track.into(),
                    now,
                });
            }
            retry = retry
                .into_iter()
                .chain(
                    self.state
                        .library()
                        .media_retry_at(id)
                        .filter(|at| *at > now),
                )
                .min();
        }
        self.track_wanted = tracks;
        self.image_wanted = images;
        let visible = self.covers.get_mut().visible_requests();
        self.request_playlist_artwork(ctx, artwork_view, now);
        self.pump_cover_decodes(visible);
        if let Some(at) = retry {
            ctx.request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
        }
    }
    pub(crate) fn retry_chat_search(&mut self) {
        self.library_command(gramwave_application::library::LibraryCommand::Search {
            query: self.chat_query.clone(),
            now: std::time::Instant::now(),
            force: true,
        });
    }
    pub(crate) fn sync(&mut self) {
        self.library_command(gramwave_application::library::LibraryCommand::RefreshCatalog);
    }
    pub(crate) fn open_chat(&mut self, index: usize) {
        if let Some(chat) = self.state.view().playlists.get(index).map(|p| p.id) {
            self.core_command(gramwave_application::commands::AppCommand::OpenPlaylist(
                chat,
            ));
        }
    }
    pub(crate) fn play(&mut self, track: impl Into<Track>) {
        let track: Track = track.into();
        self.core_command(gramwave_application::commands::AppCommand::Play(
            track.into(),
        ));
    }
    pub(crate) fn reindex_chat(&mut self, chat: i64) {
        self.library_command(gramwave_application::library::LibraryCommand::Reindex(chat));
    }
    pub(crate) fn retry_error(&mut self) {
        self.error.clear();
        match self.error_retry.take() {
            Some(RetryAction::Playback(t)) => self.play(t),
            Some(RetryAction::Chat(id)) => {
                if let Some(i) = self.state.view().playlists.iter().position(|p| p.id == id) {
                    self.open_chat(i);
                }
            }
            Some(RetryAction::Offline(t)) if self.state.offline().pending.contains_key(&t.id()) => {
                self.pin(t)
            }
            Some(RetryAction::Offline(_)) => {}
            Some(RetryAction::Catalog) => self.sync(),
            Some(RetryAction::Reindex(chat)) => self.reindex_chat(chat),
            None => {}
        }
    }
    #[cfg(test)]
    pub(crate) fn start_session<T: Clone + Into<gramwave_application::model::Track>>(
        &mut self,
        tracks: &[T],
        index: usize,
    ) {
        self.core_command(gramwave_application::commands::AppCommand::StartSession(
            tracks.iter().cloned().map(Into::into).collect(),
            index,
        ));
    }
    pub(crate) fn expire_playlist_views(&self, now: Instant) -> Option<Instant> {
        let version = self.state.library_version();
        let mut cache = self.playlist_cache.borrow_mut();
        cache.retain(|entry| {
            entry.key.library == version
                && (self.opened_chat == Some(entry.key.id)
                    || now.saturating_duration_since(entry.used) < RECENT_PLAYLIST_AGE)
        });
        cache
            .iter()
            .filter(|entry| self.opened_chat != Some(entry.key.id))
            .map(|entry| entry.used + RECENT_PLAYLIST_AGE)
            .min()
    }

    pub(crate) fn remember_closed_playlist(&self) {
        let now = Instant::now();
        for entry in self.playlist_cache.borrow_mut().iter_mut() {
            if self.opened_chat == Some(entry.key.id) {
                entry.used = now;
            }
        }
    }

    pub(crate) fn playlist_rows(&self, selected: usize) -> Arc<Vec<PlaylistRow>> {
        let playlist = &self.state.view().playlists[selected];
        let key = PlaylistCacheKey {
            id: playlist.id,
            library: self.state.library_version(),
            filters: playlist.filters,
            search: self.search.clone(),
            order: self.playlist_order,
        };
        let now = Instant::now();
        self.expire_playlist_views(now);
        let mut cache = self.playlist_cache.borrow_mut();
        if let Some(position) = cache.iter().position(|entry| entry.key == key) {
            let mut entry = cache.remove(position);
            entry.used = now;
            let rows = Arc::clone(&entry.rows);
            cache.push(entry);
            return rows;
        }

        let query = self.search.to_lowercase();
        let mut ordered: Vec<_> = (0..playlist.tracks.len())
            .filter(|&source| playlist.filters[usize::from(playlist.tracks[source].kind)])
            .collect();
        if self.playlist_order == gramwave_domain::PlaylistOrder::OldestFirst {
            ordered.reverse();
        }
        let rows = Arc::new(
            ordered
                .into_iter()
                .enumerate()
                .filter_map(|(index, source)| {
                    let track = &playlist.tracks[source];
                    (query.is_empty()
                        || format!("{} {}", track.title, track.artist)
                            .to_lowercase()
                            .contains(&query))
                    .then(|| PlaylistRow {
                        source,
                        playlist_number: index + 1,
                        library_id: track.library_id,
                        id: track.id(),
                    })
                })
                .collect(),
        );
        if cache.len() == RECENT_PLAYLIST_VIEWS {
            cache.remove(0);
        }
        cache.push(PlaylistCache {
            key,
            rows: Arc::clone(&rows),
            used: now,
        });
        rows
    }

    pub(crate) fn playlist_row_track(
        &self,
        selected: usize,
        row: PlaylistRow,
    ) -> &gramwave_application::model::Track {
        &self.state.view().playlists[selected].tracks[row.source]
    }

    #[cfg(test)]
    pub(crate) fn playlist_tracks(&self, selected: usize) -> Vec<Track> {
        self.playlist_rows(selected)
            .iter()
            .map(|&row| {
                let mut track: Track = self.playlist_row_track(selected, row).clone().into();
                track.playlist_number = row.playlist_number;
                track
            })
            .collect()
    }

    pub(crate) fn play_playlist_from(
        &mut self,
        selected: usize,
        start: gramwave_application::commands::PlaylistStart,
    ) {
        let chat = self.state.view().playlists[selected].id;
        self.core_command(gramwave_application::commands::AppCommand::StartPlaylist {
            chat,
            start,
            order: self.playlist_order,
        });
    }
    pub(crate) fn select_playlist_row(&mut self, index: usize) {
        let Some(selected) = self
            .opened_chat
            .and_then(|id| self.state.view().playlists.iter().position(|p| p.id == id))
        else {
            return;
        };
        let tracks = self.playlist_rows(selected);
        let Some(track) = tracks.get(index) else {
            return;
        };
        if self
            .state
            .view()
            .session
            .current()
            .as_ref()
            .is_some_and(|c| c.id() == track.id)
        {
            self.set_paused(!self.state.playback().state().paused());
        } else {
            self.play_playlist_from(
                selected,
                gramwave_application::commands::PlaylistStart::Track(track.library_id),
            );
        }
    }
    pub(crate) fn set_paused(&mut self, value: bool) {
        self.core_command(gramwave_application::commands::AppCommand::Pause(value));
    }
    pub(crate) fn toggle_mute(&mut self) {
        self.set_volume(if self.state.view().volume == 0. {
            self.state.view().unmuted_volume.max(1.)
        } else {
            0.
        });
    }
    pub(crate) fn set_volume(&mut self, value: f32) {
        self.core_command(gramwave_application::commands::AppCommand::Volume(value));
    }
    pub(crate) fn pin(&mut self, track: impl Into<gramwave_application::model::Track>) {
        self.core_command(gramwave_application::commands::AppCommand::SaveTrack(
            track.into(),
        ));
    }
    pub(crate) fn link(&self, id: gramwave_domain::TrackId) {
        let Some(tg) = self.tg.clone() else { return };
        let (chat, message) = (id.chat, id.message);
        self.async_event(
            gramwave_application::tasks::JobClass::Interactive,
            0,
            async move {
                match tg.message_link(chat, message, &Default::default()).await {
                    Ok(link) => Event::Link(link),
                    Err(e) => Event::Error(e),
                }
            },
            Event::Error,
        );
    }
    pub(crate) fn media_track(&self, track: gramwave_application::model::Track) -> Track {
        let mut view: Track = self.state.media_track(track).into();
        view.pinned = self.state.offline().path(view.id()).map(str::to_owned);
        view
    }
    pub(crate) fn artwork_path(&self, id: i64) -> Option<&str> {
        self.state.library().artwork_path(id)
    }
    pub(crate) fn report_error(
        &mut self,
        component: &str,
        operation: &str,
        error: &gramwave_application::AppError,
    ) {
        if let Some(record) = desktop_error_diagnostic(component, operation, error) {
            eprintln!("{record}");
            self.error = error.to_string();
        }
    }
    pub(crate) fn toggle_chat_pin(&mut self, id: i64) {
        self.core_command(gramwave_application::commands::AppCommand::ToggleChatPin(
            id,
        ));
    }
    pub(crate) fn chat_is_pinned(&self, id: i64) -> bool {
        self.pending_chat_pins
            .iter()
            .find(|pin| pin.id == id)
            .map_or_else(
                || self.state.view().chat_pins.contains(&id),
                |pin| pin.pinned,
            )
    }
    pub(crate) fn toggle_chat_pin_in_search(&mut self, id: i64) {
        let actual = self.state.view().chat_pins.contains(&id);
        let current = self.chat_is_pinned(id);
        let pinned = !current;
        if pinned == actual {
            self.pending_chat_pins.retain(|pin| pin.id != id);
        } else if let Some(pending) = self.pending_chat_pins.iter_mut().find(|pin| pin.id == id) {
            pending.pinned = pinned;
        } else {
            self.pending_chat_pins.push(PendingChatPin { id, pinned });
        }
    }
    pub(crate) fn toggle_chat_pin_action(&mut self, id: i64) {
        if self.chat_search_active {
            self.toggle_chat_pin_in_search(id);
        } else {
            self.toggle_chat_pin(id);
        }
    }
    pub(crate) fn set_chat_search_active(&mut self, active: bool) {
        if self.chat_search_active && !active {
            self.commit_search_chat_pins();
        }
        self.chat_search_active = active;
    }
    fn commit_search_chat_pins(&mut self) {
        for pin in std::mem::take(&mut self.pending_chat_pins) {
            let currently_pinned = self.state.view().chat_pins.contains(&pin.id);
            if currently_pinned != pin.pinned {
                self.toggle_chat_pin(pin.id);
            }
        }
    }
    pub(crate) fn process(&mut self, ctx: &egui::Context) -> usize {
        let mut processed = 0;
        if let Some((generation, status)) = self.progress.take()
            && generation == self.state.offline().generation()
        {
            self.status = status;
        }
        if let Some(error) = self.db.as_ref().and_then(|db| db.error()) {
            self.error_retry = None;
            self.error = error.to_string();
        }
        let mut updates = Vec::new();
        if let Some(rx) = &self.updates {
            updates.extend(rx.try_iter().take(128));
        }
        if updates.len() == 128 {
            self.wake.wake();
        }
        for update in updates {
            processed += 1;
            if let TelegramUpdate::File(file) = &update
                && let Some(path) = file.path.as_deref().filter(|_| file.complete)
            {
                self.covers.get_mut().file_ready(path);
            }
            match update {
                TelegramUpdate::Authorization(state) => {
                    use gramwave_application::telegram::AuthorizationState;
                    if state == AuthorizationState::Closed {
                        self.connection_initializing = false;
                        self.connection_applying = false;
                        self.deferred_authorization = None;
                        let reconnect = std::mem::take(&mut self.reconnect_for_proxy);
                        self.core_event(gramwave_application::workflow::AppEvent::Authorization(
                            state,
                        ));
                        if reconnect && self.tg.is_none() {
                            self.connect();
                        }
                        break;
                    }
                    if self.reconnect_for_proxy {
                        continue;
                    }
                    if self.connection_initializing
                        && !matches!(
                            state,
                            AuthorizationState::Parameters | AuthorizationState::Closing
                        )
                    {
                        self.deferred_authorization = Some(state);
                    } else {
                        self.core_event(gramwave_application::workflow::AppEvent::Authorization(
                            state,
                        ));
                    }
                }
                update => self.library_command(
                    gramwave_application::library::LibraryCommand::Source(update),
                ),
            }
        }
        let connection = self.tg.as_ref().map(|telegram| telegram.connection);
        self.covers.get_mut().new_connection(connection);
        self.custom_emoji
            .set_connection(self.emoji_telegram().map(|telegram| telegram.connection));
        let mut received = 0;
        for _ in 0..128 {
            let Ok(e) = self.rx.try_recv() else {
                break;
            };
            processed += 1;
            received += 1;
            match e {
                Event::Noop => {}
                Event::ConnectionInitialized {
                    connection: id,
                    request,
                    result,
                } if connection == Some(id) && !self.reconnect_for_proxy => {
                    let ready = result.is_ok();
                    self.core_event(gramwave_application::workflow::AppEvent::Authenticated {
                        request,
                        result,
                    });
                    if ready {
                        self.connection_initializing = false;
                        if let Some(state) = self.deferred_authorization.take() {
                            self.core_event(
                                gramwave_application::workflow::AppEvent::Authorization(state),
                            );
                        }
                    }
                }
                Event::ConnectionApplied(id, result) if connection == Some(id) => {
                    self.connection_applying = false;
                    if let Err(error) = result {
                        self.connection_error = Some(error.to_string());
                    }
                }
                Event::ConnectionInitialized { .. } | Event::ConnectionApplied(..) => {}
                Event::NextPlaybackPrepared(request, next) => {
                    self.next_playback_prepared(request, next)
                }
                Event::Cache {
                    connection,
                    job,
                    result,
                    offline_sizes,
                } => self.cache_finished(connection, job, result, offline_sizes),
                Event::ForgetArtwork(path) => self.covers.get_mut().evicted(&path),
                Event::CoverDecoded(generation, path, result) => {
                    self.covers.get_mut().complete(generation, path, result)
                }
                Event::PlaylistHead(connection, chat, kind, request, result) => {
                    self.playlist_head_finished(connection, chat, kind, request, result)
                }
                Event::Emoji(request, assets) => self.custom_emoji.complete(request, assets),
                Event::CacheHandoff { id, path, result } => {
                    self.handoff_running = false;
                    if result.is_ok() {
                        self.handoff_retry.remove(&path);
                        self.core_event(
                            gramwave_application::workflow::AppEvent::OfflineHandoffFinished {
                                id,
                                path,
                            },
                        );
                    } else if self
                        .state
                        .offline()
                        .copies
                        .get(&id)
                        .is_some_and(|copy| copy.path == path)
                    {
                        self.handoff_retry.insert(
                            path,
                            std::time::Instant::now() + std::time::Duration::from_secs(30),
                        );
                    }
                }
                Event::Application(event) => self.core_event(event),
                Event::Error(s) => {
                    self.report_error("telegram", "message_link", &s);
                    self.error_retry = None;
                }
                Event::Link(s) => {
                    self.last_link = s.clone();
                    ctx.copy_text(s);
                    self.status = tr("Link copied");
                    self.set_inline_notice(self.status.clone(), false);
                }
                Event::SourceChatError(message) => self.set_inline_notice(message, false),
            }
        }
        if received == 128 {
            self.wake.wake();
        }
        processed
    }
}

pub(crate) fn tray_icon(size: usize) -> Vec<u8> {
    egui_extras::image::load_svg_bytes_with_size(
        crate::design::APP_ICON,
        egui::load::SizeHint::Width(size as u32),
        &Default::default(),
    )
    .expect("bundled Gramwave icon must be a valid SVG")
    .pixels
    .into_iter()
    .flat_map(|pixel| pixel.to_srgba_unmultiplied())
    .collect()
}

#[cfg(test)]
#[path = "controller/tests.rs"]
mod tests;
