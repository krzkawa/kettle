use crate::app::{Model, Page, scroll_page};
use crate::backend::Command;
use crate::theme::{RADIUS, palette, regular, strong};
use crate::widgets;
use eframe::egui::{
    Align, Frame, Key, Label, Layout, Margin, RichText, Sense, Stroke, TextEdit, Ui, vec2,
};
use kettle_core::store::{self, StoreItem};

#[derive(Default)]
pub struct View {
    search: String,
    /// The search we're waiting for.
    searching: Option<String>,
    tab: Tab,
    /// Position in the featured games.
    featured: usize,
    /// Which screenshot is shown large.
    screenshot: usize,
    product: u32,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    Featured,
    Wishlist,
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
            } else if self.tab == Tab::Wishlist {
                wishlist(ui, model);
            } else if let Some(sections) = model.sections.clone() {
                if let Some((_, apps)) = sections.first() {
                    self.feature(ui, model, apps);
                }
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
            let tabs = [(Tab::Featured, "Featured"), (Tab::Wishlist, "Wishlist")];
            let before = self.tab;
            widgets::choices(ui, &mut self.tab, &tabs);
            if self.tab != before {
                model.found = None;
                self.searching = None;
            }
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

impl View {
    /// One game at a time, large, with its screenshots beside it.
    fn feature(&mut self, ui: &mut Ui, model: &mut Model, apps: &[u32]) {
        let apps: Vec<u32> = apps.iter().copied().take(8).collect();
        let Some(app) = apps.get(self.featured % apps.len().max(1)).copied() else {
            return;
        };
        let item = model.store.get(&app).cloned().unwrap_or_default();
        let width = ui.available_width();
        let wide = width > 680.0;
        let main = if wide { width * 0.6 } else { width };
        let height = main * 215.0 / 460.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            let size = vec2(main, height);
            let url = item.header.as_deref();
            if widgets::art_button(ui, &mut model.images, size, app, &item.name, url).clicked() {
                model.go(Page::Product(app));
            }
            if !wide {
                return;
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(&item.name).font(strong(21.0))).truncate());
                let half = (ui.available_width() - 8.0) / 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (i, shot) in item.screenshots.iter().take(2).enumerate() {
                        let size = vec2(half, half * 9.0 / 16.0);
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        let id = app + i as u32 + 1;
                        widgets::art(ui, &mut model.images, rect, RADIUS, id, "", Some(shot));
                    }
                });
                if let Some(review) = &item.review {
                    widgets::muted(ui, format!("Reviews: {review}"));
                }
                price(ui, model, app, &item);
            });
        });
        ui.horizontal(|ui| {
            let count = apps.len();
            if ui.button("Previous").clicked() {
                self.featured = (self.featured + count - 1) % count;
            }
            if ui.button("Next").clicked() {
                self.featured = (self.featured + 1) % count;
            }
            widgets::muted(ui, format!("{} of {count}", self.featured % count + 1));
        });
        ui.add_space(20.0);
    }

    pub fn product(&mut self, ui: &mut Ui, model: &mut Model, app: u32) {
        if self.product != app {
            self.product = app;
            self.screenshot = 0;
        }
        model.need_details(app);
        model.need_extras(app);
        let Some(item) = model.store.get(&app).cloned() else {
            widgets::empty(ui, "Loading…", "");
            return;
        };
        scroll_page(ui, &format!("product {app}"), |ui| {
            widgets::title(ui, &item.name);
            ui.add_space(6.0);
            let width = ui.available_width();
            if width < 640.0 {
                self.gallery(ui, model, app, &item);
                about(ui, model, app, &item);
            } else {
                let left = width * 0.6;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 24.0;
                    ui.vertical(|ui| {
                        ui.set_width(left);
                        self.gallery(ui, model, app, &item);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(width - left - 24.0);
                        about(ui, model, app, &item);
                    });
                });
            }
            ui.add_space(14.0);
            purchase(ui, model, app, &item);
            ui.add_space(22.0);
            super::game::news(ui, model, app);
            super::game::dlc(ui, model, app);
        });
    }

    fn gallery(&mut self, ui: &mut Ui, model: &mut Model, app: u32, item: &StoreItem) {
        let width = ui.available_width();
        let size = vec2(width, width * 9.0 / 16.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let shown = item.screenshots.get(self.screenshot);
        let url = shown.or(item.header.as_ref()).map(String::as_str);
        widgets::art(ui, &mut model.images, rect, RADIUS, app, "", url);
        if item.screenshots.len() < 2 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (i, shot) in item.screenshots.iter().enumerate() {
                let name = format!("Screenshot {}", i + 1);
                let images = &mut model.images;
                let size = vec2(96.0, 54.0);
                let id = app + i as u32;
                if widgets::art_button(ui, images, size, id, &name, Some(shot)).clicked() {
                    self.screenshot = i;
                }
            }
        });
    }
}

fn about(ui: &mut Ui, model: &Model, app: u32, item: &StoreItem) {
    ui.add(Label::new(RichText::new(&item.summary).font(regular(15.0))).wrap());
    ui.add_space(12.0);
    if let Some(review) = &item.review {
        widgets::fact(ui, "Reviews", review);
    }
    if let Some(count) = model.players.get(&app).filter(|c| **c > 0) {
        widgets::fact(ui, "Playing right now", &widgets::grouped(*count));
    }
    if !item.developers.is_empty() {
        widgets::fact(ui, "Made by", &item.developers.join(", "));
    }
    let systems = [
        (item.windows, "Windows"),
        (item.mac, "macOS"),
        (item.linux, "Linux"),
    ];
    let systems: Vec<_> = systems.iter().filter(|s| s.0).map(|s| s.1).collect();
    if !systems.is_empty() {
        widgets::fact(ui, "Runs on", &systems.join(", "));
    }
}

fn purchase(ui: &mut Ui, model: &mut Model, app: u32, item: &StoreItem) {
    let p = palette(ui);
    Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if model.games.contains_key(&app) {
                        if widgets::primary(ui, "Go to library").clicked() {
                            model.go(Page::Game(app));
                        }
                    } else if widgets::primary(
                        ui,
                        if item.free {
                            "Get it on Steam"
                        } else {
                            "Buy on Steam"
                        },
                    )
                    .clicked()
                    {
                        model.send(Command::Open(store::page_link(app)));
                    }
                    price(ui, model, app, item);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.add(Label::new(RichText::new(&item.name).font(strong(16.0))).truncate());
                        if !item.free && !model.games.contains_key(&app) {
                            widgets::muted(ui, "You sign in and pay on Steam's own page.");
                        }
                    });
                });
            });
        });
}

fn price(ui: &mut Ui, model: &Model, app: u32, item: &StoreItem) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.set_height(20.0);
        if model.games.get(&app).is_some_and(|g| g.owned) {
            let text = RichText::new("In your library").color(p.good);
            ui.label(text.font(regular(13.5)));
            return;
        }
        let mut parts = Vec::new();
        if item.discount > 0 {
            let text = RichText::new(format!("-{}%", item.discount));
            parts.push(text.font(strong(13.5)).color(p.good));
            if let Some(original) = &item.original_price {
                let text = RichText::new(original).strikethrough().color(p.muted);
                parts.push(text.font(regular(13.5)));
            }
        }
        let text = match &item.price {
            Some(price) => price.as_str(),
            None if item.free => "Free",
            None => "",
        };
        parts.push(RichText::new(text).font(strong(13.5)));
        // Rows aligned to the right fill from that side, so keep reading order.
        if ui.layout().prefer_right_to_left() {
            parts.reverse();
        }
        for part in parts {
            ui.label(part);
        }
    });
}

fn wishlist(ui: &mut Ui, model: &mut Model) {
    if !model.online() {
        let body = "Sign in to see the games you've saved.";
        widgets::empty(ui, "Your wishlist needs a connection", body);
        return;
    }
    model.need_wishlist();
    match model.wishlist.clone() {
        None => widgets::empty(ui, "Loading your wishlist…", ""),
        Some(apps) if apps.is_empty() => {
            let body = "Games you add on Steam show up here. A private wishlist looks empty too.";
            widgets::empty(ui, "Nothing on your wishlist", body);
        }
        Some(apps) => {
            widgets::subtitle(ui, &format!("Your wishlist ({})", apps.len()));
            cards(ui, model, &apps, usize::MAX);
        }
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
                        model.go(Page::Product(*app));
                    }
                    ui.add_space(4.0);
                    ui.add(Label::new(&item.name).truncate());
                    price(ui, model, *app, &item);
                });
            }
        });
        ui.add_space(8.0);
    }
}
