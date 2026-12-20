use super::*;
use crate::screens::playlist::track_labels;

#[test]
fn playlist_filter_buttons_match_across_layouts() {
    let labels = ["Music", "Audio files", "Voice messages"];
    for size in [egui::vec2(850., 550.), egui::vec2(600., 700.)] {
        let mut h = Harness::new();
        h.size = size;
        h.settle();
        let search: egui::Rect = h
            .ctx
            .data(|data| data.get_temp(egui::Id::new(("test-search-rect", "track-search"))))
            .unwrap();
        let trigger = search.right_center() + egui::vec2(28., 0.);
        h.click(trigger);
        h.settle();
        let positions = labels.map(|label| menu_text(&mut h, label)[0]);
        let palette = design::palette(h.app.state.view().light);
        let layer = h.ctx.layer_id_at(positions[0]).unwrap();
        assert_eq!(layer.order, egui::Order::Foreground);
        let popup = h.ctx.memory(|memory| memory.area_rect(layer.id)).unwrap();
        let margin = h.ctx.global_style().spacing.menu_margin;
        let left = popup.left() + f32::from(margin.left);
        let right = popup.right() - f32::from(margin.right);
        let frame = h.frame(vec![]);
        let rows = positions.map(|pos| {
            filter_fill(
                &frame,
                pos,
                33.,
                if pos == positions[2] {
                    palette.panel
                } else {
                    palette.selected
                },
            )
        });
        for row in rows {
            assert!((row.left() - left).abs() < 2. && (row.right() - right).abs() < 2.);
        }
        assert!(
            rows.windows(2)
                .all(|rows| (rows[0].bottom() - rows[1].top()).abs() < 1.)
        );

        let voice = egui::pos2(right - 2., positions[2].y);
        h.frame(vec![egui::Event::PointerMoved(voice)]);
        filter_fill(&h.frame(vec![]), voice, 33., palette.selected);
        h.pointer(voice, true);
        filter_fill(&h.frame(vec![]), voice, 33., palette.selected);
        h.pointer(voice, false);
        assert_eq!(h.app.state.view().playlists[0].filters, [true; 3]);
        assert!(egui::Popup::is_any_open(&h.ctx));

        h.frame(vec![egui::Event::PointerMoved(positions[0])]);
        filter_fill(&h.frame(vec![]), positions[0], 33., palette.raised);
        h.pointer(positions[0], true);
        filter_fill(&h.frame(vec![]), positions[0], 33., palette.raised);
        h.pointer(positions[0], false);
        assert_eq!(h.app.state.view().playlists[0].filters, [false, true, true]);
        assert!(egui::Popup::is_any_open(&h.ctx));

        // A focused filter owns Space instead of the global transport shortcut.
        let music_focused = |h: &Harness| {
            h.ctx
                .memory(|memory| memory.focused())
                .and_then(|id| h.ctx.read_response(id))
                .is_some_and(|response| {
                    response.layer_id == layer
                        && response.sense.senses_click()
                        && response.rect.contains(positions[0])
                        && (response.rect.height() - rows[0].height()).abs() < 1.
                })
        };
        for _ in 0..20 {
            if music_focused(&h) {
                break;
            }
            h.key(egui::Key::Tab);
        }
        assert!(music_focused(&h));
        h.key(egui::Key::Space);
        assert_eq!(h.app.state.view().playlists[0].filters, [true; 3]);
        h.key(egui::Key::Enter);
        assert_eq!(h.app.state.view().playlists[0].filters, [false, true, true]);
        assert!(egui::Popup::is_any_open(&h.ctx));

        if size.y < 600. {
            h.click(trigger);
        } else {
            h.key(egui::Key::Escape);
        }
        assert!(!egui::Popup::is_any_open(&h.ctx));
        h.click(trigger);
        h.settle();
        h.click(egui::pos2(5., size.y - 5.));
        assert!(!egui::Popup::is_any_open(&h.ctx));

        if size.y < 600. {
            h.click(trigger);
            h.settle();
            let refresh = menu_text(&mut h, "Refresh library")[0];
            h.click(refresh);
            assert!(!egui::Popup::is_any_open(&h.ctx));
        }

        h.size = egui::vec2(850., 700.);
        h.settle();
        let positions = labels.map(|label| menu_text(&mut h, label)[0]);
        assert!(positions.windows(2).all(|pair| pair[0].x < pair[1].x));
        let frame = h.frame(vec![]);
        filter_fill(&frame, positions[0], 36., palette.panel);
        filter_fill(&frame, positions[2], 36., palette.selected);
        h.frame(vec![egui::Event::PointerMoved(positions[2])]);
        filter_fill(&h.frame(vec![]), positions[2], 36., palette.raised);
        h.click(positions[2]);
        assert_eq!(
            h.app.state.view().playlists[0].filters,
            [false, true, false]
        );
    }
}

fn filter_fill(
    frame: &egui::FullOutput,
    position: egui::Pos2,
    height: f32,
    color: egui::Color32,
) -> egui::Rect {
    frame
        .shapes
        .iter()
        .find_map(|painted| match &painted.shape {
            egui::Shape::Rect(rect)
                if rect.fill == color
                    && rect.rect.contains(position)
                    && (rect.rect.height() - height).abs() < 1. =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected a filter fill of {color:?} at {position:?}"))
}

#[test]
fn loading_notice_waits_for_an_empty_open_playlist() {
    use gramwave_application::library::LibraryCommand;

    let mut h = Harness::new();
    let mut state = h.app.state.view().clone();
    state.playlists[0].done = [false; 3];
    h.app.state = gramwave_application::AppCore::new(state);
    let start_indexing = |h: &mut Harness| {
        h.app.state.library_command(LibraryCommand::Connected(1));
        h.app.state.library_command(LibraryCommand::Open {
            chat: 0,
            refresh: true,
        });
    };
    start_indexing(&mut h);
    h.settle();
    assert!(menu_text(&mut h, "Loading music from this chat…").is_empty());
    assert!(menu_text(&mut h, "Loading music…").is_empty());

    let messages = h.app.state.view().playlists[0]
        .tracks
        .iter()
        .map(|track| track.message)
        .collect();
    h.app.state.library_command(LibraryCommand::Source(
        gramwave_application::telegram::TelegramUpdate::Deleted {
            chat: 0,
            messages,
            from_cache: false,
        },
    ));
    start_indexing(&mut h);
    assert!(menu_text(&mut h, "Loading music…").is_empty());
    h.settle();
    assert!(!menu_text(&mut h, "Loading music…").is_empty());
}

#[test]
fn long_metadata_fits_virtual_list_row_height() {
    let ctx = egui::Context::default();
    design::style(&ctx, false);
    let long = "A very long title or artist name ".repeat(40);
    let mut height = 0.;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(600.);
        let row = egui::Frame::new().inner_margin(6.).show(ui, |ui| {
            ui.set_min_height(48.);
            ui.horizontal(|ui| {
                track_labels(ui, &long, &long, false, 44.);
            });
        });
        height = row.response.rect.height();
    });
    output.textures_delta.clear();
    assert!(
        (height - design::ROW_HEIGHT).abs() < 0.1,
        "Rendered row {height} differs from virtual row height 60"
    );
}

#[test]
fn playlist_heading_wraps_at_word_boundaries() {
    let mut h = Harness::new();
    h.size = egui::vec2(720., 620.);
    h.settle();
    let title = "Evening piano improvisations from the mountain studio";
    let mut state = h.app.state.view().clone();
    state.playlists[0].title = title.into();
    h.app.state = gramwave_application::AppCore::new(state);
    let mut output = h.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
            time: Some(h.time + 0.02),
            ..Default::default()
        },
        |ui| h.app.render(ui),
    );
    output.textures_delta.clear();
    let heading = output
        .shapes
        .into_iter()
        .find_map(|shape| match shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == title && text.galley.rows.len() == 2 =>
            {
                Some(text.galley)
            }
            _ => None,
        })
        .expect("the playlist heading wraps to two lines");
    let lines: Vec<_> = heading
        .rows
        .iter()
        .map(|row| row.glyphs.iter().map(|glyph| glyph.chr).collect::<String>())
        .collect();
    assert_eq!(
        format!("{} {}", lines[0].trim_end(), lines[1].trim_start()),
        title
    );
}

#[test]
fn playlist_status_follows_the_last_visible_title_row() {
    let mut h = Harness::new();
    h.size = egui::vec2(720., 620.);
    h.settle();
    h.app.custom_emoji.set_demo();
    let wrapped = "Evening piano improvisations from the mountain studio";
    for (title, rows, elided) in [
        ("Quiet evening".into(), 1, false),
        (wrapped.into(), 2, false),
        (wrapped.repeat(4), 2, true),
    ] {
        let mut state = h.app.state.view().clone();
        state.playlists[0].title = title.clone();
        state.playlists[0].emoji_status = Some(gramwave_application::model::EmojiStatus {
            id: crate::adapters::emoji::DEMO_ID,
            expires_at: 0,
        });
        h.app.state = gramwave_application::AppCore::new(state);
        h.time += 0.1;
        let mut output = h.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
                time: Some(h.time),
                ..Default::default()
            },
            |ui| h.app.render(ui),
        );
        output.textures_delta.clear();
        let heading = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == title => Some(text),
                _ => None,
            })
            .unwrap();
        assert_eq!(heading.galley.rows.len(), rows);
        assert_eq!(heading.galley.elided, elided);
        let line = heading
            .galley
            .rows
            .last()
            .unwrap()
            .rect()
            .translate(heading.pos.to_vec2());
        let badge = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) => {
                    let bounds = mesh.calc_bounds();
                    (bounds.size() == egui::Vec2::splat(24.)).then_some(bounds)
                }
                _ => None,
            })
            .expect("animated status texture");
        assert!((badge.left() - line.right() - 8.).abs() < 1.);
        assert!((badge.center().y - line.center().y).abs() < 1.);
        assert!(badge.right() <= h.size.x - 24.);
    }
}

#[test]
fn playlist_feedback_is_inline_and_elided_titles_have_no_tooltip() {
    let mut h = Harness::new();
    h.app.set_inline_notice("Link copied".into(), false);
    h.frame(vec![]);
    let row = h.app.test_rows[&0].0;
    let title = h.app.playlist_tracks(0)[0].title.clone();
    let pointer = egui::pos2(row.left() + 110., row.top() + 18.);
    h.frame(vec![egui::Event::PointerMoved(pointer)]);
    let mut output = h.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
            time: Some(h.time + 1.),
            ..Default::default()
        },
        |ui| h.app.render(ui),
    );
    output.textures_delta.clear();
    let mut titles = 0;
    let mut feedback = None;
    for shape in output.shapes {
        if let egui::Shape::Text(text) = shape.shape {
            if text.galley.text() == title {
                titles += 1;
            } else if text.galley.text() == "Link copied" {
                feedback = Some(text.pos);
            }
        }
    }
    assert_eq!(titles, 1, "the title should only be drawn in its row");
    let feedback = feedback.expect("copy confirmation should remain visible");
    assert!(feedback.y < row.top() && feedback.x >= row.left());
}

#[test]
fn escape_clears_track_search() {
    let mut h = Harness::new();
    let id = egui::Id::new("track-search");
    let field = h.ctx.read_response(id).unwrap().rect;
    h.click(field.center());
    h.frame(vec![egui::Event::Text("Afterglow".into())]);
    assert_eq!(h.app.search, "Afterglow");
    h.key(egui::Key::Escape);
    assert!(h.app.search.is_empty());
}

#[test]
fn play_all_starts_the_playlist_when_the_search_has_no_results() {
    let mut h = Harness::new();
    h.size.y = 620.;
    h.settle();
    let count = h.app.playlist_tracks(0).len();
    h.app.search = "nothing matches this".into();
    h.frame(vec![]);
    assert!(h.app.playlist_tracks(0).is_empty());
    let play: egui::Rect = h
        .ctx
        .data(|d| d.get_temp(egui::Id::new("test-play-all")))
        .unwrap();
    h.click(play.center());
    let session = &h.app.state.view().session;
    assert_eq!(session.current().unwrap().message, 0);
    assert_eq!(session.snapshot().len(), count);
}

#[test]
fn playlist_pin_remains_in_the_playlist_menu() {
    let mut h = Harness::new();
    h.size.y = 620.;
    h.settle();
    let render = |h: &mut Harness| {
        h.time += 0.02;
        let mut output = h.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size)),
                time: Some(h.time),
                ..Default::default()
            },
            |ui| h.app.render(ui),
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .fold(
                std::collections::HashMap::new(),
                |mut positions, (label, center)| {
                    positions.entry(label).or_insert(center);
                    positions
                },
            )
    };
    let toolbar = render(&mut h);
    assert!(!toolbar.contains_key("Unpin chat"));
    let menu = toolbar["…"];
    assert!(toolbar.contains_key("Newest first"));
    h.click(menu);
    let actions = render(&mut h);
    let unpin = actions["Unpin chat"];
    assert!(unpin.y > actions["Refresh library"].y);
    h.click(unpin);
    assert!(!h.app.state.view().chat_pins.contains(&0));
    h.click(menu);
    assert!(render(&mut h).contains_key("Pin chat"));
}

#[test]
fn playlist_menu_offers_history_search_separately_from_refresh() {
    use gramwave_application::library::LibraryCommand;
    use serde_json::json;
    use std::{sync::mpsc, time::Duration};

    for compact in [false, true] {
        let mut h = Harness::new();
        h.size.y = if compact { 550. } else { 620. };
        let (send, requests) = mpsc::channel();
        let tg =
            crate::telegram::Telegram::mock_rpc(move |request| match request["@type"].as_str() {
                Some("searchChatMessages") => {
                    let _ = send.send("searchChatMessages");
                    json!({"messages": [], "next_from_message_id": 0})
                }
                Some("getChatHistory") => {
                    let _ = send.send("getChatHistory");
                    json!({"messages": []})
                }
                _ => json!({}),
            });
        h.app
            .library_command(LibraryCommand::Connected(tg.connection));
        h.app.tg = Some(tg);
        h.settle();
        let menu = if compact {
            let search: egui::Rect = h
                .ctx
                .data(|data| data.get_temp(egui::Id::new(("test-search-rect", "track-search"))))
                .unwrap();
            search.right_center() + egui::vec2(28., 0.)
        } else {
            menu_text(&mut h, "…")[0]
        };
        h.click(menu);
        h.settle();
        let menu_bounds: egui::Rect = h
            .ctx
            .data(|data| data.get_temp(egui::Id::new("test-playlist-menu-bounds")))
            .unwrap();
        assert!(
            menu_bounds.width() <= 280.,
            "playlist menu width: {}",
            menu_bounds.width()
        );
        let refresh = menu_text(&mut h, "Refresh library")[0];
        let search = menu_text(&mut h, "Find old tracks")[0];
        let (search_id, info): (egui::Id, egui::Rect) = h
            .ctx
            .data(|data| data.get_temp(egui::Id::new("test-find-old-tracks")))
            .unwrap();
        assert!(refresh.y < search.y);
        assert!(info.left() > search.x && info.y_range().contains(search.y));
        assert_eq!(info.size(), egui::Vec2::splat(24.));
        let palette = design::palette(h.app.state.view().light);
        let frame = h.frame(vec![egui::Event::PointerMoved(search)]);
        assert!(frame.shapes.iter().any(|painted| {
            matches!(&painted.shape, egui::Shape::Rect(rect)
                if rect.fill == palette.selected && rect.rect.contains(search)
                    && rect.rect.contains_rect(info))
        }));
        let frame = h.frame(vec![egui::Event::PointerMoved(info.center())]);
        assert!(frame.shapes.iter().any(|painted| {
            matches!(&painted.shape, egui::Shape::Circle(circle)
                if circle.center == info.center() && circle.radius == 12.)
        }));
        assert!(!menu_text(&mut h, "Scans the chat history for tracks missing from Telegram search. This may take a long time.").is_empty());
        h.click(info.center());
        assert!(h.app.state.library().indexing_chat().is_none());
        assert!(!menu_text(&mut h, "Find old tracks").is_empty());

        let refresh = menu_text(&mut h, "Refresh library")[0];
        h.click(refresh);
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(2)).unwrap(),
            "searchChatMessages"
        );
        assert_eq!(h.app.state.library().reindexing_chat(), None);

        h.click(menu);
        h.settle();
        let search = menu_text(&mut h, "Find old tracks")[0];
        if compact {
            h.click(search);
        } else {
            h.ctx.memory_mut(|m| m.request_focus(search_id));
            h.key(egui::Key::Enter);
        }
        assert_eq!(h.app.state.library().reindexing_chat(), Some(0));
        assert!(
            (0..3).any(|_| requests.recv_timeout(Duration::from_secs(2)) == Ok("getChatHistory"))
        );

        if compact {
            h.size.x = 450.;
            h.settle();
        }
        let status = "Searching chat history…";
        let label = menu_text(&mut h, status)[0];
        let cancel = menu_text(&mut h, "Cancel")[0];
        assert!((cancel.y - label.y).abs() < 3.);
        assert!(cancel.x > label.x && cancel.x < h.size.x);
        if compact {
            h.click(cancel);
        } else {
            let cancel_id = h.ctx.data(|data| {
                data.get_temp(egui::Id::new("test-cancel-history-search"))
                    .unwrap()
            });
            h.ctx.memory_mut(|m| m.request_focus(cancel_id));
            h.key(egui::Key::Enter);
        }
        assert_eq!(h.app.state.library().reindexing_chat(), None);
        assert!(menu_text(&mut h, status).is_empty());
        assert!(menu_text(&mut h, "Cancel").is_empty());
    }
}

#[test]
fn choosing_a_search_result_rebuilds_queue_for_mouse_keyboard_and_menu() {
    for activation in ["mouse", "keyboard", "menu"] {
        let mut h = Harness::new();
        h.size = egui::vec2(1240., 800.);
        h.frame(vec![]);
        h.time += 1.;
        h.click(h.app.test_rows[&1].0.center());
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .current()
                .as_ref()
                .unwrap()
                .message,
            1
        );
        h.app.search = "Slow motion 05".into();
        h.app.test_rows.clear();
        h.frame(vec![]);
        h.time += 1.;
        h.frame(vec![]);
        assert_eq!(h.app.test_rows.len(), 1);
        let row = h.app.test_rows[&4].0;
        match activation {
            "keyboard" => {
                h.ctx
                    .memory_mut(|m| m.request_focus(h.app.test_row_ids[&4]));
                h.key(egui::Key::Enter);
            }
            "menu" => {
                h.click(h.app.test_rows[&4].1.center());
                h.frame(vec![]);
                h.click(h.app.test_play_buttons[&4].center());
            }
            _ => h.click(row.center()),
        }
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .current()
                .as_ref()
                .unwrap()
                .message,
            4
        );
        h.app.execute(AppCommand::Previous);
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .current()
                .as_ref()
                .unwrap()
                .message,
            3
        );
        h.app.execute(AppCommand::Next);
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .current()
                .as_ref()
                .unwrap()
                .message,
            4
        );
        h.app.shutdown_core().unwrap();
    }
}

#[test]
fn right_click_opens_track_menu_without_starting_playback() {
    let mut h = Harness::new();
    let row = h.app.test_rows[&0].0;
    let p = row.center();
    for pressed in [true, false] {
        h.frame(vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    assert!(h.app.state.view().session.current().is_none());
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.key(egui::Key::Escape);
}

#[test]
fn track_menu_separates_only_visible_sections() {
    for (scenario, index, sections) in [("emojis", 1, 0), ("emojis", 0, 1), ("playing", 3, 1)] {
        let mut h = Harness::new();
        crate::demo::apply(&mut h.app, scenario);
        let track = &h.app.state.view().playlists[0].tracks[index];
        let message = track.message;
        h.app.search = track.title.clone();
        h.settle();
        h.click(h.app.test_rows[&message].1.center());
        let frame = h.frame(vec![]);
        let actions_end = frame
            .shapes
            .iter()
            .position(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Copy title")
            })
            .expect("track menu actions");
        let separators = frame.shapes[actions_end + 1..]
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::LineSegment { points: [left, right], .. }
                    if left.y == right.y && right.x - left.x > 80.)
            })
            .count();
        assert_eq!(separators, sections, "{scenario}, track {message}");
    }
}

#[test]
fn track_row_mouse_keyboard_and_menu_playback() {
    let mut h = Harness::new();
    let (row, menu) = h.app.test_rows[&0];
    assert!(
        row.right() <= 850. && row.bottom() < 454.,
        "row overflow: {row:?}"
    );
    assert_eq!(row.height(), design::ROW_HEIGHT);
    // Cover, title and blank row space all activate the same row.
    for x in [row.left() + 50., row.left() + 160., row.right() - 60.] {
        h.app.execute(AppCommand::Stop);
        h.time += 1.;
        h.click(egui::pos2(x, row.center().y));
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .current()
                .as_ref()
                .map(|t| t.message),
            Some(0)
        );
        assert!(!h.app.state.playback().state().paused());
    }
    h.time += 1.;
    h.click(row.center());
    assert!(h.app.state.playback().state().paused());
    h.time += 1.;
    h.click(row.center());
    h.click(row.center());
    assert!(
        !h.app.state.playback().state().paused(),
        "double click must not pause after starting"
    );
    h.time += 1.;
    h.click(menu.center());
    assert!(
        !h.app.state.playback().state().paused(),
        "menu must not activate row"
    );
    h.key(egui::Key::Escape);
    h.time += 1.;
    h.click(row.center());
    assert!(h.app.state.playback().state().paused());
    h.key(egui::Key::Enter);
    assert!(!h.app.state.playback().state().paused());
    h.key(egui::Key::Space);
    assert!(
        h.app.state.playback().state().paused(),
        "Space on row toggles playback"
    );

    // Space is text while a search field owns focus.
    let search = egui::Id::new("track-search");
    h.ctx.memory_mut(|m| m.request_focus(search));
    h.frame(vec![]);
    let paused = h.app.state.playback().state().paused();
    h.key(egui::Key::Space);
    assert_eq!(h.app.state.playback().state().paused(), paused);
    let mut reached_row = false;
    for _ in 0..60 {
        h.key(egui::Key::Tab);
        let focused = h.ctx.memory(|m| m.focused());
        if h.app.test_row_ids.values().any(|&id| Some(id) == focused) {
            reached_row = true;
            break;
        }
    }
    assert!(reached_row, "Tab must reach track rows");
}

#[test]
fn warmed_playlist_covers_are_painted_after_scrolling_in_both_directions() {
    let mut h = Harness::new();
    egui_extras::install_image_loaders(&h.ctx);
    crate::demo::apply(&mut h.app, "artwork");

    let cover_at = |h: &Harness, frame: &egui::FullOutput, track: i64| {
        let row = h.app.test_rows[&track].0;
        frame.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if row.contains(rect.rect.center())
                    && rect.rect.width() >= TRACK_ARTWORK_SIZE - 1.
                    && rect.rect.width() <= TRACK_ARTWORK_SIZE + 1. =>
            {
                rect.brush.as_ref().map(|brush| brush.fill_texture_id)
            }
            _ => None,
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let first = loop {
        h.app.process(&h.ctx);
        let frame = h.frame(vec![]);
        if let Some(first) = cover_at(&h, &frame, 0) {
            let all = (0..6).all(|i| {
                let track = h.app.media_track(h.app.playlist_tracks(0)[i].metadata());
                h.app.track_cover(&h.ctx, &track).is_some()
            });
            if all {
                break first;
            }
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    };

    let scroll_id = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new("test-playlist-scroll")))
        .unwrap();
    let offset = |h: &mut Harness, y| {
        let mut state = egui::scroll_area::State::load(&h.ctx, scroll_id).unwrap();
        state.offset.y = y;
        state.store(&h.ctx, scroll_id);
        h.app.test_rows.clear();
        h.frame(vec![])
    };
    let down = offset(&mut h, 12. * design::ROW_HEIGHT);
    assert_eq!(cover_at(&h, &down, 12), Some(first));
    let up = offset(&mut h, 0.);
    assert_eq!(cover_at(&h, &up, 0), Some(first));
}

#[test]
fn removing_track_selected_and_all_downloads_preserves_cover_and_cache_schedule() {
    use gramwave_application::{telegram::AuthorizationState, workflow::AppEvent};

    for removal in ["track", "selected", "all"] {
        let mut h = Harness::new();
        crate::demo::apply(&mut h.app, "offline-storage");
        h.app.settings_open = false;
        crate::demo::apply(&mut h.app, "artwork");
        h.app.tg = Some(crate::adapters::telegram::Telegram::mock_rpc(|request| {
            panic!("unexpected Telegram request after unpinning audio: {request}")
        }));
        h.app
            .state
            .event(AppEvent::Authorization(AuthorizationState::Ready));
        egui_extras::install_image_loaders(&h.ctx);
        h.settle();
        let id = h.app.state.view().playlists[0].tracks[0].id();
        let path = h.app.artwork_path(1).unwrap().to_owned();
        let deadline = h.app.maintain_cache(std::time::Instant::now()).unwrap();
        let track = h.app.media_track(h.app.playlist_tracks(0)[0].metadata());
        let wait_until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let texture = loop {
            h.app.process(&h.ctx);
            h.frame(vec![]);
            if let Some(texture) = h.app.track_cover(&h.ctx, &track) {
                break texture.id;
            }
            assert!(std::time::Instant::now() < wait_until, "cover did not load");
            std::thread::sleep(std::time::Duration::from_millis(2));
        };

        if removal == "track" {
            h.click(h.app.test_rows[&id.message].1.center());
            let frame = h.frame(vec![]);
            let remove = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Remove offline download" => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("removal action in track menu");
            h.click(remove);
        } else {
            h.app.offline_confirm = Some(if removal == "selected" {
                vec![0, 2]
            } else {
                vec![0, 2, 4]
            });
            h.settle();
            h.key(egui::Key::Tab);
            h.key(egui::Key::Enter);
        }
        assert!(h.app.state.offline().path(id).is_none(), "{removal}");
        assert_eq!(
            h.app.maintain_cache(std::time::Instant::now()),
            Some(deadline)
        );
        h.app.process(&h.ctx);
        assert_eq!(h.app.artwork_path(1), Some(path.as_str()));
        assert_eq!(
            h.app.track_cover(&h.ctx, &track).map(|texture| texture.id),
            Some(texture),
        );
    }
}

#[test]
fn playlist_group_actions_follow_display_order_and_can_reverse_it() {
    let mut h = Harness::new();
    h.size = egui::vec2(1240., 800.);
    h.settle();
    let tracks = h.app.playlist_tracks(0);
    let rows: Vec<_> = tracks
        .iter()
        .take(4)
        .map(|t| (t.message, h.app.test_rows[&t.message].0.center()))
        .collect();
    h.pointer(rows[0].1, true);
    h.frame(vec![egui::Event::PointerMoved(rows[1].1)]);
    h.pointer(rows[1].1, false);
    h.click_with(
        rows[3].1,
        egui::PointerButton::Primary,
        egui::Modifiers::CTRL,
    );
    assert!(h.app.state.view().session.current().is_none());

    let selection = [rows[0].0, rows[1].0, rows[3].0];
    let mut expected = Vec::new();
    for (next, reverse) in [(true, false), (false, true), (true, true), (false, false)] {
        let mut added = selection;
        if reverse {
            added.reverse();
        }
        let destination = if next { 0 } else { expected.len() };
        expected.splice(destination..destination, added);
        if next && !reverse {
            h.key(egui::Key::Enter);
            assert!(egui::Popup::is_any_open(&h.ctx));
            h.key(egui::Key::Tab);
            h.key(egui::Key::Enter);
        } else {
            h.click_with(
                rows[3].1,
                egui::PointerButton::Secondary,
                egui::Modifiers::NONE,
            );
            let at = if reverse {
                menu_text(&mut h, "⇅")[usize::from(!next)] - egui::vec2(13., 0.)
            } else {
                menu_text(&mut h, "Add to queue")[0]
            };
            h.click(at);
        }
        h.settle();
        assert_eq!(
            h.app
                .state
                .view()
                .session
                .remaining()
                .iter()
                .map(|entry| entry.message)
                .collect::<Vec<_>>(),
            expected
        );
    }

    h.click_with(
        rows[0].1,
        egui::PointerButton::Secondary,
        egui::Modifiers::NONE,
    );
    let save = menu_text(&mut h, "Save offline")[0];
    h.click(save);
    assert_eq!(
        h.app
            .state
            .offline()
            .pending
            .values()
            .map(|track| track.message)
            .collect::<Vec<_>>(),
        [rows[0].0, rows[1].0, rows[3].0],
    );
}

#[test]
fn keyboard_selection_grows_shrinks_and_skips_playlist_menu_buttons() {
    use egui::{Key, Modifiers};
    let mut h = Harness::new();
    let tracks = h.app.playlist_tracks(0);
    let scope = selection::scope(
        0,
        "",
        h.app.state.view().playlists[0].filters,
        h.app.playlist_order,
    );
    let key = |i: usize| egui::Id::new((0i64, tracks[i].library_id, tracks[i].id()));
    h.ctx
        .memory_mut(|m| m.request_focus(h.app.test_row_ids[&tracks[0].message]));
    h.frame(vec![egui::Event::ModifiersChanged(Modifiers::CTRL)]);
    h.frame(vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
    assert!(h.app.selection.contains(scope, key(0)));
    h.key_with(Key::ArrowDown, Modifiers::CTRL);
    assert!(h.app.selection.contains(scope, key(1)));
    h.key_with(Key::ArrowDown, Modifiers::SHIFT);
    assert!(h.app.selection.contains(scope, key(2)));
    h.key_with(Key::ArrowUp, Modifiers::SHIFT);
    assert!(!h.app.selection.contains(scope, key(2)));
    h.key(Key::Tab);
    assert_eq!(
        h.app.keyboard.focused(&h.ctx),
        Some((WorkspacePane::Playlist, key(2), false))
    );
    h.key(Key::Escape);
    assert!(!h.app.selection.active(scope));
}

#[test]
fn playlist_drag_waits_for_a_second_row_and_outside_clicks_clear_the_range() {
    use egui::{Modifiers, PointerButton};
    let mut h = queue_harness(6);
    let (first, _) = h.app.test_rows[&0];
    let start = first.center();
    let to = h.app.test_rows[&1].0.center();
    let scope = selection::scope(
        0,
        "",
        h.app.state.view().playlists[0].filters,
        h.app.playlist_order,
    );
    h.pointer(start, true);
    h.time += 0.5;
    let within = start + egui::vec2(12., 0.);
    h.frame(vec![egui::Event::PointerMoved(within)]);
    assert!(!h.app.selection.active(scope));
    h.pointer(within, false);
    assert!(!h.app.selection.active(scope));
    assert_eq!(h.app.state.view().session.current().unwrap().message, 1);

    for button in [PointerButton::Primary, PointerButton::Secondary] {
        h.pointer(start, true);
        h.frame(vec![egui::Event::PointerMoved(to)]);
        assert!(h.app.selection.is_group());
        h.pointer(to, false);
        let outside = if button == PointerButton::Primary {
            egui::pos2(10., 670.)
        } else {
            let id = h.app.state.view().session.current().unwrap().entry_id;
            h.app.test_queue_rows[&id].0.center()
        };
        h.click_with(outside, button, Modifiers::NONE);
        assert!(!h.app.selection.active(scope));
    }
    assert!(egui::Popup::is_any_open(&h.ctx));
}

#[test]
fn playlist_popup_navigation_stays_inside_and_uses_the_reverse_column() {
    use egui::{Key, Modifiers, PointerButton};

    fn focused_at(h: &mut Harness, label: &str, column: usize) {
        let pos = menu_text(h, label)[column];
        let id = h.ctx.memory(|m| m.focused()).expect("menu focus");
        assert!(
            h.ctx.read_response(id).unwrap().rect.contains(pos),
            "expected focus on {label} at {pos:?}, focused {id:?} at {:?}",
            h.ctx.read_response(id).unwrap().rect
        );
    }

    let mut h = Harness::new();
    let first = h.app.test_rows[&0].0.center();
    let second = h.app.test_rows[&1].0.center();
    let opener = h.app.test_row_ids[&0];
    h.click_with(first, PointerButton::Primary, Modifiers::CTRL);
    h.key(Key::Enter);
    assert_eq!(h.ctx.memory(|m| m.focused()), None);
    h.key(Key::Enter);
    assert!(egui::Popup::is_any_open(&h.ctx));
    assert!(h.app.state.view().session.current().is_none());
    h.key(Key::Tab);
    focused_at(&mut h, "Play", 0);
    assert!(menu_text(&mut h, "⇅").is_empty());
    h.key_with(Key::Tab, Modifiers::SHIFT);
    focused_at(&mut h, "Copy title", 0);
    h.key(Key::Escape);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(opener));

    h.pointer(first, true);
    h.frame(vec![egui::Event::PointerMoved(second)]);
    h.pointer(second, false);
    h.click_with(first, PointerButton::Secondary, Modifiers::NONE);
    h.settle();
    assert_eq!(h.ctx.memory(|m| m.focused()), None);
    h.key(Key::ArrowUp);
    focused_at(&mut h, "Save offline", 0);
    h.key(Key::Tab);
    focused_at(&mut h, "Play next", 0);
    h.key(Key::ArrowRight);
    focused_at(&mut h, "⇅", 0);
    h.key(Key::ArrowDown);
    focused_at(&mut h, "⇅", 1);
    h.key(Key::Tab);
    focused_at(&mut h, "Save offline", 0);
    h.key(Key::Tab);
    focused_at(&mut h, "Play next", 0);
    h.key(Key::ArrowDown);
    focused_at(&mut h, "Add to queue", 0);
    h.key(Key::ArrowRight);
    h.key(Key::Enter);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(h.app.selection.is_group());
    let tracks = h.app.playlist_tracks(0);
    assert_eq!(
        h.app
            .state
            .view()
            .session
            .remaining()
            .iter()
            .map(|row| row.message)
            .collect::<Vec<_>>(),
        [tracks[1].message, tracks[0].message]
    );
}

#[test]
fn playlist_drag_shrinks_and_ctrl_restores_the_original_groups() {
    use egui::{Modifiers, PointerButton};
    let mut h = Harness::new();
    h.size = egui::vec2(1240., 800.);
    h.settle();
    let tracks = h.app.playlist_tracks(0);
    let scope = selection::scope(
        0,
        "",
        h.app.state.view().playlists[0].filters,
        h.app.playlist_order,
    );
    let keys: Vec<_> = tracks
        .iter()
        .take(5)
        .map(|track| egui::Id::new((0i64, track.library_id, track.id())))
        .collect();
    let pos: Vec<_> = tracks
        .iter()
        .take(5)
        .map(|track| h.app.test_rows[&track.message].0.center())
        .collect();
    let selected = |h: &Harness| {
        keys.iter()
            .enumerate()
            .filter_map(|(i, &key)| h.app.selection.contains(scope, key).then_some(i))
            .collect::<Vec<_>>()
    };

    h.pointer(pos[2], true);
    for (at, expected) in [
        (pos[4], vec![2, 3, 4]),
        (pos[3], vec![2, 3]),
        (egui::pos2(10., pos[3].y), vec![2, 3]),
        (pos[2], vec![]),
        (pos[1], vec![1, 2]),
        (pos[2], vec![]),
    ] {
        h.frame(vec![egui::Event::PointerMoved(at)]);
        assert_eq!(selected(&h), expected);
    }
    h.pointer(pos[2], false);
    assert!(h.app.state.view().session.current().is_none());

    for i in [0, 4] {
        h.click_with(pos[i], PointerButton::Primary, Modifiers::CTRL);
    }
    h.frame(vec![
        egui::Event::PointerMoved(pos[2]),
        egui::Event::PointerButton {
            pos: pos[2],
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::CTRL,
        },
    ]);
    h.frame(vec![egui::Event::PointerMoved(pos[4])]);
    assert_eq!(selected(&h), [0, 2, 3, 4]);
    h.frame(vec![egui::Event::PointerMoved(pos[3])]);
    assert_eq!(selected(&h), [0, 2, 3, 4]);
    h.frame(vec![egui::Event::PointerMoved(pos[2])]);
    assert_eq!(selected(&h), [0, 4]);
    h.pointer(pos[2], false);
    assert!(h.app.state.view().session.current().is_none());
}

#[test]
fn playlist_edge_scroll_selects_hidden_rows_and_shrinks_on_the_way_back() {
    let mut h = Harness::new();
    h.size = egui::vec2(1240., 800.);
    h.settle();
    let (viewport, initial) = h.list_scroll("test-playlist-scroll");
    let tracks = h.app.playlist_tracks(0);
    let scope = selection::scope(
        0,
        "",
        h.app.state.view().playlists[0].filters,
        h.app.playlist_order,
    );
    let selected = |h: &Harness, at: usize| {
        let track = &tracks[at];
        h.app
            .selection
            .contains(scope, egui::Id::new((0i64, track.library_id, track.id())))
    };
    let first = h.app.test_rows[&tracks[0].message].0.center();
    let bottom = egui::pos2(first.x, viewport.bottom() + 5.);
    let farther = bottom + egui::vec2(0., 45.);
    let top = egui::pos2(first.x, viewport.top() - 5.);
    let last = tracks.len() - 1;

    h.pointer(first, true);
    h.frame(vec![egui::Event::PointerMoved(bottom)]);
    let near = h.list_scroll("test-playlist-scroll").1;
    assert!(near > initial);
    h.frame(vec![egui::Event::PointerMoved(farther)]);
    assert!(h.list_scroll("test-playlist-scroll").1 - near > near - initial);
    assert!(!selected(&h, last));
    for _ in 0..240 {
        h.frame(vec![]);
    }
    let (_, end) = h.list_scroll("test-playlist-scroll");
    assert!(end > initial + design::ROW_HEIGHT);
    assert!(selected(&h, last));
    h.settle();
    assert_eq!(h.list_scroll("test-playlist-scroll").1, end);

    h.frame(vec![egui::Event::PointerMoved(top)]);
    assert!(!selected(&h, last));
    h.settle();
    assert!(h.list_scroll("test-playlist-scroll").1 < end);
    for _ in 0..240 {
        h.frame(vec![]);
    }
    assert!((h.list_scroll("test-playlist-scroll").1 - initial).abs() < 0.5);
    assert!(!h.app.selection.active(scope));

    h.frame(vec![egui::Event::PointerMoved(bottom)]);
    h.settle();
    h.key(egui::Key::Escape);
    let (_, stopped) = h.list_scroll("test-playlist-scroll");
    h.settle();
    h.pointer(bottom, false);
    assert_eq!(h.list_scroll("test-playlist-scroll").1, stopped);
    assert!(h.app.state.view().session.current().is_none());
}

#[test]
fn playlist_menu_buttons_fill_the_rows_and_highlight_both_actions() {
    let mut h = Harness::new();
    h.size = egui::vec2(1240., 800.);
    h.settle();
    let first = h.app.test_rows[&0].0.center();
    let second = h.app.test_rows[&1].0.center();
    h.pointer(first, true);
    h.frame(vec![egui::Event::PointerMoved(second)]);
    h.pointer(second, false);
    h.click_with(first, egui::PointerButton::Secondary, egui::Modifiers::NONE);
    h.settle();
    let forward = menu_text(&mut h, "Play next")[0];
    let reverse = menu_text(&mut h, "⇅")[0];
    let append = menu_text(&mut h, "Add to queue")[0];
    let palette = design::palette(h.app.state.view().light);
    let hover = |h: &mut Harness, position| {
        h.frame(vec![egui::Event::PointerMoved(position)]);
        h.frame(vec![])
            .shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let rects = hover(&mut h, forward);
    let row = rects
        .iter()
        .find(|rect| {
            rect.fill == palette.selected
                && rect.rect.contains(forward)
                && rect.rect.contains(reverse)
        })
        .expect("full row highlight");
    let reverse_face = rects
        .iter()
        .find(|rect| {
            rect.fill == palette.raised
                && rect.rect.contains(reverse)
                && !rect.rect.contains(forward)
        })
        .expect("neutral reverse button");
    assert!(rects.iter().any(|rect| rect.rect == reverse_face.rect
        && rect.stroke.color == palette.selected
        && rect.stroke.width > 0.
        && rect.stroke_kind == egui::StrokeKind::Inside));
    assert!(
        hover(&mut h, reverse)
            .iter()
            .any(|rect| rect.fill == palette.selected && rect.rect == reverse_face.rect)
    );

    let below = egui::pos2(append.x, row.rect.bottom() + 0.5);
    assert!(
        hover(&mut h, below)
            .iter()
            .any(|rect| rect.fill == palette.selected
                && rect.rect.contains(below)
                && rect.rect.contains(append))
    );
    h.click(below);
    assert_eq!(h.app.state.view().session.remaining().len(), 2);
}

#[test]
fn single_track_menu_places_open_source_message_above_copy() {
    let mut h = Harness::new();
    h.click(h.app.test_rows[&0].1.center());
    let open = menu_text(&mut h, "Open source message")[0];
    let copy = menu_text(&mut h, "Copy message link")[0];
    assert!(copy.y > open.y);
}

#[test]
fn playlist_sort_starts_at_the_top_then_keeps_browsed_tracks_in_view() {
    use gramwave_domain::PlaylistOrder;

    let mut h = Harness::new();
    let key = "test-playlist-scroll";
    h.settle();
    h.app.playlist_order = PlaylistOrder::OldestFirst;
    h.settle();
    assert_eq!(h.list_scroll(key).1, 0.);
    assert!(h.app.test_rows.contains_key(&39));

    let (viewport, _) = h.list_scroll(key);
    h.frame(vec![
        egui::Event::PointerMoved(viewport.center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -800.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    h.settle();
    h.app.test_rows.clear();
    h.settle();
    let (viewport, before) = h.list_scroll(key);
    assert!(before > 200.);
    let (id, y) = h
        .app
        .test_rows
        .iter()
        .filter(|(_, (rect, _))| viewport.contains(rect.center()))
        .min_by_key(|(_, (rect, _))| (rect.center().y - viewport.center().y).abs().to_bits())
        .map(|(&id, (rect, _))| (id, rect.center().y - viewport.top()))
        .unwrap();
    h.app.playlist_order = PlaylistOrder::NewestFirst;
    h.app.test_rows.clear();
    h.settle();
    let (viewport, after) = h.list_scroll(key);
    assert!((before - after).abs() > 100.);
    assert!((h.app.test_rows[&id].0.center().y - viewport.bottom() + y).abs() < 1.);

    h.frame(vec![
        egui::Event::PointerMoved(viewport.center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., 10_000.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    h.settle();
    h.settle();
    assert_eq!(h.list_scroll(key).1, 0.);
    h.app.playlist_order = PlaylistOrder::OldestFirst;
    h.settle();
    assert!(h.list_scroll(key).1 > before);
}

#[test]
fn playlist_sort_holds_the_current_row_before_scrolling_and_through_history_loading() {
    use gramwave_application::{
        library::LibraryCommand,
        model::Track,
        telegram::MediaPage,
        workflow::{AppEvent, Effect},
    };
    use gramwave_domain::PlaylistOrder;

    let mut h = Harness::new();
    h.size = egui::vec2(1240., 850.);
    let mut state = h.app.state.view().clone();
    let playlist = &mut state.playlists[0];
    for (i, track) in playlist.tracks.iter_mut().enumerate() {
        track.message = 200 - i as i64;
    }
    playlist.filters = [true, false, false];
    playlist.done = [false, true, true];
    h.app.state = gramwave_application::AppCore::new(state);
    let key = "test-playlist-scroll";
    h.settle();
    let (viewport, offset) = h.list_scroll(key);
    assert_eq!(offset, 0.);
    let message = 196;
    let before = h.app.test_rows[&message].0.top() - viewport.top();
    assert!(before >= design::ROW_HEIGHT);
    assert!(before + 2. * design::ROW_HEIGHT <= viewport.height());
    let track = h.app.state.view().playlists[0].tracks[4].clone();
    h.app.execute(AppCommand::Play(track));

    h.app.state.library_command(LibraryCommand::Connected(1));
    let request = h
        .app
        .state
        .command(AppCommand::LoadOldest {
            chat: 0,
            retry: false,
        })
        .into_iter()
        .find_map(|effect| match effect {
            Effect::QueuePage {
                operation,
                browsing: true,
                ..
            } => Some(operation.key()),
            _ => None,
        })
        .unwrap();
    h.app.playlist_order = PlaylistOrder::OldestFirst;
    let assert_position = |h: &mut Harness| {
        h.app.test_rows.clear();
        h.settle();
        let (viewport, _) = h.list_scroll(key);
        let after = h.app.test_rows[&message].0.top() - viewport.top();
        assert!((after - before).abs() < 1., "{after} vs {before}");
    };
    assert_position(&mut h);

    h.app.state.event(AppEvent::QueuePage {
        request,
        browsing: true,
        result: Ok(MediaPage {
            tracks: (140..150)
                .map(|message| {
                    Track {
                        message,
                        ..Default::default()
                    }
                    .into()
                })
                .collect(),
            newest: 149,
            next: 149,
        }),
    });
    assert!(
        h.app.state.view().playlists[0]
            .tracks
            .iter()
            .any(|track| track.message == 140)
    );
    assert_position(&mut h);

    h.app.playlist_order = PlaylistOrder::NewestFirst;
    assert_position(&mut h);
}

#[test]
fn playlist_sort_prioritizes_the_current_row_only_outside_the_edge_zones() {
    use gramwave_domain::PlaylistOrder;

    for (distance, bottom, keep_current) in [
        (92., false, true),
        (92., true, true),
        (25., false, false),
        (25., true, false),
        (-20., false, false),
        (-20., true, false),
        (-75., false, false),
    ] {
        let mut h = Harness::new();
        h.size = egui::vec2(1240., 850.);
        h.settle();
        let key = "test-playlist-scroll";
        let tracks = h.app.playlist_tracks(0);
        let current_index = 14;
        h.app
            .execute(AppCommand::Play(tracks[current_index].metadata()));
        h.settle();
        let stride = h.app.test_rows[&tracks[1].message].0.top()
            - h.app.test_rows[&tracks[0].message].0.top();
        let (viewport, _) = h.list_scroll(key);
        let top = if bottom {
            viewport.height() - design::ROW_HEIGHT - distance
        } else {
            distance
        };
        h.frame(vec![
            egui::Event::PointerMoved(viewport.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., top - current_index as f32 * stride),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        h.settle();
        h.app.test_rows.clear();
        h.settle();
        let (viewport, offset) = h.list_scroll(key);
        assert!((current_index as f32 * stride - offset - top).abs() < 1.);
        if let Some((row, _)) = h.app.test_rows.get(&tracks[current_index].message) {
            assert!((row.top() - viewport.top() - top).abs() < 1.);
        }
        let current = tracks[current_index].message;
        let clipped: Vec<_> = if keep_current {
            Vec::new()
        } else {
            h.app
                .test_rows
                .iter()
                .filter_map(|(&message, (row, _))| {
                    let height = viewport.intersect(*row).height();
                    (height > 0. && height < design::ROW_HEIGHT).then_some((
                        message,
                        height,
                        row.top() < viewport.top(),
                    ))
                })
                .collect()
        };
        assert_eq!(clipped.is_empty(), keep_current);

        for order in [PlaylistOrder::OldestFirst, PlaylistOrder::NewestFirst] {
            h.app.playlist_order = order;
            h.app.test_rows.clear();
            h.settle();
            let (viewport, new_offset) = h.list_scroll(key);
            if keep_current {
                assert!((h.app.test_rows[&current].0.top() - viewport.top() - top).abs() < 1.);
            }
            for &(message, height, was_above) in &clipped {
                let row = h.app.test_rows[&message].0;
                let reverse = order == PlaylistOrder::OldestFirst;
                assert!(
                    (viewport.intersect(row).height() - height).abs() < 1.,
                    "visible height changed with the current row {distance} points from the edge"
                );
                assert_eq!(row.top() < viewport.top(), was_above ^ reverse);
            }
            if order == PlaylistOrder::NewestFirst {
                assert!((new_offset - offset).abs() < 1.);
            }
        }
    }
}

#[test]
fn playlist_shuffle_starts_from_the_full_filtered_list_and_play_all_turns_it_off() {
    let mut h = Harness::new();
    h.size.y = 620.;
    h.settle();
    let count = h.app.playlist_tracks(0).len();
    h.app.search = "nothing matches this".into();
    h.settle();
    let button =
        |h: &Harness, id| -> egui::Rect { h.ctx.data(|d| d.get_temp(egui::Id::new(id))).unwrap() };
    let shuffle = button(&h, "test-play-shuffle");
    let play = button(&h, "test-play-all");
    assert!(shuffle.left() >= play.right());
    h.frame(vec![egui::Event::PointerMoved(shuffle.center())]);
    for _ in 0..5 {
        h.settle();
    }
    assert!(menu_text(&mut h, "Play shuffle").is_empty());
    h.click(shuffle.center());
    assert!(h.app.state.view().shuffle);
    assert_eq!(h.app.state.view().session.snapshot().len(), count);
    h.click(play.center());
    assert!(!h.app.state.view().shuffle);
    assert_eq!(h.app.state.view().session.current().unwrap().message, 0);
}

#[test]
fn pending_playlist_shuffle_shows_loading_in_both_themes() {
    use gramwave_application::{
        commands::PlaylistStart,
        library::LibraryCommand,
        workflow::{AppEvent, Effect},
    };

    for light in [false, true] {
        let mut h = Harness::new();
        h.size = egui::vec2(1250., 720.);
        let mut state = h.app.state.view().clone();
        state.light = light;
        let chat = state.playlists[0].id;
        state.playlists[0].filters = [true, false, false];
        state.playlists[0].done = [false, true, true];
        h.app.state = gramwave_application::AppCore::new(state);
        h.app.state.library_command(LibraryCommand::Connected(1));
        h.settle();
        assert!(menu_text(&mut h, "Loading music…").is_empty());

        let request = h
            .app
            .state
            .command(AppCommand::StartPlaylist {
                chat,
                start: PlaylistStart::Shuffled,
                order: Default::default(),
            })
            .into_iter()
            .find_map(|effect| match effect {
                Effect::ShuffleSample { operation, .. } => Some(operation.key()),
                _ => None,
            })
            .unwrap();
        assert_eq!(menu_text(&mut h, "Loading music…").len(), 1);
        h.app.state.event(AppEvent::ShuffleSample {
            request,
            result: Err(gramwave_application::AppError::Unavailable("Telegram")),
        });
        assert!(menu_text(&mut h, "Loading music…").is_empty());
    }
}

#[test]
fn compact_playlist_menu_exposes_play_shuffle() {
    let mut h = Harness::new();
    h.size = egui::vec2(850., 550.);
    h.settle();
    let search: egui::Rect = h
        .ctx
        .data(|data| data.get_temp(egui::Id::new(("test-search-rect", "track-search"))))
        .unwrap();
    h.click(search.right_center() + egui::vec2(28., 0.));
    h.settle();
    let action = menu_text(&mut h, "Play shuffle")[0];
    h.click(action);
    assert!(h.app.state.view().shuffle);
    assert!(!egui::Popup::is_any_open(&h.ctx));
}

#[test]
fn a_downward_scroll_requests_playlist_metadata_without_opening_the_chat_again() {
    use gramwave_application::{
        library::{LibraryCommand, LibraryEffect},
        model::{Playlist, Track},
        telegram::AuthorizationState,
        workflow::{AppEvent, Effect},
    };
    let mut h = Harness::new();
    h.size = egui::vec2(1240., 800.);
    let mut state = h.app.state.view().clone();
    state.playlists = vec![Playlist {
        id: 0,
        tracks: (101..=160)
            .rev()
            .map(|message| Track {
                message,
                ..Default::default()
            })
            .collect(),
        filters: [true, false, false],
        cursors: [100, 0, 0],
        done: [false, true, true],
        ..Default::default()
    }];
    h.app.state = gramwave_application::AppCore::new(state);
    h.app.state.library_command(LibraryCommand::Connected(1));
    h.app
        .state
        .event(AppEvent::Authorization(AuthorizationState::Ready));
    h.app.demo = false;
    h.settle();
    let now = std::time::Instant::now();
    assert!(h.app.state.pump(now, true).is_empty());
    let (viewport, _) = h.list_scroll("test-playlist-scroll");
    h.frame(vec![
        egui::Event::PointerMoved(viewport.center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -3600.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    h.settle();
    let effects = h.app.state.pump(now, true);
    assert!(matches!(&effects[..], [
        Effect::Library(LibraryEffect::Index { playlist, mode: gramwave_application::library::IndexMode::Page, .. })
    ] if playlist.cursors[0] == 100));
}
