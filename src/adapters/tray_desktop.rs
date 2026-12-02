use crate::{application::controller::tray_icon, identity, tr};
use fastframe_shell::Waker;
use fastframe_tray::{Config, MenuItem};

pub(crate) enum Event {
    Toggle(Option<String>),
    Show(Option<String>),
    PlayPause,
    Next,
    Quit,
}

pub(crate) struct Tray(fastframe_tray::Tray);

impl Tray {
    pub(crate) fn spawn(wake: Waker) -> Option<Self> {
        fastframe_tray::Tray::spawn(
            Config {
                id: identity::APP_ID,
                title: identity::APP_NAME.into(),
                icon: tray_icon,
                template_icon: Some(tray_icon),
                themed_icon: false,
                menu: vec![
                    MenuItem::action("show", tr("Show player")),
                    MenuItem::action("play-pause", tr("Play / pause")),
                    MenuItem::action("next", tr("Next")),
                    MenuItem::Separator,
                    MenuItem::action("quit", tr("Quit")),
                ],
            },
            move || wake.wake(),
        )
        .map(Self)
    }

    pub(crate) fn attach(&mut self) {
        self.0.attach();
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.0.is_shown()
    }

    pub(crate) fn events(&self) -> Vec<Event> {
        use fastframe_tray::Event as Native;
        self.0
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Native::Toggle => Some(Event::Toggle(None)),
                Native::Show | Native::Menu("show") => Some(Event::Show(None)),
                Native::Menu("play-pause") => Some(Event::PlayPause),
                Native::Menu("next") => Some(Event::Next),
                Native::Menu("quit") => Some(Event::Quit),
                _ => None,
            })
            .collect()
    }
}
