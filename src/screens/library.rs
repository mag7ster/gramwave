use super::{
    TRACK_SCROLL_GUTTER, WorkspacePane, change_progress, chat_art, chat_title_galley,
    keyboard::{self, ListNavigation, empty_label, focus_outline},
    lifted_row, list_scroll_area, search_field, selection, show_chat_title,
};
use crate::application::commands::AppCommand;
use crate::{App, design, tr};
use design::Icon;
use eframe::egui;
use std::collections::HashMap;

const ART_SIZE: f32 = 40.;
const ROW_MARGIN: f32 = 8.;
const ROW_HEIGHT: f32 = ART_SIZE + ROW_MARGIN * 2.;
const ROW_GAP: f32 = 3.;
const PIN_SLOT_SIZE: f32 = 36.;
const PIN_SLOT_INSET: f32 = 4.;
const PIN_BUTTON_SIZE: f32 = 28.;
const CHAT_EMOJI_SIZE: f32 = 18.;

#[derive(Clone)]
struct PinDrag {
    id: egui::Id,
    from: usize,
    slot: usize,
    grab: egui::Vec2,
    order: Vec<i64>,
    frame: u64,
}

#[derive(Clone, Copy)]
struct LiftedPin {
    from: usize,
    slot: usize,
    rect: egui::Rect,
}

fn chat_row_id(ui: &egui::Ui, chat: i64) -> egui::Id {
    ui.id().with(("chat", chat))
}

fn pin_drag(
    ui: &egui::Ui,
    list: egui::Rect,
    stride: f32,
    order: &[i64],
) -> (Option<LiftedPin>, Option<AppCommand>) {
    let ctx = ui.ctx();
    let key = ui.id().with("pin-drag");
    let frame = ctx.cumulative_frame_nr();
    let (down, released, cancelled, origin, pointer) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            !i.focused || i.key_pressed(egui::Key::Escape),
            i.pointer.press_origin(),
            i.pointer.interact_pos(),
        )
    });
    let drag = ctx.data_mut(|data| data.remove_temp::<Option<PinDrag>>(key).flatten());
    let Some(mut drag) = drag.or_else(|| {
        if cancelled || !down || order.len() < 2 {
            return None;
        }
        let origin = origin?;
        if pointer.is_none_or(|pos| pos.distance(origin) < 4.) {
            return None;
        }
        let id = ctx.dragged_id()?;
        let from = order.iter().position(|&chat| chat_row_id(ui, chat) == id)?;
        Some(PinDrag {
            id,
            from,
            slot: from,
            grab: origin - ctx.read_response(id)?.rect.min,
            order: order.to_vec(),
            frame,
        })
    }) else {
        return (None, None);
    };
    let dragging = down && ctx.is_being_dragged(drag.id);
    let dropping = released && ctx.drag_stopped_id() == Some(drag.id);
    let valid = drag.order == order && drag.frame.saturating_add(1) >= frame;
    let viewport = selection::drag_viewport(ui, list);
    let inside = pointer.is_some_and(|pos| viewport.contains(pos));
    let rect = egui::Rect::from_min_size(
        pointer.unwrap_or(list.min + drag.grab) - drag.grab,
        egui::vec2(list.width(), ROW_HEIGHT),
    );
    let y = (rect.top() - list.top()) / stride;
    if valid && inside {
        drag.slot = (y.round() as usize).min(order.len() - 1);
    }
    let lifted = LiftedPin {
        from: drag.from,
        slot: drag.slot,
        rect,
    };
    if valid && !cancelled && dragging && pointer.is_some() {
        drag.frame = frame;
        ctx.data_mut(|data| data.insert_temp(key, Some(drag)));
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some(pos) = pointer.filter(|_| inside) {
            selection::scroll_drag_edge(ui, list, viewport, pos.y);
        }
        return (Some(lifted), None);
    }
    if ctx.is_being_dragged(drag.id) {
        ctx.stop_dragging();
    }
    if valid && pointer.is_some() {
        ctx.animate_value_with_time(drag.id.with("pin-y"), y, 0.);
        ctx.animate_value_with_time(drag.id.with("pin-x"), rect.left() - list.left(), 0.);
    }
    if valid && !cancelled && dropping && inside && drag.from != drag.slot {
        return (
            Some(lifted),
            Some(AppCommand::MoveChatPin {
                chat: order[drag.from],
                target: order[drag.slot],
            }),
        );
    }
    (None, None)
}

impl App {
    pub(super) fn library_screen(&mut self, ui: &mut egui::Ui, docked: bool) {
        #[cfg(target_os = "macos")]
        if docked {
            ui.horizontal(|ui| {
                ui.add_space(super::traffic_light_inset(
                    true,
                    ui.input(|input| input.viewport().fullscreen.unwrap_or(false)),
                    ui.ctx().zoom_factor(),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (_, action) = super::application_menu(ui, true);
                    self.apply_application_menu(ui.ctx(), action);
                });
            });
        }
        let trigger = egui::Frame::NONE
            .inner_margin(egui::Margin {
                right: if docked { -4 } else { TRACK_SCROLL_GUTTER },
                ..egui::Margin::ZERO
            })
            .show(ui, |ui| self.chat_search_field(ui))
            .inner;
        let duration = if self.chat_search_active { 0.23 } else { 0.18 };
        let progress = change_progress(ui, "chat-list-mode", self.chat_search_active, duration);
        if docked {
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    right: -16,
                    ..egui::Margin::ZERO
                })
                .show(ui, |ui| self.library_chats(ui, progress, trigger.as_ref()));
        } else {
            self.library_chats(ui, progress, trigger.as_ref());
        }
        if let Some(trigger) = trigger {
            focus_outline(ui, &trigger);
        }
    }

    fn chat_search_field(&mut self, ui: &mut egui::Ui) -> Option<egui::Response> {
        let was_active = self.chat_search_active;
        let mut active = was_active;
        let response = search_field(
            ui,
            &mut self.chat_query,
            "chat-search",
            tr("Find a chat"),
            Some(&mut active),
        );
        if active != was_active {
            self.set_chat_search_active(active);
        }
        response
    }

    fn library_chats(
        &mut self,
        ui: &mut egui::Ui,
        progress: f32,
        trigger: Option<&egui::Response>,
    ) {
        const STAGGER: f32 = 0.45;
        let query = self.chat_query.trim();
        let search = self.state.library().search();
        let mut indices = self.chat_search_indices(self.chat_search_active, query);
        if self.chat_search_active && !query.is_empty() && search.query == query {
            if search.loading() {
                ui.weak(tr("Searching chats…"));
            }
            if let Some(error) = &search.error {
                ui.label(error.to_string());
                if ui.button(tr("Retry search")).clicked() {
                    self.retry_chat_search();
                }
            }
        }
        if indices.is_empty() {
            let label = if self.chat_search_active {
                tr("No chats found")
            } else {
                tr("Pin chats here, or find one using search.")
            };
            if let Some(trigger) = trigger {
                self.keyboard.empty(ui, WorkspacePane::Library, trigger);
                ui.weak(label);
            } else {
                let response = empty_label(ui, label);
                self.keyboard.empty(ui, WorkspacePane::Library, &response);
                focus_outline(ui, &response);
            }
        }
        let mut recent = Vec::new();
        if self.chat_search_active && self.chat_query.trim().is_empty() {
            let state = self.state.view();
            if !state.recent_chats.is_empty() {
                let mut by_id: HashMap<_, _> = indices
                    .iter()
                    .map(|&i| (state.playlists[i].id, i))
                    .collect();
                recent.extend(state.recent_chats.iter().filter_map(|id| by_id.remove(id)));
                indices.retain(|&i| by_id.contains_key(&state.playlists[i].id));
            }
        }
        let recent_len = recent.len();
        recent.extend(indices);
        let pin_order: Vec<_> = recent
            .iter()
            .filter(|_| !self.chat_search_active)
            .map(|&i| self.state.view().playlists[i].id)
            .collect();
        let mut open = None;
        let mut toggle = None;
        let mut move_pin = None;
        let mut recent_action = None;
        let mut hovered = None;
        let mut pin_action_clicked = false;
        let area = list_scroll_area(ui).id_salt("chat-list");
        let scroll = &mut ui.spacing_mut().scroll;
        scroll.floating = true;
        scroll.floating_allocated_width = 0.;
        let draw = |ui: &mut egui::Ui| {
            if recent_len > 0 {
                ui.horizontal(|ui| {
                    ui.weak(tr("Recent"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = tr("Clear recent chats");
                        let icon = Icon::Trash
                            .image(design::colors(ui).muted, 14.)
                            .alt_text(&label);
                        let clear = ui
                            .add(
                                egui::Button::image(icon)
                                    .frame_when_inactive(false)
                                    .min_size(egui::vec2(28., 28.)),
                            )
                            .on_hover_text(label);
                        #[cfg(test)]
                        ui.data_mut(|data| {
                            data.insert_temp(egui::Id::new("test-clear-recent-chats"), clear.id)
                        });
                        if clear.clicked() {
                            recent_action = Some(AppCommand::ClearRecentChats);
                        }
                    });
                });
            }
            let clip = ui.clip_rect();
            let stride = ROW_HEIGHT + ROW_GAP + ui.spacing().item_spacing.y;
            let nav = ListNavigation::new(WorkspacePane::Library, recent.len(), stride);
            let key_at = |i: usize| egui::Id::new(self.state.view().playlists[recent[i]].id);
            self.keyboard.step(ui, nav, false, key_at, None);
            let first_visible =
                ((clip.top() - ui.next_widget_position().y) / stride).floor() as usize;
            let visible_slots = (clip.height() / stride).ceil().max(1.) as usize;
            let list = egui::Rect::from_min_size(
                ui.next_widget_position(),
                egui::vec2(ui.available_width(), pin_order.len() as f32 * stride),
            );
            let (lifted, moved) = pin_drag(
                ui,
                list,
                stride,
                if progress == 1. { &pin_order } else { &[] },
            );
            move_pin = moved;
            if let Some(lifted) = lifted {
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        list.min + egui::vec2(0., lifted.slot as f32 * stride),
                        egui::vec2(list.width(), ROW_HEIGHT),
                    ),
                    8.,
                    design::colors(ui).raised,
                );
            }
            if self.chat_search_active {
                let start = first_visible.min(recent.len());
                let end = (start + visible_slots + 1).min(recent.len());
                self.note_search_artwork(
                    recent
                        .iter()
                        .map(|&i| self.state.view().playlists[i].id)
                        .collect(),
                    start..end,
                );
            }
            for (row, i) in recent.into_iter().enumerate() {
                if recent_len > 0 && row == recent_len {
                    ui.separator();
                }
                let delay = STAGGER * row.saturating_sub(first_visible).min(visible_slots) as f32
                    / visible_slots as f32;
                let phase = ((progress - delay) / (1. - STAGGER)).clamp(0., 1.);
                let arrived = egui::emath::easing::cubic_out(phase);
                let origin = ui.next_widget_position()
                    + egui::vec2(ui.available_width() / 2., ROW_HEIGHT / 2.);
                let scale = egui::lerp(0.65..=1., arrived);
                let mut transform = egui::emath::TSTransform::new(
                    origin.to_vec2() * (1. - scale) + egui::vec2(0., -26. * (1. - arrived)),
                    scale,
                );
                let p = &self.state.view().playlists[i];
                let id = p.id;
                let pinned = self.chat_is_pinned(id);
                let row_id = chat_row_id(ui, id);
                let floating = lifted.filter(|lifted| lifted.from == row);
                let pin_hovered = ui
                    .ctx()
                    .read_response(row_id.with("pin-action"))
                    .is_some_and(|action| action.hovered());
                let hovered_row = (ui
                    .ctx()
                    .read_response(row_id)
                    .is_some_and(|row| row.hovered())
                    || pin_hovered)
                    && lifted.is_none();
                let pin_focused = ui
                    .ctx()
                    .memory(|memory| memory.has_focus(row_id.with("pin-action")));
                let row_focused = ui.memory(|memory| memory.has_focus(row_id));
                let pin_visible = self.chat_search_active
                    && (hovered_row || row_focused || pin_hovered || pin_focused);
                let hover =
                    ui.ctx()
                        .animate_bool_with_time(row_id.with("hover"), hovered_row, 0.14);
                let colors = design::colors(ui);
                let row_fill = if floating.is_some() {
                    egui::Color32::TRANSPARENT
                } else if self.opened_chat == Some(id) {
                    colors.selected
                } else {
                    colors.raised.gamma_multiply(hover)
                };
                let frame = egui::Frame::new()
                    .fill(row_fill)
                    .corner_radius(8)
                    .inner_margin(egui::Margin {
                        right: if self.chat_search_active {
                            0
                        } else {
                            ROW_MARGIN as i8
                        },
                        ..egui::Margin::same(ROW_MARGIN as i8)
                    });
                let mut pin_slot = None;
                let mut status_emoji = None;
                let mut draw = |ui: &mut egui::Ui| {
                    frame
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                #[cfg(test)]
                                let avatar_rect = egui::Rect::from_min_size(
                                    ui.next_widget_position(),
                                    egui::Vec2::splat(ART_SIZE),
                                );
                                #[cfg(test)]
                                ui.ctx().data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::new(("test-chat-avatar", id)),
                                        avatar_rect,
                                    )
                                });
                                chat_art(
                                    ui,
                                    p,
                                    ui.is_rect_visible(egui::Rect::from_min_size(
                                        ui.next_widget_position(),
                                        egui::Vec2::splat(ART_SIZE),
                                    ))
                                    .then(|| self.chat_cover(ui.ctx(), p.id))
                                    .flatten(),
                                    ART_SIZE,
                                );
                                let _title_end =
                                    chat_title(ui, &p.title, p.emoji_status.is_some(), 14., 1);
                                #[cfg(test)]
                                ui.ctx().data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::new(("test-chat-title-end", id)),
                                        _title_end,
                                    )
                                });
                                #[cfg(test)]
                                if p.emoji_status.is_some() {
                                    let emoji_rect = egui::Rect::from_min_size(
                                        ui.next_widget_position(),
                                        egui::Vec2::splat(CHAT_EMOJI_SIZE),
                                    );
                                    ui.ctx().data_mut(|data| {
                                        data.insert_temp(
                                            egui::Id::new(("test-chat-emoji", id)),
                                            emoji_rect,
                                        )
                                    });
                                }
                                if p.emoji_status.is_some() {
                                    status_emoji = Some(egui::Rect::from_min_size(
                                        ui.next_widget_position(),
                                        egui::Vec2::splat(CHAT_EMOJI_SIZE),
                                    ));
                                }
                                self.chat_emoji(ui, p.emoji_status, CHAT_EMOJI_SIZE, None);
                                if self.chat_search_active {
                                    pin_slot = Some(egui::Rect::from_min_size(
                                        egui::pos2(
                                            ui.max_rect().right() - PIN_SLOT_INSET - PIN_SLOT_SIZE,
                                            ui.max_rect().center().y - PIN_SLOT_SIZE / 2.,
                                        ),
                                        egui::vec2(PIN_SLOT_SIZE, PIN_SLOT_SIZE),
                                    ));
                                }
                            });
                        })
                        .response
                        .rect
                };
                if let Some(floating) = floating {
                    draw(&mut lifted_row(
                        ui,
                        ui.id().with("lifted-pin"),
                        floating.rect,
                    ));
                    self.image_wanted
                        .push(self.state.library().playlist_artwork(id).file);
                    ui.allocate_space(egui::vec2(list.width(), ROW_HEIGHT));
                    ui.add_space(ROW_GAP);
                    continue;
                }
                if !self.chat_search_active {
                    let mut slot = row;
                    if let Some(lifted) = lifted {
                        slot -= usize::from(row > lifted.from);
                        slot += usize::from(slot >= lifted.slot);
                    }
                    let time = ui.style().animation_time;
                    let y =
                        ui.ctx()
                            .animate_value_with_time(row_id.with("pin-y"), slot as f32, time);
                    let x = ui
                        .ctx()
                        .animate_value_with_time(row_id.with("pin-x"), 0., time);
                    transform.translation += egui::vec2(x, (y - row as f32) * stride);
                }
                let rect = if transform != egui::emath::TSTransform::IDENTITY {
                    ui.with_visual_transform(transform, |ui| {
                        ui.set_clip_rect(transform.inverse() * clip);
                        ui.multiply_opacity((2. * phase).min(1.));
                        draw(ui)
                    })
                    .inner
                } else {
                    ui.scope(draw).inner
                };
                let visible_rect = transform * rect;
                let pin_visible_slot = pin_slot.map(|slot| transform * slot);
                #[cfg(test)]
                ui.data_mut(|data| {
                    data.insert_temp(egui::Id::new(("test-chat-row", id)), visible_rect)
                });
                ui.add_space(ROW_GAP);
                if phase == 0. {
                    if self.keyboard.targets(nav.pane, egui::Id::new(id)) {
                        self.keyboard.reveal(ui, rect, nav, row);
                    }
                    continue;
                }
                let can_drag = !self.chat_search_active && pin_order.len() > 1 && progress == 1.;
                let response = ui.interact(
                    visible_rect,
                    row_id,
                    if can_drag {
                        egui::Sense::click_and_drag()
                    } else {
                        keyboard::row_sense(ui, visible_rect)
                    },
                );
                #[cfg(test)]
                ui.data_mut(|data| {
                    data.insert_temp(egui::Id::new(("test-chat-row-hit", id)), response.rect)
                });
                if can_drag
                    && lifted.is_none()
                    && response.is_pointer_button_down_on()
                    && ui.input(|i| {
                        i.focused && i.pointer.primary_down() && !i.key_pressed(egui::Key::Escape)
                    })
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                if !ui.is_rect_visible(response.rect)
                    && self.keyboard.targets(nav.pane, egui::Id::new(id))
                {
                    self.keyboard.reveal(ui, rect, nav, row);
                }
                self.keyboard.row(
                    ui,
                    nav,
                    row,
                    egui::Id::new(id),
                    false,
                    (&response, response.rect),
                );
                focus_outline(ui, &response);
                if pin_visible && let Some(slot) = pin_slot {
                    let slot = pin_visible_slot.unwrap_or(transform * slot);
                    let face = slot.shrink((PIN_SLOT_SIZE - PIN_BUTTON_SIZE) / 2.);
                    let fade = egui::Rect::from_min_max(
                        egui::pos2(slot.left() - 12., slot.top()),
                        egui::pos2(response.rect.right(), slot.bottom()),
                    );
                    super::paint_row_fade(ui, fade, row_fill, colors.panel);
                    if let Some(emoji) = status_emoji.map(|emoji| transform * emoji)
                        && emoji.intersects(fade)
                    {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                emoji.left_top(),
                                egui::pos2(response.rect.right(), emoji.bottom()),
                            ),
                            0.,
                            super::opaque_row_fill(row_fill, colors.panel),
                        );
                    }
                    let label = if pinned {
                        tr("Unpin chat")
                    } else {
                        tr("Pin chat")
                    };
                    let icon = if pinned { Icon::Unpin } else { Icon::Pin };
                    let hit = ui.interact(slot, row_id.with("pin-action"), egui::Sense::click());
                    hit.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &label)
                    });
                    if hit.hovered() || hit.has_focus() || hit.is_pointer_button_down_on() {
                        let widgets = &ui.visuals().widgets;
                        let fill = if self.opened_chat == Some(id) {
                            colors.raised
                        } else if hit.is_pointer_button_down_on() {
                            widgets.active.bg_fill
                        } else {
                            widgets.hovered.bg_fill
                        };
                        ui.painter().rect_filled(face, 4., fill);
                    }
                    icon.image(design::colors(ui).muted, 16.)
                        .alt_text(&label)
                        .paint_at(ui, face.shrink(6.));
                    focus_outline(ui, &hit);
                    #[cfg(test)]
                    ui.data_mut(|data| {
                        data.insert_temp(egui::Id::new(("test-chat-pin", id)), (hit.rect, hit.id))
                    });
                    let keyboard_activate = hit.has_focus()
                        && ui.input(|input| {
                            input.key_pressed(egui::Key::Enter)
                                || input.key_pressed(egui::Key::Space)
                        });
                    if keyboard_activate {
                        ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Space);
                        });
                    }
                    if hit.clicked() || keyboard_activate {
                        pin_action_clicked = true;
                        toggle = Some(id);
                    }
                }
                if ui.is_rect_visible(response.rect) {
                    self.image_wanted
                        .push(self.state.library().playlist_artwork(p.id).file);
                }
                if self.chat_search_active && response.hovered() {
                    hovered = Some((id, response.rect.height()));
                }
                if can_drag
                    && lifted.is_none()
                    && response.has_focus()
                    && !egui::Popup::is_any_open(ui.ctx())
                {
                    let target =
                        if keyboard::take_key(ui.ctx(), egui::Modifiers::ALT, egui::Key::ArrowUp) {
                            row.checked_sub(1)
                        } else if keyboard::take_key(
                            ui.ctx(),
                            egui::Modifiers::ALT,
                            egui::Key::ArrowDown,
                        ) {
                            Some(row + 1)
                        } else {
                            None
                        };
                    if let Some((slot, &target)) =
                        target.and_then(|slot| pin_order.get(slot).map(|id| (slot, id)))
                    {
                        move_pin = Some(AppCommand::MoveChatPin { chat: id, target });
                        self.keyboard.reveal(
                            ui,
                            rect.translate(egui::vec2(0., (slot as f32 - row as f32) * stride)),
                            nav,
                            slot,
                        );
                    }
                }
                if lifted.is_some() {
                    continue;
                }
                if response.clicked() && move_pin.is_none() && !pin_action_clicked {
                    open = Some(id);
                }
                response.context_menu(|ui| {
                    if ui
                        .button(if pinned {
                            tr("Unpin chat")
                        } else {
                            tr("Pin chat")
                        })
                        .clicked()
                    {
                        toggle = Some(id);
                        ui.close();
                    }
                    if row < recent_len && ui.button(tr("Remove from Recent")).clicked() {
                        recent_action = Some(AppCommand::RemoveRecentChat(id));
                        ui.close();
                    }
                });
            }
        };
        let chats_scroll = area
            .content_margin(egui::Margin {
                right: TRACK_SCROLL_GUTTER,
                ..egui::Margin::ZERO
            })
            .show(ui, draw);
        #[cfg(test)]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new("test-chat-scroll"),
                (
                    chats_scroll.id,
                    chats_scroll.inner_rect.with_max_x(
                        chats_scroll.inner_rect.right() - f32::from(TRACK_SCROLL_GUTTER),
                    ),
                ),
            );
            data.insert_temp(
                egui::Id::new("test-chat-content-size"),
                chats_scroll.content_size,
            );
        });
        design::middle_scroll(
            ui,
            chats_scroll.id,
            chats_scroll.inner_rect,
            chats_scroll.content_size.y,
        );
        if let Some(id) = toggle {
            self.toggle_chat_pin_action(id);
        }
        if let Some(command) = move_pin {
            self.execute(command);
        }
        if let Some(command) = recent_action {
            self.execute(command);
        }
        if let Some((chat, height)) = hovered {
            let (velocity, scrolling) =
                ui.input(|input| (input.pointer.velocity().y.abs(), input.is_scrolling()));
            let moved = ui.data_mut(|data| {
                let offset = data.get_temp_mut_or(
                    chats_scroll.id.with("warm-offset"),
                    chats_scroll.state.offset.y,
                );
                let moved = *offset != chats_scroll.state.offset.y;
                *offset = chats_scroll.state.offset.y;
                moved
            });
            self.note_chat_hover(chat, velocity * 0.1 > height / 3., scrolling || moved);
        }
        if let Some(id) = open {
            self.execute(if self.chat_search_active {
                AppCommand::OpenSearchPlaylist(id)
            } else {
                AppCommand::OpenPlaylist(id)
            });
            self.pane = WorkspacePane::Playlist;
            ui.ctx().request_repaint();
            self.set_chat_search_active(false);
            self.chat_query.clear();
            ui.ctx()
                .memory_mut(|m| m.surrender_focus(egui::Id::new("chat-search")));
        }
    }
}

fn chat_title(
    ui: &mut egui::Ui,
    title: &str,
    emoji: bool,
    size: f32,
    max_rows: usize,
) -> egui::Pos2 {
    let galley = chat_title_galley(ui, title, emoji, size, max_rows, ui.available_width());
    show_chat_title(ui, galley)
}
