use crate::app::{Game, Model, Page};
use crate::backend::Connection;
use crate::theme::{PAGE_MARGIN, palette, regular};
use crate::widgets;
use eframe::egui::{
    Align, ComboBox, Frame, Key, Label, Layout, Margin, Modifiers, RichText, ScrollArea, TextEdit,
    Ui, vec2,
};

#[derive(Default)]
pub struct View {
    search: String,
    filter: Filter,
    sort: Sort,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Filter {
    #[default]
    All,
    Installed,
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

/// Games matching the search, in order.
fn select<'a>(
    games: impl Iterator<Item = &'a Game>,
    search: &str,
    filter: Filter,
    sort: Sort,
) -> Vec<&'a Game> {
    let words: Vec<String> = search
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut found: Vec<_> = games
        .filter(|g| filter == Filter::All || g.installed())
        .map(|g| (g.name.to_lowercase(), g))
        .filter(|(name, _)| words.iter().all(|w| name.contains(w.as_str())))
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

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        Frame::new()
            .inner_margin(Margin {
                left: PAGE_MARGIN,
                right: PAGE_MARGIN,
                top: PAGE_MARGIN,
                bottom: 12,
            })
            .show(ui, |ui| self.header(ui, model));

        let shown: Vec<_> = select(model.games.values(), &self.search, self.filter, self.sort)
            .into_iter()
            .map(|g| (g.id, g.name.clone(), status(g, model)))
            .collect();
        if shown.is_empty() {
            self.explain_empty(ui, model);
            return;
        }

        const GAP: f32 = 18.0;
        const CAPTION: f32 = 46.0;
        let margin = f32::from(PAGE_MARGIN);
        let width = ui.available_width() - margin * 2.0;
        let columns = ((width + GAP) / (158.0 + GAP)).floor().max(2.0);
        let cover = (width - GAP * (columns - 1.0)) / columns;
        let columns = columns as usize;
        let row_height = cover * 1.5 + CAPTION;
        ScrollArea::vertical()
            .id_salt("library")
            .auto_shrink(false)
            .show_rows(ui, row_height, shown.len().div_ceil(columns), |ui, rows| {
                for row in rows {
                    ui.horizontal(|ui| {
                        ui.set_height(row_height);
                        ui.spacing_mut().item_spacing.x = GAP;
                        ui.add_space(margin);
                        for (id, name, status) in shown.iter().skip(row * columns).take(columns) {
                            ui.vertical(|ui| {
                                ui.set_width(cover);
                                ui.spacing_mut().item_spacing.y = 1.0;
                                let url = model.store.get(id).and_then(|s| s.cover.clone());
                                let size = vec2(cover, cover * 1.5);
                                if widgets::art_button(
                                    ui,
                                    &mut model.images,
                                    size,
                                    *id,
                                    name,
                                    url.as_deref(),
                                )
                                .clicked()
                                {
                                    model.page = Page::Game(*id);
                                }
                                ui.add_space(5.0);
                                ui.add(
                                    Label::new(RichText::new(name).font(regular(13.5))).truncate(),
                                );
                                let (text, highlight) = status;
                                let p = palette(ui);
                                let color = if *highlight { p.good } else { p.muted };
                                ui.label(RichText::new(text).font(regular(12.5)).color(color));
                            });
                        }
                    });
                }
            });
    }

    fn header(&mut self, ui: &mut Ui, model: &Model) {
        ui.horizontal(|ui| {
            widgets::title(ui, "Library");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let width = 240.0_f32.min(ui.available_width());
                let search = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search your games")
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(width),
                );
                if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                    search.request_focus();
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let installed = model.games.values().filter(|g| g.installed()).count();
            widgets::choices(
                ui,
                &mut self.filter,
                &[
                    (Filter::All, &format!("All {}", model.games.len())),
                    (Filter::Installed, &format!("Installed {installed}")),
                ],
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ComboBox::from_id_salt("sort")
                    .selected_text(self.sort.label())
                    .show_ui(ui, |ui| {
                        for sort in Sort::ALL {
                            ui.selectable_value(&mut self.sort, sort, sort.label());
                        }
                    });
                widgets::muted(ui, "Sort by");
            });
        });
    }

    fn explain_empty(&self, ui: &mut Ui, model: &Model) {
        let connecting = matches!(model.connection, Connection::Connecting { .. });
        let (heading, body) = if !self.search.trim().is_empty() {
            ("No matches", "No game in your library has that name.")
        } else if self.filter == Filter::Installed && !model.games.is_empty() {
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

fn status(game: &Game, model: &Model) -> (String, bool) {
    if model.running.contains(&game.id) {
        return ("Running".into(), true);
    }
    if let Some(download) = model.download(game.id).filter(|d| d.busy()) {
        let now = download.snapshot();
        let percent = now.done * 100 / now.total.max(1);
        return (format!("Installing, {percent}%"), true);
    }
    if game.update_available {
        return ("Update available".into(), true);
    }
    if game.installed() {
        return ("Installed".into(), true);
    }
    if game.ours.is_some() {
        return ("Paused".into(), false);
    }
    (widgets::playtime(game.minutes_played), false)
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
            select(games.iter(), search, Filter::All, sort)
                .iter()
                .map(|g| g.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("", Sort::Name), [2, 1, 3]);
        assert_eq!(ids("QUEST beta", Sort::Recent), [3, 1]);
        assert_eq!(ids("", Sort::MostPlayed), [2, 3, 1]);
        assert!(select(games.iter(), "", Filter::Installed, Sort::Name).is_empty());
    }
}
