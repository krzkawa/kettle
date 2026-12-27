use crate::app::{Model, dot};
use crate::backend::Command;
use crate::theme::{PAGE_MARGIN, RADIUS, palette, regular, strong};
use crate::widgets::{self, focus_ring};
use eframe::egui::{
    self, Align, Align2, CentralPanel, CornerRadius, Frame, Key, Label, Layout, Margin, Panel,
    Rect, RichText, Role, ScrollArea, Sense, TextEdit, Ui, WidgetInfo, vec2,
};
use kettle_core::session::{Persona, Presence};

#[derive(Default)]
pub struct View {
    pub open: Option<u64>,
    /// The open group and channel, used when `open` isn't set.
    pub group: Option<(u64, u64)>,
    draft: String,
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        model.need_groups();
        if model.friends.is_empty() && model.groups.is_empty() && model.requests.is_empty() {
            let (heading, body) = if model.online() {
                (
                    "No friends here yet",
                    "Add someone with their friend code on the Community page.",
                )
            } else {
                (
                    "Friends are offline",
                    "Connect to Steam to see who's around and chat.",
                )
            };
            widgets::empty(ui, heading, body);
            return;
        }
        let p = palette(ui);
        Panel::left("friends")
            .exact_size(292.0)
            .resizable(false)
            .frame(Frame::new().fill(p.surface))
            .show(ui, |ui| self.list(ui, model));
        CentralPanel::default()
            .frame(Frame::new().fill(p.surface))
            .show(ui, |ui| match (self.open, self.group) {
                (Some(friend), _) => self.chat(ui, model, friend),
                (None, Some((group, channel))) => self.group_chat(ui, model, group, channel),
                (None, None) => widgets::empty(ui, "Pick someone to talk to", ""),
            });
    }

    fn list(&mut self, ui: &mut Ui, model: &mut Model) {
        let mut friends: Vec<Persona> = model.friends.values().cloned().collect();
        friends.sort_by_key(|f| (f.presence, model.friend_name(f.steam_id).to_lowercase()));
        ScrollArea::vertical()
            .id_salt("friends list")
            .auto_shrink(false)
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(14, PAGE_MARGIN))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            widgets::title(ui, "Friends");
                        });
                        requests(ui, model);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (presence, heading) in [
                            (Presence::Playing, "In a game"),
                            (Presence::Online, "Online"),
                            (Presence::Away, "Away"),
                            (Presence::Offline, "Offline"),
                        ] {
                            let group: Vec<_> =
                                friends.iter().filter(|f| f.presence == presence).collect();
                            if group.is_empty() {
                                continue;
                            }
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                widgets::muted(ui, format!("{heading} ({})", group.len()));
                            });
                            for friend in group {
                                if self.row(ui, model, friend) {
                                    self.open = Some(friend.steam_id);
                                    self.group = None;
                                    self.draft.clear();
                                }
                            }
                        }
                        self.groups(ui, model);
                    });
            });
    }

    fn groups(&mut self, ui: &mut Ui, model: &Model) {
        if model.groups.is_empty() {
            return;
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            widgets::muted(ui, format!("Group chats ({})", model.groups.len()));
        });
        for group in &model.groups {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.add(Label::new(RichText::new(&group.name).font(strong(14.0))).truncate());
            });
            for (channel, name) in &group.channels {
                let selected = self.open.is_none() && self.group == Some((group.id, *channel));
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let button = egui::Button::selectable(selected, format!("# {name}"));
                    if ui.add(button.truncate()).clicked() {
                        self.group = Some((group.id, *channel));
                        self.open = None;
                        self.draft.clear();
                    }
                });
            }
        }
    }

    fn group_chat(&mut self, ui: &mut Ui, model: &mut Model, group: u64, channel: u64) {
        model.need_group_history(group, channel);
        let p = palette(ui);
        let me = model.my_id();
        let (name, about) = match model.groups.iter().find(|g| g.id == group) {
            Some(g) => {
                let room = g.channels.iter().find(|c| c.0 == channel);
                let room = room.map_or("", |c| c.1.as_str());
                (
                    g.name.clone(),
                    format!("# {room}, {} online", g.members_online),
                )
            }
            None => ("Group chat".into(), String::new()),
        };
        Panel::top("group header")
            .frame(Frame::new().inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                widgets::subtitle(ui, &name);
                widgets::muted(ui, about);
            });
        if let Some(text) = self.input(ui, model) {
            model.send(Command::SendToGroup {
                group,
                channel,
                text,
            });
        }
        CentralPanel::default()
            .frame(Frame::new().inner_margin(Margin::symmetric(24, 0)))
            .show(ui, |ui| {
                let messages = model.group_chats.get(&(group, channel));
                let messages = messages.map_or(&[][..], Vec::as_slice);
                if messages.is_empty() {
                    widgets::empty(ui, "No recent messages", "");
                    return;
                }
                ScrollArea::vertical()
                    .id_salt(("group", group, channel))
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut previous = None;
                        for message in messages {
                            if previous != Some(message.sender) {
                                ui.add_space(10.0);
                                let mine = Some(message.sender) == me;
                                let color = if mine { p.good } else { p.text };
                                let name = model.friend_name(message.sender);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(name).font(strong(13.5)).color(color));
                                    let when = RichText::new(widgets::ago(message.time));
                                    ui.label(when.font(regular(12.0)).color(p.muted));
                                });
                            }
                            ui.add(Label::new(&message.text).wrap().selectable(true));
                            previous = Some(message.sender);
                        }
                        ui.add_space(8.0);
                    });
            });
    }

    /// The box for writing a message. Returns the text once it's sent.
    fn input(&mut self, ui: &mut Ui, model: &Model) -> Option<String> {
        Panel::bottom("chat input")
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = model.online() && !self.draft.trim().is_empty();
                    let clicked = ui
                        .add_enabled_ui(ready, |ui| widgets::primary(ui, "Send"))
                        .inner
                        .clicked();
                    let hint = if model.online() {
                        "Write a message"
                    } else {
                        "You're offline"
                    };
                    let edit = ui.add(
                        TextEdit::singleline(&mut self.draft)
                            .hint_text(hint)
                            .char_limit(2000)
                            .margin(Margin::symmetric(12, 10))
                            .desired_width(ui.available_width()),
                    );
                    let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !ready || !(clicked || entered) {
                        return None;
                    }
                    edit.request_focus();
                    Some(std::mem::take(&mut self.draft).trim().to_owned())
                })
                .inner
            })
            .inner
    }

    fn row(&self, ui: &mut Ui, model: &mut Model, friend: &Persona) -> bool {
        let p = palette(ui);
        let name = match (model.nicknames.get(&friend.steam_id), &friend.name) {
            (Some(name), _) | (None, Some(name)) => name.clone(),
            (None, None) => "Loading…".into(),
        };
        let unread = model.unread.get(&friend.steam_id).copied().unwrap_or(0);
        let selected = self.open == Some(friend.steam_id);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &name));
        if !ui.is_rect_visible(rect) {
            return false;
        }
        if selected || response.hovered() {
            let fill = if selected {
                p.sunken
            } else {
                p.sunken.gamma_multiply(0.6)
            };
            ui.painter()
                .rect_filled(rect, CornerRadius::same(RADIUS), fill);
        }
        let center = rect.left_center() + vec2(28.0, 0.0);
        widgets::avatar(
            ui,
            &mut model.images,
            center,
            34.0,
            friend.steam_id,
            &name,
            friend.avatar.as_deref(),
        );
        ui.painter()
            .circle_filled(center + vec2(16.0, 14.0), 6.5, p.surface);
        dot(ui, center.x + 16.0, center.y + 14.0, friend.presence);

        let text_area = Rect::from_min_max(
            rect.min + vec2(56.0, 0.0),
            rect.max - vec2(if unread > 0 { 36.0 } else { 10.0 }, 0.0),
        );
        let painter = ui
            .painter()
            .with_clip_rect(text_area.intersect(ui.clip_rect()));
        let game = playing(friend, model);
        let offset = if game.is_some() { 9.0 } else { 0.0 };
        let color = if friend.presence == Presence::Offline {
            p.muted
        } else {
            p.text
        };
        let font = if unread > 0 {
            strong(14.5)
        } else {
            regular(14.5)
        };
        painter.text(
            text_area.left_center() - vec2(0.0, offset),
            Align2::LEFT_CENTER,
            &name,
            font,
            color,
        );
        if let Some(game) = game {
            painter.text(
                text_area.left_center() + vec2(0.0, offset),
                Align2::LEFT_CENTER,
                game,
                regular(12.5),
                p.muted,
            );
        }
        if unread > 0 {
            let badge = rect.right_center() - vec2(20.0, 0.0);
            ui.painter().circle_filled(badge, 10.0, p.flame);
            ui.painter().text(
                badge,
                Align2::CENTER_CENTER,
                unread.min(99),
                strong(12.0),
                p.on_flame,
            );
        }
        focus_ring(ui, &response, RADIUS);
        response.context_menu(|ui| {
            if ui.button("View profile").clicked() {
                let link = format!("https://steamcommunity.com/profiles/{}", friend.steam_id);
                model.send(Command::Open(link));
            }
            ui.menu_button("Remove friend", |ui| {
                ui.label(format!("Remove {name} from your friends?"));
                if ui.button("Remove").clicked() {
                    model.send(Command::RemoveFriend(friend.steam_id));
                }
            });
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn chat(&mut self, ui: &mut Ui, model: &mut Model, friend: u64) {
        model.need_history(friend);
        model.unread.remove(&friend);
        let p = palette(ui);
        let persona = model.friends.get(&friend).cloned().unwrap_or_default();

        Panel::top("chat header")
            .frame(Frame::new().inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                widgets::subtitle(ui, &model.friend_name(friend));
                let status = match playing(&persona, model) {
                    Some(game) => format!("Playing {game}"),
                    None => match persona.presence {
                        Presence::Playing => "In a game",
                        Presence::Online => "Online",
                        Presence::Away => "Away",
                        Presence::Offline => "Offline",
                    }
                    .into(),
                };
                widgets::muted(ui, status);
            });

        if let Some(text) = self.input(ui, model) {
            model.send(Command::Send { friend, text });
        }

        CentralPanel::default()
            .frame(Frame::new().inner_margin(Margin::symmetric(24, 0)))
            .show(ui, |ui| {
                let messages = model.chats.get(&friend).map_or(&[][..], Vec::as_slice);
                if messages.is_empty() {
                    widgets::empty(ui, "No recent messages", "Say hello.");
                    return;
                }
                ScrollArea::vertical()
                    .id_salt(("chat", friend))
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add_space(14.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        let mut previous: Option<(bool, u32)> = None;
                        for message in messages {
                            // A new speaker or a pause starts a new group.
                            let fresh = previous.is_none_or(|(mine, time)| {
                                mine != message.mine || message.time.saturating_sub(time) > 600
                            });
                            let side = if message.mine { Align::Max } else { Align::Min };
                            ui.with_layout(Layout::top_down(side), |ui| {
                                if fresh {
                                    ui.add_space(12.0);
                                    let time = widgets::ago(message.time);
                                    ui.label(
                                        RichText::new(time).font(regular(12.0)).color(p.muted),
                                    );
                                }
                                let (fill, text) = if message.mine {
                                    (p.rail_selected, p.rail_text)
                                } else {
                                    (p.raised, p.text)
                                };
                                Frame::new()
                                    .fill(fill)
                                    .corner_radius(10)
                                    .inner_margin(Margin::symmetric(13, 8))
                                    .show(ui, |ui| {
                                        ui.set_max_width((ui.available_width() * 0.7).min(520.0));
                                        ui.add(
                                            Label::new(RichText::new(&message.text).color(text))
                                                .wrap()
                                                .selectable(true),
                                        );
                                    });
                            });
                            previous = Some((message.mine, message.time));
                        }
                        ui.add_space(8.0);
                    });
            });
    }
}

fn playing(friend: &Persona, model: &Model) -> Option<String> {
    if friend.presence != Presence::Playing {
        return None;
    }
    friend.game.clone().or_else(|| {
        let known = model.games.get(&friend.game_id).map(|g| g.name.clone());
        known.or_else(|| model.store.get(&friend.game_id).map(|s| s.name.clone()))
    })
}

/// People asking to be friends.
fn requests(ui: &mut Ui, model: &mut Model) {
    for id in model.requests.clone() {
        let name = model.friend_name(id);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add(Label::new(format!("{name} wants to be friends")).wrap());
                ui.horizontal(|ui| {
                    let accepted = ui.button("Accept").clicked();
                    let declined = ui.button("Decline").clicked();
                    if accepted {
                        model.send(Command::AddFriend(id));
                    } else if declined {
                        model.send(Command::RemoveFriend(id));
                    }
                    if accepted || declined {
                        model.requests.retain(|r| *r != id);
                    }
                });
            });
        });
    }
}
