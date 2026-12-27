//! The player's own page, and ways into the community on the web.

use crate::app::{Model, Page, scroll_page};
use crate::backend::Command;
use crate::theme::{palette, regular, strong};
use crate::widgets::{self, fact, muted, secondary};
use eframe::egui::{Label, RichText, Sense, TextEdit, Ui, vec2};
use kettle_core::community::parse_friend_code;

#[derive(Default)]
pub struct View {
    code: String,
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        let Some(me) = model.my_id() else {
            widgets::empty(
                ui,
                "Your profile needs a connection",
                "Sign in or go online to see it.",
            );
            return;
        };
        scroll_page(ui, "profile", |ui| {
            ui.set_max_width(860.0);
            let name = model.friend_name(me);
            let avatar = model.person(me).and_then(|p| p.avatar.clone());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                let images = &mut model.images;
                widgets::avatar(
                    ui,
                    images,
                    rect.center(),
                    84.0,
                    me,
                    &name,
                    avatar.as_deref(),
                );
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new(&name).font(strong(28.0)));
                    // The low half of a SteamID is what people share.
                    muted(ui, format!("Friend code {}", me as u32));
                });
            });
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                let owned = model.games.values().filter(|g| g.owned);
                let (count, minutes) =
                    owned.fold((0, 0), |(n, m), g| (n + 1, m + u64::from(g.minutes_played)));
                fact(ui, "Games", &widgets::grouped(count));
                fact(ui, "Hours played", &widgets::grouped((minutes / 60) as u32));
                fact(ui, "Friends", &widgets::grouped(model.friends.len() as u32));
            });
            ui.add_space(14.0);
            recent(ui, model);

            widgets::subtitle(ui, "Add a friend");
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.code)
                        .hint_text("Friend code or SteamID")
                        .desired_width(230.0),
                );
                let id = parse_friend_code(&self.code).filter(|id| *id != me);
                ui.add_enabled_ui(id.is_some(), |ui| {
                    if let Some(id) = id
                        && secondary(ui, "Send request").clicked()
                    {
                        model.send(Command::AddFriend(id));
                        self.code.clear();
                    }
                });
            });

            ui.add_space(20.0);
            widgets::subtitle(ui, "On the web");
            muted(ui, "These open in your browser.");
            ui.horizontal_wrapped(|ui| {
                let mine = format!("https://steamcommunity.com/profiles/{me}");
                for (label, link) in [
                    ("Profile", mine.clone()),
                    ("Inventory", format!("{mine}/inventory/")),
                    ("Badges", format!("{mine}/badges/")),
                    ("Screenshots", format!("{mine}/screenshots/")),
                    ("Market", "https://steamcommunity.com/market/".into()),
                    (
                        "Points shop",
                        "https://store.steampowered.com/points/".into(),
                    ),
                    (
                        "Account details",
                        "https://store.steampowered.com/account/".into(),
                    ),
                ] {
                    if secondary(ui, label).clicked() {
                        model.send(Command::Open(link));
                    }
                }
            });
        });
    }
}

fn recent(ui: &mut Ui, model: &mut Model) {
    let mut games: Vec<_> = model
        .games
        .values()
        .filter(|g| g.last_played > 0)
        .map(|g| (g.last_played, g.id, g.name.clone(), g.minutes_played))
        .collect();
    if games.is_empty() {
        return;
    }
    games.sort_by(|a, b| b.cmp(a));
    widgets::subtitle(ui, "Recently played");
    for (time, id, name, minutes) in games.into_iter().take(5) {
        ui.horizontal(|ui| {
            let url = model.store.get(&id).and_then(|s| s.header.clone());
            let size = vec2(120.0, 56.0);
            let images = &mut model.images;
            if widgets::art_button(ui, images, size, id, &name, url.as_deref()).clicked() {
                model.go(Page::Game(id));
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(&name).font(strong(14.5))).truncate());
                let text = format!("{}, {}", widgets::playtime(minutes), widgets::ago(time));
                let color = palette(ui).muted;
                ui.label(RichText::new(text).font(regular(13.0)).color(color));
            });
        });
    }
    ui.add_space(20.0);
}
