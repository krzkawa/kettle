use crate::app::{DownloadState, Game, Model, Page, scroll_page};
use crate::backend::{Command, Connection};
use crate::theme::{RADIUS, palette, regular, strong};
use crate::widgets::{self, focus_ring};
use eframe::egui::{
    self, Align, Align2, ComboBox, CornerRadius, Frame, Key, Label, Layout, Margin, Modifiers,
    Rect, Response, RichText, Role, ScrollArea, Sense, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct View {
    search: String,
    installed_only: bool,
    show_hidden: bool,
    sort: Sort,
    collapsed: BTreeSet<String>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Sort {
    #[default]
    Name,
    Recent,
    MostPlayed,
}

impl Sort {
    const ALL: [Sort; 3] = [Sort::Name, Sort::Recent, Sort::MostPlayed];

    fn label(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Recent => "Last played",
            Sort::MostPlayed => "Most played",
        }
    }
}

/// Height of a line in the game list.
const ROW: f32 = 26.0;

/// Games matching the search, in order.
fn select<'a>(
    games: impl Iterator<Item = &'a Game>,
    search: &str,
    installed_only: bool,
    sort: Sort,
) -> Vec<&'a Game> {
    let search = search.to_lowercase();
    let words: Vec<&str> = search.split_whitespace().collect();
    let mut found: Vec<_> = games
        .filter(|g| !installed_only || g.installed())
        .map(|g| (g.name.to_lowercase(), g))
        .filter(|(name, _)| words.iter().all(|w| name.contains(w)))
        .collect();
    found.sort_by(|(a_name, a), (b_name, b)| {
        match sort {
            Sort::Name => std::cmp::Ordering::Equal,
            Sort::Recent => b.last_played.cmp(&a.last_played),
            Sort::MostPlayed => b.minutes_played.cmp(&a.minutes_played),
        }
        .then_with(|| a_name.cmp(b_name))
    });
    found.into_iter().map(|(_, g)| g).collect()
}

enum Row {
    Heading { name: String, count: usize },
    Game(u32),
}

impl View {
    /// The games to show, leaving out hidden ones unless they're asked for.
    fn shown(&self, model: &Model) -> Vec<u32> {
        let hidden = &model.settings.hidden;
        let games = model
            .games
            .values()
            .filter(|g| hidden.contains(&g.id) == self.show_hidden);
        select(games, &self.search, self.installed_only, self.sort)
            .iter()
            .map(|g| g.id)
            .collect()
    }

    pub fn sidebar(&mut self, ui: &mut Ui, model: &mut Model) {
        Frame::new()
            .inner_margin(Margin {
                left: 12,
                right: 12,
                top: 14,
                bottom: 8,
            })
            .show(ui, |ui| {
                let search = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search your games")
                        .margin(Margin::symmetric(10, 7))
                        .desired_width(ui.available_width()),
                );
                if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                    search.request_focus();
                }
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("sort")
                        .selected_text(self.sort.label())
                        .width(124.0)
                        .show_ui(ui, |ui| {
                            for sort in Sort::ALL {
                                ui.selectable_value(&mut self.sort, sort, sort.label());
                            }
                        });
                    ui.menu_button("Filter", |ui| {
                        ui.checkbox(&mut self.installed_only, "Installed only");
                        ui.checkbox(&mut self.show_hidden, "Hidden games");
                    });
                });
            });

        let shown = self.shown(model);
        let settings = &model.settings;
        let mut groups: Vec<(String, Vec<u32>)> = Vec::new();
        let pick = |set: &BTreeSet<u32>| -> Vec<u32> {
            shown
                .iter()
                .copied()
                .filter(|id| set.contains(id))
                .collect()
        };
        groups.push(("Favourites".into(), pick(&settings.favourites)));
        for (name, games) in &settings.collections {
            groups.push((name.clone(), pick(games)));
        }
        groups.retain(|g| !g.1.is_empty());
        let everything = if self.show_hidden {
            "Hidden"
        } else {
            "All games"
        };
        groups.push((everything.into(), shown));

        let mut rows = Vec::new();
        for (name, games) in groups {
            let open = !self.collapsed.contains(&name);
            rows.push(Row::Heading {
                name,
                count: games.len(),
            });
            if open {
                rows.extend(games.into_iter().map(Row::Game));
            }
        }
        ui.spacing_mut().item_spacing.y = 1.0;
        ScrollArea::vertical()
            .id_salt("game list")
            .auto_shrink(false)
            .show_rows(ui, ROW, rows.len(), |ui, range| {
                for row in &rows[range] {
                    match row {
                        Row::Heading { name, count } => {
                            let open = !self.collapsed.contains(name);
                            if heading(ui, name, *count, open) && !self.collapsed.remove(name) {
                                self.collapsed.insert(name.clone());
                            }
                        }
                        Row::Game(id) => game_row(ui, model, *id),
                    }
                }
            });
    }

    pub fn home(&mut self, ui: &mut Ui, model: &mut Model) {
        let shown = self.shown(model);
        if shown.is_empty() {
            self.explain_empty(ui, model);
            return;
        }
        scroll_page(ui, "library home", |ui| {
            let recent: Vec<u32> = select(model.games.values(), "", false, Sort::Recent)
                .iter()
                .filter(|g| g.last_played > 0 && !model.settings.hidden.contains(&g.id))
                .take(6)
                .map(|g| g.id)
                .collect();
            if self.search.is_empty() && !recent.is_empty() {
                widgets::subtitle(ui, "Jump back in");
                shelf(ui, model, &recent);
                ui.add_space(18.0);
            }
            let heading = if self.search.is_empty() {
                format!("All games ({})", shown.len())
            } else {
                format!("Matches ({})", shown.len())
            };
            ui.horizontal(|ui| {
                widgets::subtitle(ui, &heading);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Listed backwards because this row fills from the right.
                    let sizes = [(190, "Large"), (138, "Medium"), (104, "Small")];
                    for (width, label) in sizes {
                        let current = model.settings.cover_width == width;
                        if ui.selectable_label(current, label).clicked() && !current {
                            model.settings.cover_width = width;
                            model.save_settings();
                        }
                    }
                });
            });
            covers(ui, model, &shown);
        });
    }

    fn explain_empty(&self, ui: &mut Ui, model: &Model) {
        let connecting = matches!(model.connection, Connection::Connecting);
        let (heading, body) = if !self.search.trim().is_empty() {
            ("No matches", "No game in your library has that name.")
        } else if self.show_hidden {
            ("Nothing hidden", "Right-click a game to hide it.")
        } else if self.installed_only && !model.games.is_empty() {
            (
                "Nothing installed yet",
                "Open a game from your library and choose Install.",
            )
        } else if connecting || (model.online() && !model.games_loaded) {
            ("Loading your games…", "")
        } else if model.online() {
            (
                "Your library is empty",
                "Find something in the store. Free games can be added right here.",
            )
        } else {
            (
                "No games to show",
                "Sign in to see the games on your Steam account.",
            )
        };
        widgets::empty(ui, heading, body);
    }
}

fn heading(ui: &mut Ui, name: &str, count: usize, open: bool) -> bool {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, name));
    let color = if response.hovered() { p.text } else { p.muted };
    let c = rect.left_center() + vec2(18.0, 0.0);
    let arrow = if open {
        [
            c + vec2(-4.0, -2.0),
            c + vec2(0.0, 2.5),
            c + vec2(4.0, -2.0),
        ]
    } else {
        [
            c + vec2(-2.0, -4.0),
            c + vec2(2.5, 0.0),
            c + vec2(-2.0, 4.0),
        ]
    };
    ui.painter()
        .line(arrow.into(), egui::Stroke::new(1.6, color));
    ui.painter().text(
        c + vec2(14.0, 0.0),
        Align2::LEFT_CENTER,
        format!("{name} ({count})"),
        strong(13.0),
        color,
    );
    focus_ring(ui, &response, RADIUS);
    response.clicked()
}

fn game_row(ui: &mut Ui, model: &mut Model, id: u32) {
    let p = palette(ui);
    let Some(game) = model.games.get(&id) else {
        return;
    };
    let name = game.name.clone();
    let busy = model.download(id).is_some_and(|d| d.busy());
    let color = if model.running.contains(&id) || busy || model.needs_update(id) {
        p.good
    } else if game.installed() {
        p.text
    } else {
        p.muted
    };
    let selected = model.page == Page::Game(id);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &name));
    let inner = rect.shrink2(vec2(8.0, 0.0));
    if selected {
        ui.painter()
            .rect_filled(inner, CornerRadius::same(RADIUS), p.rail_selected);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(inner, CornerRadius::same(RADIUS), p.line);
    }
    let icon = Rect::from_center_size(rect.left_center() + vec2(36.0, 0.0), vec2(19.0, 19.0));
    let url = model.store.get(&id).and_then(|s| s.cover.clone());
    widgets::art(ui, &mut model.images, icon, 4, id, "", url.as_deref());
    let text = Rect::from_min_max(pos2(icon.right() + 9.0, rect.top()), inner.right_bottom());
    ui.painter()
        .with_clip_rect(text.shrink2(vec2(6.0, 0.0)).intersect(ui.clip_rect()))
        .text(
            text.left_center() + vec2(6.0, 0.0),
            Align2::LEFT_CENTER,
            name,
            regular(13.5),
            if selected { p.rail_text } else { color },
        );
    focus_ring(ui, &response, RADIUS);
    menu(&response, model, id);
    if response.clicked() {
        model.go(Page::Game(id));
    }
}

/// Wide cards for the games played most recently.
fn shelf(ui: &mut Ui, model: &mut Model, games: &[u32]) {
    const GAP: f32 = 14.0;
    let width = ui.available_width();
    let columns = ((width + GAP) / (250.0 + GAP)).floor().clamp(1.0, 4.0);
    let card = (width - GAP * (columns - 1.0)) / columns;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for id in games.iter().take(columns as usize) {
            ui.vertical(|ui| {
                ui.set_width(card);
                ui.spacing_mut().item_spacing.y = 2.0;
                let name = model.name_of(*id);
                let url = model.store.get(id).and_then(|s| s.header.clone());
                let size = vec2(card, card * 215.0 / 460.0);
                let response =
                    widgets::art_button(ui, &mut model.images, size, *id, &name, url.as_deref());
                menu(&response, model, *id);
                if response.clicked() {
                    model.go(Page::Game(*id));
                }
                ui.add_space(4.0);
                ui.add(Label::new(RichText::new(&name).font(strong(14.0))).truncate());
                if let Some(game) = model.games.get(id) {
                    let when = widgets::ago(game.last_played);
                    let total = widgets::playtime(game.minutes_played);
                    let text = RichText::new(format!("{when}, {total} in total"));
                    let text = text.font(regular(12.5)).color(palette(ui).muted);
                    ui.add(Label::new(text).truncate());
                }
            });
        }
    });
}

fn covers(ui: &mut Ui, model: &mut Model, games: &[u32]) {
    const GAP: f32 = 16.0;
    let width = ui.available_width();
    let columns = ((width + GAP) / (model.settings.cover_width as f32 + GAP))
        .floor()
        .max(2.0);
    let cover = (width - GAP * (columns - 1.0)) / columns;
    let size = vec2(cover, cover * 1.5);
    let height = size.y + 44.0;
    for row in games.chunks(columns as usize) {
        // Skip the work for rows that are scrolled out of view.
        let area = Rect::from_min_size(ui.cursor().min, vec2(width, height));
        if !ui.is_rect_visible(area) {
            ui.allocate_space(area.size());
            continue;
        }
        ui.horizontal_top(|ui| {
            ui.set_height(height);
            ui.spacing_mut().item_spacing.x = GAP;
            for id in row {
                ui.vertical(|ui| {
                    ui.set_width(cover);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let name = model.name_of(*id);
                    let url = model.store.get(id).and_then(|s| s.cover.clone());
                    let response = widgets::art_button(
                        ui,
                        &mut model.images,
                        size,
                        *id,
                        &name,
                        url.as_deref(),
                    );
                    menu(&response, model, *id);
                    if response.clicked() {
                        model.go(Page::Game(*id));
                    }
                    ui.add_space(5.0);
                    ui.add(Label::new(RichText::new(&name).font(regular(13.0))).truncate());
                    let p = palette(ui);
                    let (text, highlight) = status(*id, model);
                    let color = if highlight { p.good } else { p.muted };
                    ui.label(RichText::new(text).font(regular(12.0)).color(color));
                });
            }
        });
    }
}

fn status(id: u32, model: &Model) -> (String, bool) {
    let Some(game) = model.games.get(&id) else {
        return (String::new(), false);
    };
    if model.running.contains(&id) {
        return ("Running".into(), true);
    }
    if let Some(download) = model.download(id).filter(|d| d.busy()) {
        let percent = (download.fraction() * 100.0) as u32;
        return (format!("Installing, {percent}%"), true);
    }
    if model.needs_update(id) {
        return ("Update available".into(), true);
    }
    if game.installed() {
        return ("Installed".into(), true);
    }
    if model
        .download(id)
        .is_some_and(|d| d.state == DownloadState::Paused)
    {
        return ("Paused".into(), false);
    }
    (widgets::playtime(game.minutes_played), false)
}

/// The right-click menu for a game, the same wherever it appears.
pub fn menu(response: &Response, model: &mut Model, id: u32) {
    response.context_menu(|ui| menu_items(ui, model, id));
}

pub fn menu_items(ui: &mut Ui, model: &mut Model, id: u32) {
    ui.set_min_width(190.0);
    let Some(game) = model.games.get(&id) else {
        return;
    };
    let (installed, shortcut) = (game.installed(), game.shortcut);
    if installed && !model.running.contains(&id) && ui.button("Play").clicked() {
        model.send(Command::Play(id));
    }
    if !installed && ui.button("Install…").clicked() {
        model.go(Page::Game(id));
    }
    let mut changed = false;
    let favourite = model.settings.favourites.contains(&id);
    let label = if favourite {
        "Remove from favourites"
    } else {
        "Add to favourites"
    };
    if ui.button(label).clicked() {
        toggle(&mut model.settings.favourites, id);
        changed = true;
    }
    ui.menu_button("Collections", |ui| {
        ui.set_min_width(200.0);
        for games in model.settings.collections.iter_mut() {
            let mut member = games.1.contains(&id);
            if ui.checkbox(&mut member, games.0.as_str()).changed() {
                toggle(games.1, id);
                changed = true;
            }
        }
        let edit = ui.add(
            TextEdit::singleline(&mut model.new_collection)
                .hint_text("New collection")
                .char_limit(40)
                .desired_width(180.0),
        );
        let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let name = model.new_collection.trim().to_owned();
        if !name.is_empty() && (ui.button("Create").clicked() || entered) {
            let games = model.settings.collections.entry(name).or_default();
            games.insert(id);
            model.new_collection.clear();
            changed = true;
        }
    });
    let hidden = model.settings.hidden.contains(&id);
    let label = if hidden { "Show in library" } else { "Hide" };
    if ui.button(label).clicked() {
        toggle(&mut model.settings.hidden, id);
        changed = true;
    }
    if changed {
        // Collections with nothing left in them go away.
        model.settings.collections.retain(|_, g| !g.is_empty());
        model.save_settings();
    }
    if !shortcut && ui.button("Store page").clicked() {
        model.go(Page::Product(id));
    }
    ui.separator();
    if ui.button("Properties…").clicked() {
        model.properties = Some(id);
    }
}

fn toggle(set: &mut BTreeSet<u32>, id: u32) {
    if !set.remove(&id) {
        set.insert(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_and_sorts() {
        let game = |id, name: &str, minutes_played, last_played| Game {
            id,
            name: name.into(),
            minutes_played,
            last_played,
            ..Game::default()
        };
        let games = [
            game(1, "beta Quest", 10, 5),
            game(2, "Alpha", 30, 1),
            game(3, "Quest of Beta", 20, 9),
        ];
        let ids = |search, sort| {
            select(games.iter(), search, false, sort)
                .iter()
                .map(|g| g.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("", Sort::Name), [2, 1, 3]);
        assert_eq!(ids("QUEST beta", Sort::Recent), [3, 1]);
        assert_eq!(ids("", Sort::MostPlayed), [2, 3, 1]);
        assert!(select(games.iter(), "", true, Sort::Name).is_empty());
    }
}
