//! Native service construction lives at the desktop composition boundary.
use crate::{
    adapters::{storage, streaming, telegram, tray::Tray},
    application::ports::{PlayerBackend, Repository},
    identity::{APP_ID, APP_NAME},
    launch::LaunchOptions,
};
use fastframe_shell::Waker;
use gramwave_application::{AppCore, tasks::Scheduler, telegram::TelegramUpdate};
use std::{path::PathBuf, sync::mpsc};

pub(crate) struct Services {
    pub wake: Waker,
    pub root: PathBuf,
    pub core: AppCore,
    pub repository: Option<Box<dyn Repository>>,
    pub player: Option<Box<dyn PlayerBackend>>,
    pub player_error: String,
    pub tasks: Scheduler,
    pub media: Option<fastframe_now_playing::NowPlaying>,
    pub tray: Option<Tray>,
    pub demo: bool,
}
impl Services {
    pub(crate) fn for_launch(options: &LaunchOptions, wake: Waker) -> Result<Self, String> {
        let root = if options.demo {
            PathBuf::new()
        } else {
            data_root()?
        };
        Self::open(
            root,
            options.demo,
            options.desktop_integrations,
            options.headless,
            wake,
        )
    }
    pub(crate) fn open(
        root: PathBuf,
        demo: bool,
        desktop_integrations: bool,
        headless: bool,
        wake: Waker,
    ) -> Result<Self, String> {
        let (repository, state, offline) = if demo {
            (None, crate::demo::state(), Default::default())
        } else {
            std::fs::create_dir_all(&root).map_err(|e| format!("create app data: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).ok();
            }
            let (mut store, state) =
                storage::Store::open_with_wake(&root.join("library.sqlite"), wake.clone())?;
            let mut offline = store.take_offline();
            crate::adapters::offline::recover_metadata(&root.join("offline"), &mut offline);
            (Some(Box::new(store) as Box<dyn Repository>), state, offline)
        };
        let tasks = Scheduler::new();
        let (player, player_error) = if demo {
            (None, String::new())
        } else {
            #[cfg(feature = "audio")]
            match crate::adapters::audio_output::Player::new(wake.clone(), tasks.handle()) {
                Ok(player) => (
                    Some(Box::new(player) as Box<dyn PlayerBackend>),
                    String::new(),
                ),
                Err(error) => (None, error),
            }
            #[cfg(not(feature = "audio"))]
            (
                None,
                crate::tr("This build does not include audio playback"),
            )
        };
        let desktop = !demo || desktop_integrations;
        let media = desktop.then(|| {
            let wake = wake.clone();
            let mut app = fastframe_now_playing::App::new(APP_ID, APP_NAME);
            app.can_raise = !headless;
            fastframe_now_playing::NowPlaying::start(app, move || wake.wake())
        });
        let tray = if desktop && !headless {
            Tray::spawn(wake.clone())
        } else {
            None
        };
        Ok(Self {
            wake,
            root,
            core: AppCore::with_offline(state, offline),
            repository,
            player,
            player_error,
            tasks,
            media,
            tray,
            demo,
        })
    }
}
#[cfg(target_os = "linux")]
fn data_root() -> Result<PathBuf, String> {
    Ok(std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
        .join(APP_ID))
}

#[cfg(not(target_os = "linux"))]
fn data_root() -> Result<PathBuf, String> {
    directories::BaseDirs::new()
        .map(|dirs| dirs.data_local_dir().join(APP_ID))
        .ok_or_else(|| crate::tr("Cannot locate the user data directory"))
}

pub(crate) struct Connection {
    pub telegram: telegram::Telegram,
    pub updates: mpsc::Receiver<TelegramUpdate>,
    pub streaming: Result<(String, streaming::Server), String>,
}
/// Connect lazily after credentials are available, using the one desktop runtime.
pub(crate) fn connect(handle: tokio::runtime::Handle, wake: Waker) -> Result<Connection, String> {
    let (telegram, updates) = telegram::Telegram::start(wake)?;
    telegram.offline();
    telegram.configure_cache();
    let streaming = streaming::serve(telegram.clone(), handle);
    Ok(Connection {
        telegram,
        updates,
        streaming,
    })
}
