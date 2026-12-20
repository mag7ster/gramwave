use super::*;

use crate::Track;
use crate::application::ports::{PlaybackEvent, PlayerBackend, PlayerCommand, PlayerSnapshot};
use crate::screens::transport::seek_repaint_interval;
use gramwave_application::AppError;
use std::time::Duration;

struct Clock(PlayerSnapshot);

impl PlayerBackend for Clock {
    fn command(&self, _: PlayerCommand) -> Result<(), AppError> {
        Ok(())
    }

    fn drain(&self) -> Vec<PlaybackEvent> {
        Vec::new()
    }

    fn snapshot(&self) -> PlayerSnapshot {
        self.0
    }
}

#[test]
fn loading_or_buffering_animates_until_play_is_paused_or_resumes() {
    let has_spinner = |frame: &egui::FullOutput, button: egui::Rect| {
        frame.shapes.iter().any(|painted| match &painted.shape {
            egui::Shape::Path(path) => {
                path.points.len() >= 8 && path.points.iter().all(|&point| button.contains(point))
            }
            _ => false,
        })
    };
    for size in [egui::vec2(1240., 800.), egui::vec2(500., 125.)] {
        for scenario in ["loading", "playing"] {
            let mut h = Harness::new();
            h.size = size;
            crate::demo::apply(&mut h.app, scenario);
            if scenario == "playing" {
                h.app.player = Some(Box::new(Clock(PlayerSnapshot {
                    buffering: true,
                    duration: 180.,
                    ..Default::default()
                })));
            }
            h.settle();
            let frame = h.frame(vec![]);
            let button = frame
                .shapes
                .iter()
                .find_map(|painted| match &painted.shape {
                    egui::Shape::Rect(shape)
                        if shape.corner_radius == egui::CornerRadius::same(22)
                            && (shape.rect.width() - 44.).abs() < 1.
                            && shape.rect.center().y > size.y / 2. - 20. =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(has_spinner(&frame, button));
            h.click(button.center());
            assert!(h.app.state.playback().state().paused());
            assert!(!has_spinner(&h.frame(vec![]), button));
            if scenario == "playing" {
                h.click(button.center());
                assert!(has_spinner(&h.frame(vec![]), button));
                h.app.player = Some(Box::new(Clock(PlayerSnapshot::default())));
                assert!(!has_spinner(&h.frame(vec![]), button));
                h.app.player = Some(Box::new(Clock(PlayerSnapshot {
                    buffering: true,
                    duration: 180.,
                    ..Default::default()
                })));
                h.app
                    .core_event(gramwave_application::workflow::AppEvent::Player(
                        PlaybackEvent::Failed {
                            error: AppError::Player("interrupted".into()),
                            checkpoint: None,
                        },
                    ));
                assert!(!has_spinner(&h.frame(vec![]), button));
            }
        }
    }
}

#[test]
fn play_pause_remains_clickable_during_resize() {
    let mut h = queue_harness(3);
    h.size = egui::vec2(850., 149.);
    h.settle();
    let paused = h.app.state.playback().state().paused();
    h.size.y = 151.;
    h.frame(vec![]);
    let moving = play_rect(&h.frame(vec![]));
    h.click(moving.center());
    assert_ne!(h.app.state.playback().state().paused(), paused);
    h.app.shutdown_core().unwrap();
}

fn play_rect(output: &egui::FullOutput) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|painted| match &painted.shape {
            egui::Shape::Rect(shape)
                if shape.corner_radius == egui::CornerRadius::same(22)
                    && (shape.rect.width() - 44.).abs() < 1. =>
            {
                assert!(
                    painted.clip_rect.expand(0.5).contains_rect(shape.rect),
                    "{:?} clipped by {:?}",
                    shape.rect,
                    painted.clip_rect
                );
                Some(shape.rect)
            }
            _ => None,
        })
        .expect("visible playback button")
}

#[test]
fn smallest_player_keeps_basic_playback_controls() {
    let mut h = queue_harness(3);
    h.size = egui::Vec2::from(crate::launch::MIN_WINDOW_SIZE);
    h.frame(vec![]);
    let center = play_rect(&h.frame(vec![])).center();
    let first = h.app.state.view().session.current().unwrap().entry_id;
    let paused = h.app.state.playback().state().paused();
    h.click(center);
    assert_ne!(h.app.state.playback().state().paused(), paused);
    h.click(center + egui::vec2(48., 0.));
    assert_ne!(
        h.app.state.view().session.current().unwrap().entry_id,
        first
    );
    h.click(center - egui::vec2(48., 0.));
    assert_eq!(
        h.app.state.view().session.current().unwrap().entry_id,
        first
    );
    h.settle();
    h.app.test_seek = None;
    assert_eq!(play_rect(&h.frame(vec![])).center(), h.size.to_pos2() / 2.);
    assert!(h.app.test_seek.is_none());
    assert!(h.ctx.read_response(egui::Id::new("track-search")).is_none());
}

#[test]
fn reverse_and_playback_buttons_move_through_resize_transitions() {
    let mut h = queue_harness(5);
    egui_extras::install_image_loaders(&h.ctx);
    h.size = egui::vec2(369., 125.);
    h.settle();
    let frame = h.frame(vec![]);
    let expanded = play_rect(&frame).center().x;
    let full_alpha = transport_icon(&h.ctx, &frame, Icon::Reverse)
        .unwrap()
        .fill
        .a();

    h.size.x = 367.;
    h.frame(vec![]);
    h.frame(vec![]);
    let frame = h.frame(vec![]);
    let shrinking = play_rect(&frame).center().x;
    let fading = transport_icon(&h.ctx, &frame, Icon::Reverse)
        .unwrap()
        .fill
        .a();
    assert!((1..full_alpha).contains(&fading));
    h.settle();
    let frame = h.frame(vec![]);
    let compact = play_rect(&frame).center().x;
    assert!(compact < shrinking && shrinking < expanded);
    assert!(transport_icon(&h.ctx, &frame, Icon::Reverse).is_none());

    h.size.x = 369.;
    h.frame(vec![]);
    h.frame(vec![]);
    let frame = h.frame(vec![]);
    let growing = play_rect(&frame).center().x;
    assert!(compact < growing && growing < expanded);
    let fading = transport_icon(&h.ctx, &frame, Icon::Reverse)
        .unwrap()
        .fill
        .a();
    assert!((1..full_alpha).contains(&fading));
}

fn transport_icon<'a>(
    ctx: &egui::Context,
    frame: &'a egui::FullOutput,
    icon: Icon,
) -> Option<&'a egui::epaint::RectShape> {
    let size = egui::load::SizeHint::Size {
        width: 20,
        height: 20,
        maintain_aspect_ratio: false,
    };
    let texture = ctx
        .try_load_texture(icon.uri(), egui::TextureOptions::LINEAR, size)
        .unwrap()
        .texture_id()
        .unwrap();
    frame
        .shapes
        .iter()
        .find_map(|painted| match &painted.shape {
            egui::Shape::Rect(rect)
                if rect
                    .brush
                    .as_ref()
                    .is_some_and(|brush| brush.fill_texture_id == texture)
                    && painted.clip_rect.contains_rect(rect.rect) =>
            {
                Some(rect)
            }
            _ => None,
        })
}

#[test]
fn transport_controls_fold_away_in_priority_order() {
    let mut h = queue_harness(5);
    egui_extras::install_image_loaders(&h.ctx);
    let icons = [Icon::Volume, Icon::Repeat, Icon::Shuffle, Icon::Reverse];
    let cases = [
        (500., 4),
        (390., 4),
        (350., 3),
        (305., 2),
        (260., 1),
        (220., 0),
    ];
    let volume_id = egui::Id::new("test-volume");
    for (width, count) in cases.into_iter().chain(cases.into_iter().rev()) {
        h.size = egui::vec2(width, 125.);
        h.settle();
        h.ctx
            .data_mut(|data| data.remove::<(egui::Rect, egui::Id)>(volume_id));
        let frame = h.frame(vec![]);
        for (index, icon) in icons.into_iter().enumerate() {
            let visible = transport_icon(&h.ctx, &frame, icon).is_some();
            assert_eq!(visible, index < count, "width {width}, icon {icon:?}");
        }
        let slider = h
            .ctx
            .data(|data| data.get_temp::<(egui::Rect, egui::Id)>(volume_id));
        assert_eq!(slider.is_some(), width == 500., "width {width}");
    }
}

#[test]
fn volume_slider_contracts_before_disappearing() {
    let mut h = Harness::new();
    let volume_id = egui::Id::new("test-volume");
    let slider = |ctx: &egui::Context| {
        ctx.data(|data| data.get_temp::<(egui::Rect, egui::Id)>(volume_id))
            .unwrap()
            .0
    };
    h.size = egui::vec2(449., 125.);
    h.settle();
    let before = slider(&h.ctx);
    h.size.x = 425.;
    h.frame(vec![]);
    h.frame(vec![]);
    let frame = h.frame(vec![]);
    let moving = slider(&h.ctx);
    assert!(moving.width() > 28. && moving.width() < before.width());
    assert!(moving.left() > play_rect(&frame).right() && moving.right() <= h.size.x);
}

#[test]
fn compact_transport_volume_supports_drag_keyboard_and_mute() {
    let volume_id = egui::Id::new("test-volume");
    for (width, height) in [(420., 155.), (760., 190.), (820., 320.), (1200., 190.)] {
        let mut h = Harness::new();
        h.size = egui::vec2(width, height);
        h.settle();
        let Some((slider, id)): Option<(egui::Rect, egui::Id)> =
            h.ctx.data(|data| data.get_temp(volume_id))
        else {
            assert_eq!((width, height), (420., 155.));
            continue;
        };
        assert!(
            slider.right() <= width / 2. + 210.,
            "width {width}, slider {slider:?}"
        );
        assert!(slider.bottom() <= height);
        if (width, height) == (420., 155.) {
            assert!(
                slider.left() >= 0. && slider.right() <= width,
                "slider escaped at 420pt: {slider:?}"
            );
            continue;
        }
        h.pointer(slider.center(), true);
        let lower = slider.center() - egui::vec2(22., 0.);
        h.frame(vec![egui::Event::PointerMoved(lower)]);
        h.pointer(lower, false);
        let volume = h.app.state.view().volume;
        assert!((25. ..30.).contains(&volume));
        assert!(h.ctx.memory(|memory| memory.has_focus(id)));
        h.key(egui::Key::ArrowRight);
        assert_eq!(h.app.state.view().volume, volume + 1.);
        let mute = egui::pos2(slider.left() - 26., slider.center().y);
        h.click(mute);
        assert_eq!(h.app.state.view().volume, 0.);
        h.click(mute);
        assert_eq!(h.app.state.view().volume, volume + 1.);
    }

    let mut h = Harness::new();
    for size in [
        egui::vec2(420., 155.),
        egui::vec2(320., 190.),
        crate::launch::MIN_WINDOW_SIZE.into(),
    ] {
        h.size = size;
        h.settle();
        h.ctx
            .data_mut(|data| data.remove::<(egui::Rect, egui::Id)>(volume_id));
        h.frame(vec![]);
        assert!(
            h.ctx
                .data(|data| data.get_temp::<(egui::Rect, egui::Id)>(volume_id))
                .is_none()
        );
    }
}

#[test]
fn focused_volume_slider_remains_keyboard_operable_after_resize() {
    let mut h = Harness::new();
    h.size.x = 815.;
    h.settle();
    let (slider, id): (egui::Rect, egui::Id) = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-volume")))
        .unwrap();
    h.click(slider.center());
    assert!(h.ctx.memory(|memory| memory.has_focus(id)));

    h.size.x = 813.;
    h.settle();
    let before = h.app.state.view().volume;
    h.key(egui::Key::ArrowRight);
    assert_eq!(h.app.state.view().volume, before + 1.);
    h.app.shutdown_core().unwrap();
}

#[test]
fn speed_button_toggles_last_rate_and_presets_select_immediately() {
    let mut h = Harness::new();
    h.size = egui::vec2(1000., 500.);
    h.settle();
    let speed_id = egui::Id::new("test-speed");
    let button = |h: &Harness| {
        h.ctx
            .data(|data| data.get_temp::<egui::Rect>(speed_id))
            .unwrap()
    };
    assert_eq!(h.app.state.playback().speed(), 1.0);
    h.frame(vec![egui::Event::PointerMoved(button(&h).center())]);
    h.time += 1.;
    h.frame(vec![]);
    assert_eq!(menu_text(&mut h, "Right-click to choose").len(), 1);
    assert!(menu_text(&mut h, "Playback speed · right-click to choose").is_empty());
    h.click(button(&h).center());
    assert_eq!(h.app.state.playback().speed(), 1.5);
    assert!(h.app.state.playback().speed_enabled());
    h.click(button(&h).center());
    assert_eq!(h.app.state.playback().speed(), 1.0);
    h.click(button(&h).center());
    assert_eq!(h.app.state.playback().speed(), 1.5);

    let rect = button(&h);
    h.click_with(
        rect.center(),
        egui::PointerButton::Secondary,
        egui::Modifiers::NONE,
    );
    h.settle();
    let preset = menu_text(&mut h, "2x")[0];
    let (popup_slider, _): (egui::Rect, egui::Id) = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-speed-slider")))
        .unwrap();
    let menu: egui::Rect = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-speed-menu")))
        .unwrap();
    assert!(menu.width() < 300., "menu {menu:?}");
    assert!((menu.center().x - rect.center().x).abs() < 1.);
    assert!(popup_slider.width() > 120. && popup_slider.width() < 220.);
    let presets: Vec<egui::Rect> = (0..5_usize)
        .map(|index| {
            h.ctx
                .data(|data| data.get_temp(egui::Id::new(("test-speed-preset", index))))
                .unwrap()
        })
        .collect();
    for (index, rect) in presets.iter().enumerate() {
        assert_eq!(rect.size(), egui::Vec2::splat(42.));
        if let Some(previous) = index.checked_sub(1).map(|i| presets[i]) {
            assert!((rect.left() - previous.right() - 8.).abs() < 0.1);
            assert!((rect.center().y - previous.center().y).abs() < 0.1);
        }
    }
    assert!((14. ..=20.).contains(&(rect.top() - popup_slider.bottom())));
    h.click(preset);
    assert_eq!(h.app.state.playback().speed(), 2.0);
    assert!(h.app.state.playback().speed_enabled());

    let one_x = menu_text(&mut h, "1x")[0];
    h.click_with(one_x, egui::PointerButton::Primary, egui::Modifiers::NONE);
    assert_eq!(h.app.state.playback().speed(), 1.0);
    assert!(!h.app.state.playback().speed_enabled());
    assert!(egui::Popup::is_any_open(&h.ctx));
    let (slider, _): (egui::Rect, egui::Id) = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-speed-slider")))
        .unwrap();
    let start = egui::pos2(slider.left() + 6., slider.center().y);
    h.click(start);
    assert!((0.5..=0.6).contains(&h.app.state.playback().speed()));
    assert!(h.app.state.playback().speed_enabled());
    let drag_start = slider.center();
    h.pointer(drag_start, true);
    let minimum = egui::pos2(slider.left() + 0.1, slider.center().y);
    h.frame(vec![egui::Event::PointerMoved(minimum)]);
    assert_eq!(h.app.state.playback().speed(), 0.5);
    let mid = egui::pos2(slider.left() + slider.width() * 0.55, slider.center().y);
    h.frame(vec![egui::Event::PointerMoved(mid)]);
    assert_eq!(h.app.state.playback().speed(), 1.6);
    assert!(egui::Popup::is_any_open(&h.ctx));
    let one_x = egui::pos2(slider.left() + slider.width() * 0.25, slider.center().y);
    h.frame(vec![egui::Event::PointerMoved(one_x)]);
    assert_eq!(h.app.state.playback().speed(), 1.0);
    assert!(!h.app.state.playback().speed_enabled());
    assert!(egui::Popup::is_any_open(&h.ctx));
    let right = egui::pos2(slider.right() - 2., slider.center().y);
    h.frame(vec![egui::Event::PointerMoved(right)]);
    assert_eq!(h.app.state.playback().speed(), 2.5);
    h.pointer(right, false);
    let before = button(&h);
    h.app.execute(AppCommand::SetPlaybackSpeed(2.5));
    h.settle();
    let after = button(&h);
    assert_eq!(
        before, after,
        "speed label should not move or resize its slot"
    );
    let frame = h.frame(vec![]);
    let speed_label = frame
        .shapes
        .iter()
        .find_map(|painted| match &painted.shape {
            egui::Shape::Text(text) if text.galley.text() == "2.5x" => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .unwrap();
    assert!(after.contains_rect(speed_label));
    h.size.x = crate::launch::MIN_WINDOW_SIZE[0];
    h.ctx.data_mut(|data| data.remove::<egui::Rect>(speed_id));
    h.settle();
    assert!(
        h.ctx
            .data(|data| data.get_temp::<egui::Rect>(speed_id))
            .is_none()
    );
}

#[test]
fn speed_button_sits_after_repeat_inside_transport_at_wide_and_narrow_widths() {
    let mut slot_gap = None;
    for (width, height) in [(1717., 500.), (820., 500.), (820., 190.), (760., 190.)] {
        let mut h = Harness::new();
        h.size = egui::vec2(width, height);
        h.settle();
        let speed = h
            .ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-speed")))
            .unwrap();
        let repeat = h
            .ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-repeat")))
            .unwrap();
        let gap = speed.left() - repeat.right();
        assert!(gap > 0. && gap < 16., "width {width}: {repeat:?} {speed:?}");
        assert!(slot_gap.is_none_or(|previous: f32| (previous - gap).abs() < 0.1));
        slot_gap = Some(gap);
        assert!((speed.center().y - repeat.center().y).abs() < 0.1);
        assert!(
            speed.left() < width && speed.right() <= width,
            "width {width}: {speed:?}"
        );
        if width == 760. {
            h.app.execute(AppCommand::SetPlaybackSpeed(2.5));
            h.settle();
            let active = h
                .ctx
                .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-speed")))
                .unwrap();
            assert_eq!(speed, active);
            let frame = h.frame(vec![]);
            let label = frame
                .shapes
                .iter()
                .find_map(|painted| match &painted.shape {
                    egui::Shape::Text(text) if text.galley.text() == "2.5x" => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap();
            assert!(
                active.contains_rect(label),
                "label {label:?}, button {active:?}"
            );
        }
    }

    let mut h = Harness::new();
    h.size = egui::vec2(1717., 500.);
    h.settle();
    let speed = h
        .ctx
        .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-speed")))
        .unwrap();
    h.click_with(
        speed.center(),
        egui::PointerButton::Secondary,
        egui::Modifiers::NONE,
    );
    h.settle();
    let (slider, _): (egui::Rect, egui::Id) = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-speed-slider")))
        .unwrap();
    assert!(
        slider.bottom() <= speed.top(),
        "popup {slider:?}, button {speed:?}"
    );

    let mut h = Harness::new();
    h.size = crate::launch::MIN_WINDOW_SIZE.into();
    h.ctx
        .data_mut(|data| data.remove::<egui::Rect>(egui::Id::new("test-speed")));
    h.settle();
    let speed = h
        .ctx
        .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-speed")));
    assert!(speed.is_none());
}

#[test]
fn restored_track_fetches_artwork_without_starting_playback() {
    use crate::adapters::telegram::Telegram;
    use gramwave_application::{
        library::LibraryCommand,
        model::{Playlist, State},
    };
    use serde_json::json;

    let mut h = Harness::new();
    let track = Track {
        chat: 42,
        message: 100,
        duration: 180,
        ..Default::default()
    };
    let id = track.id();
    let mut state = State {
        playlists: vec![Playlist {
            id: 0,
            done: [true; 3],
            ..Default::default()
        }],
        ..Default::default()
    };
    state.session.start(&[track.metadata()], 0, false);
    state.session.set_position_ms(37_000);
    h.app.state = gramwave_application::AppCore::new(state);

    let cover = tempfile::NamedTempFile::new().unwrap();
    let path = cover.path().to_string_lossy().into_owned();
    let downloaded = path.clone();
    let tg = Telegram::mock_rpc(move |request| match request["@type"].as_str() {
        Some("getMessage") => {
            assert_eq!(request["chat_id"], 42);
            assert_eq!(request["message_id"], 100);
            json!({"id":100,"content":{"@type":"messageAudio","audio":{
                "title":"Restored", "duration":180, "audio":{"id":90},
                "album_cover_thumbnail":{"file":{"id":7}}
            }}})
        }
        Some("downloadFile") => {
            assert_eq!(request["file_id"], 7);
            json!({"@type":"file","id":7,"local":{"path":downloaded,"is_downloading_completed":true}})
        }
        _ => panic!("unexpected request {request}"),
    });
    h.app
        .library_command(LibraryCommand::Connected(tg.connection));
    h.app.tg = Some(tg);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while h.app.artwork_path(7).is_none() {
        h.frame(vec![]);
        h.app.process(&h.ctx);
        assert!(std::time::Instant::now() < deadline, "cover did not load");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(h.app.artwork_path(7), Some(path.as_str()));
    assert_eq!(h.app.state.view().session.current().unwrap().id(), id);
    assert!(h.app.state.playback().state().paused());
    assert_eq!(h.app.state.view().session.position_ms(), 37_000);
    h.app.shutdown_core().unwrap();
}

#[test]
fn restored_track_displays_elapsed_time_before_play() {
    let mut h = Harness::new();
    crate::demo::apply(&mut h.app, "resumed");
    let mut output = h.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
            ..Default::default()
        },
        |ui| h.app.render(ui),
    );
    output.textures_delta.clear();
    assert!(h.app.state.playback().state().paused());
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "0:37")
    }));
    h.click(h.app.test_seek.unwrap().0.center());
    assert!(h.app.test_seeks.is_empty());
}

#[test]
fn timeline_repaint_interval_accounts_for_track_duration_and_pixel_density() {
    assert_eq!(seek_repaint_interval(180., 600.), Duration::from_millis(75));
    assert_eq!(
        seek_repaint_interval(180., 1200.),
        Duration::from_micros(37_500)
    );
    assert_eq!(
        seek_repaint_interval(5., 600.),
        Duration::from_secs_f64(1. / 60.)
    );
    assert_eq!(
        seek_repaint_interval(3600., 600.),
        Duration::from_millis(200)
    );
}

#[test]
fn timeline_only_requests_frames_while_visible_and_playing() {
    let mut h = Harness::new();
    crate::demo::apply(&mut h.app, "playing");
    h.app.player = Some(Box::new(Clock(PlayerSnapshot {
        duration: 180.,
        ..Default::default()
    })));
    h.settle();
    let delay = h.frame(vec![]).viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    let rect = h.app.test_seek.unwrap().0;
    assert_eq!(
        delay,
        seek_repaint_interval(180., design::slider_rail(rect).width())
    );

    h.app.execute(AppCommand::Pause(true));
    h.settle();
    assert_eq!(
        h.frame(vec![]).viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );

    h.app.execute(AppCommand::Pause(false));
    h.size.y = 140.;
    h.settle();
    assert_eq!(
        h.frame(vec![]).viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );
}

#[test]
fn timeline_uses_audio_clock_until_seek_preview_or_backend_seek() {
    let mut h = Harness::new();
    h.click(h.app.test_rows[&0].0.center());
    assert!(!h.app.state.playback().state().paused());
    h.frame(vec![]);
    let (_, seek_id) = h.app.test_seek.unwrap();

    for (audio_position, seeking, preview, expected) in [
        (Some(30.), false, None, 35.),
        (Some(30.), true, None, 17.),
        (None, false, None, 17.),
        (Some(30.), false, Some(50.), 55.),
        (Some(-1.), false, None, 5.),
    ] {
        h.app.player = Some(Box::new(Clock(PlayerSnapshot {
            position: 12.,
            audio_position,
            duration: 180.,
            seeking,
            ..Default::default()
        })));
        h.app.seek_preview = preview;
        h.ctx.memory_mut(|m| m.request_focus(seek_id));
        let prior_seeks = h.app.test_seeks.len();
        h.key(egui::Key::ArrowRight);
        assert_eq!(h.app.test_seeks.len(), prior_seeks + 1);
        assert_eq!(*h.app.test_seeks.last().unwrap(), expected);
    }
}

#[test]
fn seek_supports_click_drag_and_keyboard() {
    let mut h = Harness::new();
    h.click(h.app.test_rows[&0].0.center());
    h.app.execute(AppCommand::Pause(true));
    h.settle();

    // Click seeks once; a drag previews until release, independent of mpv position.
    let (rect, id) = h.app.test_seek.unwrap();
    h.time += 1.;
    h.click(rect.center());
    assert_eq!(h.app.test_seeks.len(), 1);
    assert!((h.app.test_seeks[0] - 90.).abs() < 1.);
    h.time += 1.;
    h.pointer(rect.center(), true);
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(
        rect.right() - 8.,
        rect.center().y,
    ))]);
    assert_eq!(h.app.test_seeks.len(), 1);
    assert!(h.app.seek_preview.unwrap() > 170.);
    h.frame(vec![]);
    assert!(h.app.seek_preview.unwrap() > 170.);
    h.pointer(egui::pos2(rect.right() - 8., rect.center().y), false);
    assert_eq!(h.app.test_seeks.len(), 2);
    assert!(h.app.seek_preview.is_none());
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.app.seek_preview = Some(90.);
    h.key(egui::Key::Home);
    assert_eq!(*h.app.test_seeks.last().unwrap(), 0.);
    h.key(egui::Key::End);
    assert_eq!(*h.app.test_seeks.last().unwrap(), 180.);
    h.key(egui::Key::ArrowRight);
    assert_eq!(*h.app.test_seeks.last().unwrap(), 5.); // backend position remains zero in demo
    h.time += 1.;
    h.pointer(rect.center(), true);
    h.app.execute(AppCommand::Next);
    assert!(h.app.seek_preview.is_none());
    let before = h.app.test_seeks.len();
    h.pointer(rect.center(), false);
    assert_eq!(
        h.app.test_seeks.len(),
        before,
        "releasing an old drag must not seek the next track"
    );
    // Unknown duration disables seeking, even while holding an old slider.
    h.app.start_session(&[Track::default()], 0);
    let before = h.app.test_seeks.len();
    h.time += 1.;
    h.click(rect.center());
    assert_eq!(h.app.test_seeks.len(), before);
}

#[test]
fn clicking_time_toggles_remaining_hours_without_seeking_or_moving_the_rail() {
    let mut h = queue_harness(1);
    h.app.start_session(
        &[Track {
            duration: 4080,
            ..Default::default()
        }],
        0,
    );
    h.app.player = Some(Box::new(Clock(PlayerSnapshot {
        duration: 4080.,
        position: 312.,
        ..Default::default()
    })));
    h.settle();
    let (rail, _) = h.app.test_seek.unwrap();
    let elapsed = menu_text(&mut h, "0:05:12")[0];
    h.frame(vec![egui::Event::PointerMoved(elapsed)]);
    h.time += 1.;
    h.frame(vec![]);
    assert!(menu_text(&mut h, "Show remaining time").is_empty());
    assert!(menu_text(&mut h, "Show elapsed time").is_empty());
    h.click(elapsed);
    let remaining = menu_text(&mut h, "−1:02:48")[0];
    assert_eq!(menu_text(&mut h, "1:08:00").len(), 1);
    assert_eq!(h.app.test_seek.unwrap().0, rail);
    assert!(h.app.test_seeks.is_empty());
    h.click(remaining);
    assert_eq!(menu_text(&mut h, "0:05:12"), [elapsed]);
    assert_eq!(clock(3599., false), "59:59");
    assert_eq!(clock(3600., false), "1:00:00");
}

#[test]
fn reverse_button_turns_the_queue_around_the_playing_track() {
    for size in [egui::vec2(1240., 800.), egui::vec2(390., 125.)] {
        let mut h = queue_harness(5);
        h.app
            .execute(crate::application::commands::AppCommand::Next);
        h.size = size;
        h.settle();
        let before = &h.app.state.view().session;
        let timeline = before.timeline();
        let expected: Vec<_> = (0..timeline.len())
            .rev()
            .map(|i| timeline.get(i).unwrap().entry_id)
            .collect();
        let current = before.current().unwrap().entry_id;
        let button = h
            .ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("test-reverse-queue")))
            .unwrap();
        h.click(button.center());
        let session = &h.app.state.view().session;
        assert_eq!(session.current().unwrap().entry_id, current);
        let timeline = session.timeline();
        assert_eq!(
            (0..timeline.len())
                .map(|i| timeline.get(i).unwrap().entry_id)
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn reverse_queue_tooltip_shows_for_enabled_and_disabled_control() {
    for count in [1, 2] {
        let mut h = queue_harness(count);
        h.size = egui::vec2(1240., 800.);
        h.settle();
        let rect = h
            .ctx
            .data(|d| d.get_temp::<egui::Rect>(egui::Id::new("test-reverse-queue")))
            .unwrap();
        h.frame(vec![egui::Event::PointerMoved(rect.center())]);
        h.time += 1.;
        let output = (0..5).map(|_| h.frame(vec![])).collect::<Vec<_>>();
        assert!(output.iter().flat_map(|frame| &frame.shapes).any(|painted| matches!(&painted.shape, egui::Shape::Text(text) if text.galley.text() == "Reverse queue order")));
    }
}
