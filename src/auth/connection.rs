use crate::{
    App, Event,
    adapters::telegram_connection::{Mode, ProxyType},
    design, tr,
};
use eframe::egui;
use gramwave_application::telegram::AuthorizationState;

impl App {
    pub(crate) fn connection_settings_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(tr("Connection settings"))
            .default_open(self.demo && self.options.preview_auth.as_deref() == Some("connection"))
            .show(ui, |ui| {
                let draft = &mut self.connection_draft;
                ui.add_enabled_ui(!self.connection_applying, |ui| {
                    ui.radio_value(
                        &mut draft.mode,
                        Mode::System,
                        tr("Use system proxy settings"),
                    );
                    ui.radio_value(&mut draft.mode, Mode::Direct, tr("No proxy"));
                    ui.radio_value(&mut draft.mode, Mode::Manual, tr("Manual proxy"));
                    if draft.mode == Mode::Manual {
                        egui::ComboBox::from_label(tr("Proxy type"))
                            .selected_text(proxy_kind(draft.kind))
                            .show_ui(ui, |ui| {
                                for kind in [ProxyType::Socks5, ProxyType::Http, ProxyType::Mtproto]
                                {
                                    ui.selectable_value(&mut draft.kind, kind, proxy_kind(kind));
                                }
                            });
                        field(ui, tr("Proxy server"), &mut draft.host, false);
                        field(ui, tr("Proxy port"), &mut draft.port, false);
                        if draft.kind == ProxyType::Mtproto {
                            field(ui, tr("MTProto secret"), &mut draft.secret, true);
                        } else {
                            field(ui, tr("Proxy username"), &mut draft.username, false);
                            field(ui, tr("Proxy password"), &mut draft.password, true);
                        }
                    }
                });
                if self.connection_applying {
                    ui.label(tr("Applying connection settings…"));
                } else if design::primary(ui, tr("Apply")).clicked() {
                    self.apply_proxy_settings();
                }
                let error = self
                    .connection_error
                    .clone()
                    .or_else(|| self.tg.as_ref().and_then(|tg| tg.system_proxy_error()));
                if let Some(error) = error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
    }

    fn apply_proxy_settings(&mut self) {
        let settings = self.connection_draft.clone();
        let result = settings.validate().and_then(|()| {
            if self.demo {
                Ok(())
            } else {
                settings.save(&self.root)
            }
        });
        if let Err(error) = result {
            self.connection_error = Some(error);
            return;
        }
        self.connection_settings = settings.clone();
        self.connection_error = None;
        self.auth_error.clear();
        if self.demo || crate::auth::TELEGRAM_CREDENTIALS.is_none() {
            return;
        }
        let Some(tg) = self.tg.clone() else {
            self.connect();
            return;
        };
        self.connection_applying = true;
        if self.state.auth().state() != &AuthorizationState::Ready {
            self.reconnect_for_proxy = true;
            tg.close_connection();
            return;
        }
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.tasks.handle().spawn(async move {
            let result = tg.apply_connection(&settings, &Default::default()).await;
            let _ = tx.send(Event::ConnectionApplied(tg.connection, result));
            wake.wake();
        });
    }
}

fn proxy_kind(kind: ProxyType) -> &'static str {
    match kind {
        ProxyType::Socks5 => "SOCKS5",
        ProxyType::Http => "HTTP CONNECT",
        ProxyType::Mtproto => "MTProto",
    }
}

fn field(ui: &mut egui::Ui, label: String, value: &mut String, secret: bool) {
    let label = ui.label(label);
    ui.add(egui::TextEdit::singleline(value).password(secret))
        .labelled_by(label.id);
}
