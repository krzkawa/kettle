//! A game in the library.

use crate::app::{DownloadState, Model, Page};
use crate::backend::Command;
use crate::pages::library::menu_items;
use crate::theme::{PAGE_MARGIN, RADIUS, palette, regular, strong};
use crate::widgets::{self, fact, muted, primary, secondary};
use eframe::egui::{
    Align, Color32, ComboBox, CornerRadius, Frame, Label, Layout, Margin, Mesh, RichText,
    ScrollArea, Sense, Shape, Stroke, TextEdit, Ui, pos2, vec2,
};
use kettle_core::{Os, format_bytes};

pub fn show(ui: &mut Ui, model: &mut Model, app: u32) {
    let shortcut = model.games.get(&app).is_some_and(|g| g.shortcut);
    if !model.games.contains_key(&app) {
        widgets::empty(ui, "This game isn't in your library", "");
        return;
    }
    if !shortcut {
        model.need_details(app);
        model.need_extras(app);
    }
    ScrollArea::vertical()
        .id_salt(("game", app))
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            hero(ui, model, app);
            let p = palette(ui);
            Frame::new()
                .fill(p.raised)
                .inner_margin(Margin::symmetric(PAGE_MARGIN, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    play_bar(ui, model, app);
                });
            Frame::new().inner_margin(PAGE_MARGIN).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                if shortcut {
                    muted(ui, "A program you added from outside Steam.");
                    return;
                }
                let width = ui.available_width();
                if width < 640.0 {
                    activity(ui, model, app);
                    ui.add_space(20.0);
                    side(ui, model, app);
                    return;
                }
                let right = (width * 0.36).clamp(250.0, 360.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 32.0;
                    ui.vertical(|ui| {
                        ui.set_width(width - right - 32.0);
                        activity(ui, model, app);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(right);
                        side(ui, model, app);
                    });
                });
            });
        });
}

/// Wide artwork with the name over a shadow, so it reads on any picture.
fn hero(ui: &mut Ui, model: &mut Model, app: u32) {
    let art = model
        .store
        .get(&app)
        .and_then(|s| s.hero.clone().or(s.header.clone()));
    let height = (ui.available_width() * 0.3).clamp(170.0, 340.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    widgets::art(ui, &mut model.images, rect, 0, app, "", art.as_deref());

    let mut shade = Mesh::default();
    let (clear, dark) = (Color32::TRANSPARENT, Color32::from_black_alpha(190));
    let top = rect.bottom() - height * 0.55;
    for (y, color) in [(top, clear), (rect.bottom(), dark)] {
        shade.colored_vertex(pos2(rect.left(), y), color);
        shade.colored_vertex(pos2(rect.right(), y), color);
    }
    shade.add_triangle(0, 1, 2);
    shade.add_triangle(1, 2, 3);
    ui.painter().add(Shape::mesh(shade));
    let name = ui.painter().layout(
        model.name_of(app),
        strong(34.0),
        Color32::WHITE,
        rect.width() - f32::from(PAGE_MARGIN) * 2.0,
    );
    let at = rect.left_bottom() + vec2(f32::from(PAGE_MARGIN), -18.0 - name.size().y);
    ui.painter().galley(at, name, Color32::WHITE);
}

fn play_bar(ui: &mut Ui, model: &mut Model, app: u32) {
    if let Some(download) = model.download(app).filter(|d| d.busy()) {
        let now = download.snapshot();
        let fraction = now.done as f32 / now.total.max(1) as f32;
        let text = super::downloads::describe(download);
        ui.horizontal(|ui| {
            if secondary(ui, "Pause").clicked() {
                model.send(Command::Pause(app));
            }
            ui.vertical(|ui| {
                ui.set_max_width(520.0);
                ui.add_space(4.0);
                widgets::progress_bar(ui, fraction, "Install progress");
                muted(ui, text);
            });
        });
        return;
    }
    if let Some(DownloadState::Failed(error)) = model.download(app).map(|d| &d.state) {
        let text = RichText::new(error).color(palette(ui).bad);
        ui.add(Label::new(text).wrap());
    }
    ui.horizontal(|ui| {
        action(ui, model, app);
        ui.add_space(14.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.menu_button("More", |ui| menu_items(ui, model, app));
            star(ui, model, app);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                facts(ui, model, app);
            });
        });
    });
}

fn action(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(game) = model.games.get(&app) else {
        return;
    };
    let installed = game.installed();
    if model.running.contains(&app) {
        ui.add_enabled_ui(false, |ui| secondary(ui, "Running"));
    } else if installed {
        let os = game.ours.as_ref().map_or(Os::current(), |o| o.os);
        if model.needs_update(app) {
            ui.add_enabled_ui(model.online(), |ui| {
                if primary(ui, "Update").clicked() {
                    model.send(Command::Install { app, os });
                }
            });
        } else if primary(ui, "Play").clicked() {
            let option = super::properties::launch_option(ui.ctx(), app);
            model.send(Command::Play { app, option });
        }
    } else {
        install_button(ui, model, app);
    }
}

fn install_button(ui: &mut Ui, model: &mut Model, app: u32) {
    let partial = model.games.get(&app).and_then(|g| g.ours.as_ref());
    let previous = partial.map(|o| o.os);
    let disabled = |ui: &mut Ui, why: &str| {
        ui.add_enabled_ui(false, |ui| secondary(ui, "Install"));
        muted(ui, why);
    };
    if !model.online() {
        return disabled(ui, "Connect to Steam to install");
    }
    let Some(info) = model.details.get(&app) else {
        return disabled(ui, "Checking what's available…");
    };
    let platforms = info.platforms(&model.settings.language);
    let Some(default) = previous.or(model.default_os(app)) else {
        return disabled(ui, "Nothing to download");
    };
    // The choice lives with the button, for as long as the app is open.
    let key = ui.scope_id().with(("version", app));
    let mut os = ui.data(|d| d.get_temp(key)).unwrap_or(default);
    let label = if previous.is_some() {
        "Resume"
    } else {
        "Install"
    };
    if primary(ui, label).clicked() {
        model.send(Command::Install { app, os });
    }
    if platforms.len() > 1 && previous.is_none() {
        ComboBox::from_id_salt("version")
            .selected_text(os.to_string())
            .width(96.0)
            .show_ui(ui, |ui| {
                for choice in platforms {
                    ui.selectable_value(&mut os, choice, choice.to_string());
                }
            });
        ui.data_mut(|d| d.insert_temp(key, os));
    }
    if os != Os::current() {
        let runner = model.settings.runner_for(app);
        let note = if os == Os::Windows && !runner.is_empty() {
            format!("Runs with {runner}")
        } else if os == Os::Windows {
            "Windows only. Needs a compatibility command".into()
        } else {
            format!("Won't run on {}", Os::current())
        };
        muted(ui, note);
    }
}

fn star(ui: &mut Ui, model: &mut Model, app: u32) {
    let p = palette(ui);
    let favourite = model.settings.favourites.contains(&app);
    let (rect, response) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::selected(
            eframe::egui::Role::CheckBox,
            true,
            favourite,
            "Favourite",
        )
    });
    let points: Vec<_> = (0..10)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 5.0 - 0.5);
            let radius = if i % 2 == 0 { 10.0 } else { 4.4 };
            rect.center() + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    if favourite {
        // Filled as a fan, since a star isn't convex.
        let mut mesh = Mesh::default();
        mesh.colored_vertex(rect.center(), p.flame);
        for point in &points {
            mesh.colored_vertex(*point, p.flame);
        }
        for i in 0..10 {
            mesh.add_triangle(0, i + 1, (i + 1) % 10 + 1);
        }
        ui.painter().add(Shape::mesh(mesh));
    } else {
        let color = if response.hovered() { p.text } else { p.muted };
        ui.painter()
            .add(Shape::closed_line(points, Stroke::new(1.5, color)));
    }
    widgets::focus_ring(ui, &response, RADIUS);
    let hint = if favourite {
        "Remove from favourites"
    } else {
        "Add to favourites"
    };
    if response.on_hover_text(hint).clicked() {
        if !model.settings.favourites.remove(&app) {
            model.settings.favourites.insert(app);
        }
        model.save_settings();
    }
}

fn facts(ui: &mut Ui, model: &Model, app: u32) {
    let Some(game) = model.games.get(&app) else {
        return;
    };
    if game.last_played > 0 {
        fact(ui, "Last played", &widgets::ago(game.last_played));
    }
    if game.owned {
        fact(ui, "Playtime", &widgets::playtime(game.minutes_played));
    }
    if let Some((unlocked, total)) = model.achievements.get(&app) {
        fact(ui, "Achievements", &format!("{unlocked} of {total}"));
    }
    let size = match (&game.ours, &game.steam) {
        (Some(ours), _) if ours.complete => Some(ours.size),
        (_, Some(steam)) => Some(steam.size),
        _ => model.details.get(&app).and_then(|info| {
            let os = model.default_os(app)?;
            let branch = model.settings.branch(app);
            Some(info.size_on(os, &model.settings.language, branch))
        }),
    };
    if let Some(size) = size.filter(|s| *s > 0) {
        let label = if game.installed() { "On disk" } else { "Needs" };
        fact(ui, label, &format_bytes(size));
    }
}

fn activity(ui: &mut Ui, model: &mut Model, app: u32) {
    ui.spacing_mut().item_spacing.x = 10.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        if ui.link("Store page").clicked() {
            model.go(Page::Product(app));
        }
        for (label, link) in [
            (
                "Community hub",
                format!("https://steamcommunity.com/app/{app}"),
            ),
            (
                "Discussions",
                format!("https://steamcommunity.com/app/{app}/discussions/"),
            ),
            (
                "Guides",
                format!("https://steamcommunity.com/app/{app}/guides/"),
            ),
            (
                "Support",
                format!("https://help.steampowered.com/wizard/HelpWithGame/?appid={app}"),
            ),
        ] {
            if ui
                .link(label)
                .on_hover_text("Opens in your browser")
                .clicked()
            {
                model.send(Command::Open(link));
            }
        }
    });
    if let Some(item) = model.store.get(&app).filter(|i| !i.summary.is_empty()) {
        ui.add_space(10.0);
        ui.add(Label::new(RichText::new(&item.summary).font(regular(15.0))).wrap());
    }
    ui.add_space(18.0);
    news(ui, model, app);
    workshop(ui, model, app);
}

pub fn news(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(items) = model.news.get(&app).filter(|n| !n.is_empty()) else {
        return;
    };
    widgets::subtitle(ui, "News and updates");
    let p = palette(ui);
    let mut open = None;
    for item in items.iter().take(5) {
        let response = Frame::new()
            .fill(p.raised)
            .stroke(Stroke::new(1.0, p.line))
            .corner_radius(CornerRadius::same(RADIUS))
            .inner_margin(Margin::symmetric(14, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(Label::new(RichText::new(&item.title).font(strong(14.5))).wrap());
                let when = widgets::ago(item.date);
                ui.label(RichText::new(when).font(regular(12.5)).color(p.muted));
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(eframe::egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Link, true, &item.title)
        });
        if response.clicked() {
            open = Some(item.url.clone());
        }
    }
    if let Some(url) = open {
        model.send(Command::Open(url));
    }
    ui.add_space(18.0);
}

fn workshop(ui: &mut Ui, model: &mut Model, app: u32) {
    if !model.online() {
        return;
    }
    let key = ui.scope_id().with(("workshop", app));
    if !ui.data(|d| d.get_temp(key).unwrap_or(false)) {
        if secondary(ui, "Browse the Workshop").clicked() {
            ui.data_mut(|d| d.insert_temp(key, true));
        }
        return;
    }
    model.need_workshop(app);
    ui.horizontal(|ui| {
        widgets::subtitle(ui, "Workshop");
        let key = key.with("search");
        let mut search: String = ui.data(|d| d.get_temp(key)).unwrap_or_default();
        let edit = ui.add(
            TextEdit::singleline(&mut search)
                .hint_text("Search")
                .desired_width(180.0),
        );
        if edit.lost_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter)) {
            let search = search.trim().to_owned();
            model.send(Command::Workshop { app, search });
        }
        ui.data_mut(|d| d.insert_temp(key, search));
    });
    let Some(found) = model.workshop.get(&app) else {
        muted(ui, "Loading…");
        return;
    };
    let mine: Vec<u64> = found.subscribed.iter().map(|i| i.id).collect();
    let mut items = found.subscribed.clone();
    items.extend(
        found
            .popular
            .iter()
            .filter(|i| !mine.contains(&i.id))
            .cloned(),
    );
    if items.is_empty() {
        muted(ui, "Nothing here.");
        return;
    }
    muted(
        ui,
        "Subscriptions are saved to your account. The official client downloads the items.",
    );
    for item in items.iter().take(40) {
        ui.horizontal(|ui| {
            let (art, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            let url = item.preview.as_deref();
            widgets::art(ui, &mut model.images, art, RADIUS, item.id as u32, "", url);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let subscribed = mine.contains(&item.id);
                let label = if subscribed {
                    "Unsubscribe"
                } else {
                    "Subscribe"
                };
                if secondary(ui, label).clicked() {
                    model.send(Command::WorkshopSubscribe {
                        app,
                        item: item.id,
                        subscribe: !subscribed,
                    });
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(6.0);
                    ui.add(Label::new(RichText::new(&item.title).font(strong(14.0))).truncate());
                    let text = RichText::new(&item.summary).color(palette(ui).muted);
                    ui.add(Label::new(text.font(regular(12.5))).truncate());
                    let count = format!("{} subscribers", item.subscribers);
                    ui.label(RichText::new(count).font(regular(12.5)));
                });
            });
        });
    }
}

fn side(ui: &mut Ui, model: &mut Model, app: u32) {
    ui.spacing_mut().item_spacing.x = 10.0;
    if let Some(count) = model.players.get(&app).filter(|c| **c > 0) {
        fact(ui, "Playing right now", &widgets::grouped(*count));
        ui.add_space(8.0);
    }
    friends(ui, model, app);
    achievements(ui, model, app);
    cloud(ui, model, app);
    dlc(ui, model, app);
}

fn friends(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(who) = model.who_plays.get(&app) else {
        return;
    };
    let mut people: Vec<(u64, String)> = who
        .playing
        .iter()
        .map(|id| (*id, "Playing now".to_owned()))
        .collect();
    for (id, minutes) in &who.recent {
        people.push((*id, format!("{} recently", widgets::playtime(*minutes))));
    }
    for (id, minutes) in &who.ever {
        people.push((*id, format!("{} in total", widgets::playtime(*minutes))));
    }
    let mut seen = Vec::new();
    people.retain(|(id, _)| {
        let new = !seen.contains(id) && model.friends.contains_key(id);
        seen.push(*id);
        new
    });
    if people.is_empty() {
        return;
    }
    widgets::subtitle(ui, "Friends who play");
    for (id, note) in people.iter().take(6) {
        let name = model.friend_name(*id);
        let avatar = model.person(*id).and_then(|p| p.avatar.clone());
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            let images = &mut model.images;
            widgets::avatar(
                ui,
                images,
                rect.center(),
                34.0,
                *id,
                &name,
                avatar.as_deref(),
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(Label::new(&name).truncate());
                let color = palette(ui).muted;
                ui.label(RichText::new(note).font(regular(12.5)).color(color));
            });
        });
    }
    ui.add_space(18.0);
}

fn achievements(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(list) = model.achievement_lists.get(&app).filter(|l| !l.is_empty()) else {
        return;
    };
    let list = list.clone();
    let unlocked = list.iter().filter(|a| a.unlocked).count();
    widgets::subtitle(ui, "Achievements");
    muted(ui, format!("{unlocked} of {} unlocked", list.len()));
    let fraction = unlocked as f32 / list.len() as f32;
    widgets::progress_bar(ui, fraction, "Achievements unlocked");
    ui.add_space(4.0);
    let key = ui.scope_id().with(("all achievements", app));
    let all = ui.data(|d| d.get_temp(key).unwrap_or(false));
    for item in list.iter().take(if all { usize::MAX } else { 6 }) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
            let id = item
                .name
                .bytes()
                .fold(7, |h: u32, b| h.wrapping_mul(31) + u32::from(b));
            widgets::art(ui, &mut model.images, rect, 4, id, "", item.icon.as_deref());
            if !item.unlocked {
                let veil = palette(ui).surface.gamma_multiply(0.55);
                ui.painter().rect_filled(rect, 4, veil);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let p = palette(ui);
                let color = if item.unlocked { p.text } else { p.muted };
                let name = RichText::new(&item.name).font(strong(13.5)).color(color);
                ui.add(Label::new(name).truncate());
                let text = RichText::new(&item.description).font(regular(12.5));
                ui.add(Label::new(text.color(p.muted)).truncate())
                    .on_hover_text(format!(
                        "{} ({}% of players)",
                        item.description, item.rarity
                    ));
            });
        });
    }
    if list.len() > 6 {
        let label = if all { "Show fewer" } else { "Show all" };
        if ui.link(label).clicked() {
            ui.data_mut(|d| d.insert_temp(key, !all));
        }
    }
    ui.add_space(18.0);
}

fn cloud(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(files) = model.cloud.get(&app).filter(|f| !f.is_empty()) else {
        return;
    };
    let size: u64 = files.iter().map(|f| u64::from(f.size)).sum();
    let newest = files.iter().map(|f| f.time).max().unwrap_or_default();
    widgets::subtitle(ui, "Cloud saves");
    let count = files.len();
    let s = if count == 1 { "" } else { "s" };
    muted(ui, format!("{count} file{s}, {}", format_bytes(size)));
    if newest > 0 {
        muted(
            ui,
            format!(
                "Last changed {}",
                widgets::ago(newest as u32).to_lowercase()
            ),
        );
    }
    if secondary(ui, "Save a copy")
        .on_hover_text(
            "Puts copies in your Documents folder. Your cloud and game saves aren't changed.",
        )
        .clicked()
    {
        model.send(Command::CopyCloudFiles(app));
    }
    ui.add_space(18.0);
}

pub fn dlc(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(info) = model.details.get(&app).filter(|i| !i.dlc.is_empty()) else {
        return;
    };
    let shown: Vec<u32> = info.dlc.iter().copied().take(12).collect();
    let total = info.dlc.len();
    model.need_items(&shown);
    widgets::subtitle(ui, &format!("DLC ({total})"));
    for id in shown {
        let Some(item) = model.store.get(&id) else {
            continue;
        };
        let (name, price) = (item.name.clone(), item.price.clone());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                muted(ui, price.unwrap_or_default());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let label = Label::new(name).truncate().sense(Sense::click());
                    if ui
                        .add(label)
                        .on_hover_cursor(eframe::egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        model.go(Page::Product(id));
                    }
                });
            });
        });
    }
    ui.add_space(18.0);
}
