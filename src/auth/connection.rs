use crate::{
    App, Event,
    adapters::telegram_connection::{Mode, ProxyType},
    design, tr,
};
use eframe::egui;
use gramwave_application::telegram::AuthorizationState;

impl App {
    pub(crate) fn sign_in_connection_ui(&mut self, ui: &mut egui::Ui) {
        use egui::collapsing_header::CollapsingState;
        let id = ui.make_persistent_id("sign-in-connection-settings");
        let preview = self.demo && self.options.preview_auth.as_deref() == Some("connection");
        let mut section = CollapsingState::load_with_default_open(ui.ctx(), id, preview);
        let width = ui.available_width();
        let label = tr("Connection settings");
        let response = design::choice_button(ui, section.is_open(), |ink| {
            egui::Button::image_and_text(
                design::Icon::Settings.image(ink, 17.),
                egui::RichText::new(&label).color(ink),
            )
            .min_size(egui::vec2(width, 36.))
        });
        if response.clicked() {
            section.toggle(ui);
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::CollapsingHeader,
                ui.is_enabled(),
                section.is_open(),
                &label,
            )
        });
        let openness = section.openness(ui.ctx());
        let center = response.rect.right_center() - egui::vec2(16., 0.);
        let rotation = egui::emath::Rot2::from_angle(std::f32::consts::FRAC_PI_2 * openness);
        let stroke = egui::Stroke::new(1.7, design::colors(ui).muted);
        ui.painter().add(egui::Shape::line(
            [
                egui::vec2(-2., -4.),
                egui::vec2(2., 0.),
                egui::vec2(-2., 4.),
            ]
            .map(|point| center + rotation * point)
            .to_vec(),
            stroke,
        ));
        let open = section.is_open();
        section.show_body_unindented(ui, |ui| {
            ui.multiply_opacity(openness);
            ui.add_enabled_ui(open, |ui| {
                design::settings_card(ui, |ui| self.connection_settings_ui(ui));
            });
        });
        ui.add_space(6.);
    }

    pub(crate) fn connection_settings_ui(&mut self, ui: &mut egui::Ui) {
        let draft = &mut self.connection_draft;
        ui.add_enabled_ui(!self.connection_applying, |ui| {
            for (mode, label) in [
                (Mode::System, tr("Use system proxy settings")),
                (Mode::Direct, tr("No proxy")),
                (Mode::Manual, tr("Manual proxy")),
            ] {
                if connection_choice(ui, label, draft.mode == mode) {
                    draft.mode = mode;
                }
            }
            if draft.mode == Mode::Manual {
                ui.add_space(4.);
                ui.label(tr("Proxy type"));
                for kind in [ProxyType::Socks5, ProxyType::Http, ProxyType::Mtproto] {
                    if connection_choice(ui, proxy_kind(kind).to_owned(), draft.kind == kind) {
                        draft.kind = kind;
                    }
                }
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
        ui.add_space(4.);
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

fn connection_choice(ui: &mut egui::Ui, label: String, active: bool) -> bool {
    let width = ui.available_width();
    let response = design::choice_button(ui, active, |ink| {
        let text = if active {
            format!("✓ {label}")
        } else {
            label.clone()
        };
        egui::Button::new(egui::RichText::new(text).color(ink)).min_size(egui::vec2(width, 36.))
    });
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            &label,
        )
    });
    response.clicked()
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
    ui.add(
        egui::TextEdit::singleline(value)
            .password(secret)
            .margin(egui::vec2(12., 8.))
            .background_color(design::colors(ui).panel)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
}
