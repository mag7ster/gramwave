#[cfg(target_os = "linux")]
mod daemon;
mod services;
use crate::{App, demo};
use eframe::egui;
use fastframe_shell::{Closed, Headless, Held, Resident, Shell, Waker};
pub(crate) use services::{Services, connect};
struct Window {
    app: Held<App>,
}
impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut *self.app, ctx, frame);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut *self.app, ui, frame);
        fastframe_titlebar::resize(ui);
    }
    #[cfg(target_os = "linux")]
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(tray) = &self.app.tray {
            tray.set_window(None);
        }
    }
}
impl Resident for App {
    fn closed(&self) -> Closed {
        if self.hidden && !self.quitting {
            Closed::Hide
        } else {
            Closed::Quit
        }
    }
    fn window_gone(&mut self) {
        self.set_chat_search_active(false);
        self.custom_emoji.release_textures();
        self.covers.get_mut().release_textures();
        self.hidden = false;
        self.tray_focus = None;
        self.wayland = false;
    }
    fn headless_frame(&mut self, ctx: &egui::Context) -> Headless {
        let wait = self
            .background(ctx, false)
            .unwrap_or(std::time::Duration::MAX);
        if self.quitting {
            Headless::Quit
        } else if !self.options.headless
            && self
                .show_requested
                .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            Headless::Show
        } else {
            Headless::WaitFor(wait)
        }
    }
    fn start_hidden(&mut self) -> bool {
        self.options.headless
    }
    fn shutdown(&mut self) {
        if let Err(error) = self.shutdown_core() {
            eprintln!("shutdown: {error}");
            *self.shutdown_error.lock().unwrap() = Some(error.clone());
            self.error = error;
        }
    }
}
pub fn run() -> eframe::Result {
    let options = crate::launch::options();
    #[cfg(not(target_os = "linux"))]
    if options.headless {
        return Err(application_error(crate::tr(
            "--headless is available on Linux",
        )));
    }
    if options.daemon {
        #[cfg(target_os = "linux")]
        return daemon::launch(options.demo).map_err(application_error);
        #[cfg(not(target_os = "linux"))]
        return Err(application_error(crate::tr(
            "--daemon is available on Linux",
        )));
    }
    #[cfg(target_os = "macos")]
    if let Err(error) = fastframe_dock::set_icon(include_bytes!("../assets/gramwave.icns")) {
        eprintln!("macOS Dock icon: {error}");
    }
    let waker = Waker::default();
    let show = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = show.clone();
    let wake = waker.clone();
    let slot = crate::adapters::control::slot(options.demo);
    let (control_tx, control_rx) = std::sync::mpsc::sync_channel(8);
    let request = if options.headless { "present" } else { "show" };
    let _guard = match slot.claim(request, move |request| {
        if request == "show" {
            if options.headless {
                return Some("headless".into());
            }
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
            wake.wake();
            Some("ok".into())
        } else if request == "present" {
            Some("running".into())
        } else if cfg!(target_os = "linux") {
            crate::adapters::control::bridge(request, &control_tx, || wake.wake())
        } else {
            None
        }
    }) {
        fastframe_instance::Claim::First(g) => g,
        fastframe_instance::Claim::Running(reply) if options.headless || reply == "headless" => {
            println!(
                "{}",
                crate::tr("The player is already running. Quit it before changing launch modes.")
            );
            return Ok(());
        }
        _ => return Ok(()),
    };
    #[cfg(windows)]
    if (!options.demo || options.desktop_integrations)
        && let Err(error) = crate::adapters::windows_shell::register()
    {
        eprintln!("Windows app registration: {error}");
    }
    let mut app = App::new(waker.clone())
        .map_err(|e| eframe::Error::AppCreation(Box::new(std::io::Error::other(e))))?;
    demo::configure(&mut app);
    app.show_requested = show;
    app.control = Some(control_rx);
    if !app.demo && crate::auth::TELEGRAM_CREDENTIALS.is_some() {
        app.connect();
    }
    let shutdown_error = app.shutdown_error.clone();
    #[cfg(target_os = "linux")]
    let app_id = crate::adapters::window_activation::app_id(app.demo);
    fastframe_titlebar::set_enabled(true);
    let shell = Shell::new(app, &waker).start_hidden(options.headless);
    #[cfg(not(target_os = "linux"))]
    let shell = shell.idle(fastframe_tray::idle);
    shell.run(|lease| {
        let viewport = egui::ViewportBuilder::default()
            .with_inner_size(crate::launch::options().window_size())
            .with_decorations(cfg!(target_os = "macos") || !fastframe_titlebar::enabled())
            .with_fullsize_content_view(cfg!(target_os = "macos"))
            .with_titlebar_shown(!cfg!(target_os = "macos"))
            .with_title_shown(!cfg!(target_os = "macos"))
            .with_min_inner_size(if cfg!(target_os = "macos") {
                crate::launch::MACOS_MIN_WINDOW_SIZE
            } else {
                crate::launch::MIN_WINDOW_SIZE
            });
        #[cfg(target_os = "linux")]
        let viewport = viewport.with_app_id(app_id);
        #[cfg(windows)]
        let viewport = viewport.with_icon(egui::IconData {
            rgba: crate::application::controller::tray_icon(64),
            width: 64,
            height: 64,
        });
        #[cfg(any(
            all(target_os = "linux", feature = "vulkan"),
            all(windows, feature = "dx12")
        ))]
        let wgpu_options = {
            use eframe::egui_wgpu;
            let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
            #[cfg(target_os = "linux")]
            {
                setup.instance_descriptor.backends = wgpu::Backends::VULKAN;
            }
            #[cfg(windows)]
            {
                setup.instance_descriptor.backends = wgpu::Backends::DX12;
            }
            let default_descriptor = setup.device_descriptor;
            setup.device_descriptor = std::sync::Arc::new(move |adapter| wgpu::DeviceDescriptor {
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..default_descriptor(adapter)
            });
            egui_wgpu::WgpuConfiguration {
                wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
                ..Default::default()
            }
        };
        eframe::run_native(
            crate::identity::APP_NAME,
            eframe::NativeOptions {
                viewport,
                #[cfg(any(
                    all(target_os = "linux", feature = "vulkan"),
                    all(windows, feature = "dx12")
                ))]
                renderer: eframe::Renderer::Wgpu,
                #[cfg(not(any(
                    all(target_os = "linux", feature = "vulkan"),
                    all(windows, feature = "dx12")
                )))]
                renderer: eframe::Renderer::Glow,
                #[cfg(any(
                    all(target_os = "linux", feature = "vulkan"),
                    all(windows, feature = "dx12")
                ))]
                wgpu_options,
                ..Default::default()
            },
            Box::new(move |cc| {
                if let Some(scale) = crate::launch::options().scale() {
                    cc.egui_ctx.set_zoom_factor(scale);
                }
                cc.egui_ctx
                    .set_fonts(fastframe_fonts::FontSetup::default().definitions());
                egui_extras::install_image_loaders(&cc.egui_ctx);
                crate::emoji::install(&cc.egui_ctx, crate::launch::options().screenshot.is_some());
                crate::design::install(&cc.egui_ctx);
                let app = lease.take(&cc.egui_ctx);
                #[cfg(target_os = "linux")]
                let app = {
                    use crate::adapters::window_activation::WindowActivation;
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    let mut app = app;
                    app.wayland = cc
                        .window_handle()
                        .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
                    let token = app.reopen_token.take();
                    if let Some(tray) = &app.tray {
                        let activation = cc
                            .winit_window()
                            .and_then(|window| WindowActivation::new(window.clone(), app_id));
                        if let (Some(token), Some(activation)) =
                            (token.as_deref(), activation.as_ref())
                        {
                            activation.activate(Some(token));
                        }
                        tray.set_window(activation);
                    }
                    app
                };
                #[cfg(not(target_os = "linux"))]
                let app = {
                    let mut app = app;
                    if let Some(tray) = &mut app.tray {
                        tray.attach();
                    }
                    app
                };
                Ok(Box::new(Window { app }))
            }),
        )
    })?;
    if let Some(error) = shutdown_error.lock().unwrap().take() {
        return Err(application_error(error));
    }
    Ok(())
}

fn application_error(error: String) -> eframe::Error {
    eframe::Error::AppCreation(Box::new(std::io::Error::other(error)))
}
