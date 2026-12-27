use crate::app::{Model, Page, scroll_page};
use crate::backend::Command;
use crate::theme::{palette, regular, strong};
use crate::widgets;
use eframe::egui::{Align, Key, Label, Layout, Margin, RichText, TextEdit, Ui, vec2};

#[derive(Default)]
pub struct View {
    search: String,
    /// The search we're waiting for.
    searching: Option<String>,
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        model.need_store_front();
        scroll_page(ui, "store", |ui| {
            self.header(ui, model);
            ui.add_space(14.0);
            if model.store_error.is_some() {
                self.searching = None;
            }
            if self.searching.is_some()
                && self.searching == model.found.as_ref().map(|f| f.0.clone())
            {
                self.searching = None;
            }

            if let Some(error) = model.store_error.clone() {
                widgets::empty(ui, "The store didn't load", &error);
                ui.vertical_centered(|ui| {
                    if ui.button("Try again").clicked() {
                        model.retry_store();
                    }
                });
            } else if self.searching.is_some() {
                widgets::empty(ui, "Searching…", "");
            } else if let Some((term, apps)) = model.found.clone() {
                if apps.is_empty() {
                    widgets::empty(ui, "No matches", &format!("Nothing found for “{term}”."));
                } else {
                    widgets::subtitle(ui, &format!("Results for “{term}”"));
                    cards(ui, model, &apps, usize::MAX);
                }
            } else if let Some(sections) = model.sections.clone() {
                for (name, apps) in sections.iter().filter(|s| !s.1.is_empty()) {
                    widgets::subtitle(ui, name);
                    cards(ui, model, apps, 2);
                    ui.add_space(18.0);
                }
            } else {
                widgets::empty(ui, "Loading the store…", "");
            }
        });
    }

    fn header(&mut self, ui: &mut Ui, model: &mut Model) {
        ui.horizontal(|ui| {
            widgets::title(ui, "Store");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let width = 280.0_f32.min(ui.available_width());
                let edit = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search the store")
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(width),
                );
                let term = self.search.trim().to_owned();
                if term.is_empty() {
                    if edit.changed() {
                        model.found = None;
                        self.searching = None;
                    }
                } else if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    model.store_error = None;
                    self.searching = Some(term.clone());
                    model.found = None;
                    model.send(Command::Search(term));
                }
            });
        });
    }
}

fn cards(ui: &mut Ui, model: &mut Model, apps: &[u32], max_rows: usize) {
    const GAP: f32 = 16.0;
    let width = ui.available_width();
    let columns = ((width + GAP) / (230.0 + GAP)).floor().max(1.0);
    let card = (width - GAP * (columns - 1.0)) / columns;
    for row in apps.chunks(columns as usize).take(max_rows) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for app in row {
                ui.vertical(|ui| {
                    ui.set_width(card);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let item = model.store.get(app).cloned().unwrap_or_default();
                    let size = vec2(card, card * 215.0 / 460.0);
                    if widgets::art_button(
                        ui,
                        &mut model.images,
                        size,
                        *app,
                        &item.name,
                        item.header.as_deref(),
                    )
                    .clicked()
                    {
                        model.page = Page::Game(*app);
                    }
                    ui.add_space(4.0);
                    ui.add(Label::new(&item.name).truncate());
                    let p = palette(ui);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.set_height(20.0);
                        if model.games.get(app).is_some_and(|g| g.owned) {
                            let text = RichText::new("In your library").color(p.good);
                            ui.label(text.font(regular(13.0)));
                            return;
                        }
                        if item.discount > 0 {
                            let text = RichText::new(format!("-{}%", item.discount));
                            ui.label(text.font(strong(13.0)).color(p.good));
                            if let Some(original) = &item.original_price {
                                let text = RichText::new(original).strikethrough().color(p.muted);
                                ui.label(text.font(regular(13.0)));
                            }
                        }
                        let price = match &item.price {
                            Some(price) => price.as_str(),
                            None if item.free => "Free",
                            None => "",
                        };
                        ui.label(RichText::new(price).font(strong(13.0)));
                    });
                });
            }
        });
        ui.add_space(8.0);
    }
}
