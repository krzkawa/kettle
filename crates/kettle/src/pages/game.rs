use crate::app::{DownloadState, Model, Page};
use crate::backend::Command;
use crate::theme::{PAGE_MARGIN, palette, strong};
use crate::widgets::{self, fact, muted, primary, secondary};
use eframe::egui::{ComboBox, Frame, Label, RichText, ScrollArea, Sense, TextEdit, Ui, vec2};
use kettle_core::{Os, format_bytes, store};
use std::collections::HashMap;

#[derive(Default)]
pub struct View {
    chosen_os: HashMap<u32, Os>,
    chosen_launch: HashMap<u32, usize>,
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model, app: u32) {
        model.need_details(app);
        let name = model.name_of(app);
        ScrollArea::vertical()
            .id_salt(("game", app))
            .auto_shrink(false)
            .show(ui, |ui| {
                let hero = model
                    .store
                    .get(&app)
                    .and_then(|s| s.hero.clone().or(s.header.clone()));
                let height = (ui.available_width() * 0.31).clamp(170.0, 330.0);
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                widgets::art(ui, &mut model.images, rect, 0, app, "", hero.as_deref());

                Frame::new().inner_margin(PAGE_MARGIN).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if ui.link("Back").clicked() {
                        model.page = if model.games.contains_key(&app) {
                            Page::Library
                        } else {
                            Page::Store
                        };
                    }
                    ui.add(Label::new(RichText::new(&name).font(strong(30.0))).wrap());
                    ui.add_space(6.0);
                    self.actions(ui, model, app);
                    ui.add_space(16.0);
                    facts(ui, model, app);
                    about(ui, model, app);
                    if model.games.get(&app).is_some_and(|g| g.ours.is_some()) {
                        self.manage(ui, model, app);
                    }
                });
            });
    }

    fn actions(&mut self, ui: &mut Ui, model: &mut Model, app: u32) {
        if let Some(download) = model.download(app).filter(|d| d.busy()) {
            let now = download.snapshot();
            let fraction = now.done as f32 / now.total.max(1) as f32;
            let text = super::downloads::describe(download);
            ui.scope(|ui| {
                ui.set_max_width(520.0);
                widgets::progress_bar(ui, fraction, "Install progress");
                muted(ui, text);
            });
            if secondary(ui, "Pause").clicked() {
                model.send(Command::Pause(app));
            }
            return;
        }
        if let Some(DownloadState::Failed(error)) = model.download(app).map(|d| &d.state) {
            let color = palette(ui).bad;
            ui.add(Label::new(RichText::new(error).color(color)).wrap());
        }

        let Some(game) = model.games.get(&app) else {
            unowned(ui, model, app);
            return;
        };
        let (installed, owned) = (game.installed(), game.owned);
        let steam_only = game.steam.is_some() && !game.ours.as_ref().is_some_and(|o| o.complete);
        let ours = game.ours.as_ref().map(|o| (o.os, o.launch.clone()));
        let (update, partial) = (game.update_available, game.ours.is_some() && !installed);

        ui.horizontal_wrapped(|ui| {
            if model.running.contains(&app) {
                ui.add_enabled_ui(false, |ui| secondary(ui, "Running"));
            } else if installed {
                let option = self.chosen_launch.get(&app).copied().unwrap_or(0);
                if update && primary(ui, "Update").clicked() {
                    let os = ours.as_ref().map_or(Os::current(), |o| o.0);
                    model.send(Command::Install { app, os });
                }
                let play = if update {
                    secondary(ui, "Play")
                } else {
                    primary(ui, "Play")
                };
                if play.clicked() {
                    model.send(Command::Play { app, option });
                }
                if let Some((_, options)) = ours.as_ref().filter(|o| o.1.len() > 1) {
                    let label = |i: usize| {
                        let o = &options[i.min(options.len() - 1)];
                        if o.description.is_empty() {
                            format!("Option {}", i + 1)
                        } else {
                            o.description.clone()
                        }
                    };
                    let choice = self.chosen_launch.entry(app).or_default();
                    ComboBox::from_id_salt("launch option")
                        .selected_text(label(*choice))
                        .show_ui(ui, |ui| {
                            for i in 0..options.len() {
                                ui.selectable_value(choice, i, label(i));
                            }
                        });
                }
                if steam_only {
                    muted(ui, "Installed by Steam, so it opens there.");
                }
            } else if owned || partial {
                self.install_button(ui, model, app, partial, ours.map(|o| o.0));
            }
        });
    }

    fn install_button(
        &mut self,
        ui: &mut Ui,
        model: &mut Model,
        app: u32,
        partial: bool,
        previous: Option<Os>,
    ) {
        if !model.online() {
            ui.add_enabled_ui(false, |ui| secondary(ui, "Install"));
            muted(ui, "Connect to Steam to install this game.");
            return;
        }
        let Some(info) = model.details.get(&app) else {
            ui.add_enabled_ui(false, |ui| secondary(ui, "Install"));
            muted(ui, "Checking what's available…");
            return;
        };
        let platforms = info.platforms(&model.settings.language);
        let Some(default) = previous.or(model.default_os(app)) else {
            muted(ui, "Steam lists nothing to download for this app.");
            return;
        };
        let os = *self.chosen_os.entry(app).or_insert(default);
        let size: u64 = info
            .depots_for(os, &model.settings.language)
            .iter()
            .map(|d| d.size)
            .sum();
        if primary(ui, if partial { "Resume" } else { "Install" }).clicked() {
            model.send(Command::Install { app, os });
        }
        if platforms.len() > 1 && !partial {
            ComboBox::from_id_salt("version")
                .selected_text(format!("{os} version"))
                .show_ui(ui, |ui| {
                    let choice = self.chosen_os.entry(app).or_insert(default);
                    for os in platforms {
                        ui.selectable_value(choice, os, format!("{os} version"));
                    }
                });
        }
        if size > 0 {
            muted(ui, format!("{} on disk", format_bytes(size)));
        }
        if os != Os::current() {
            let note = if os == Os::Windows && !model.settings.runner.trim().is_empty() {
                format!("Runs with {}.", model.settings.runner.trim())
            } else if os == Os::Windows {
                "Windows version. Set a compatibility command in Settings to run it.".into()
            } else {
                format!("The {os} version won't run on this computer.")
            };
            muted(ui, note);
        }
    }

    fn manage(&mut self, ui: &mut Ui, model: &mut Model, app: u32) {
        let Some(ours) = model.games.get(&app).and_then(|g| g.ours.as_ref()) else {
            return;
        };
        let (os, folder, complete) = (ours.os, ours.folder.clone(), ours.complete);
        let dir = model.settings.library.join("games").join(folder);
        ui.add_space(20.0);
        widgets::subtitle(ui, "Manage");
        if complete {
            ui.label("Launch arguments");
            let mut arguments = model
                .settings
                .arguments
                .get(&app)
                .cloned()
                .unwrap_or_default();
            let edit = ui.add(
                TextEdit::singleline(&mut arguments)
                    .hint_text("None")
                    .desired_width(420.0_f32.min(ui.available_width())),
            );
            if edit.changed() {
                if arguments.is_empty() {
                    model.settings.arguments.remove(&app);
                } else {
                    model.settings.arguments.insert(app, arguments);
                }
            }
            if edit.lost_focus() {
                let settings = model.settings.clone();
                model.send(Command::SaveSettings(settings));
            }
            ui.add_space(4.0);
        }
        let idle = !model.running.contains(&app) && !model.download(app).is_some_and(|d| d.busy());
        ui.horizontal_wrapped(|ui| {
            if secondary(ui, "Open folder").clicked() {
                model.send(Command::Open(dir.to_string_lossy().into_owned()));
            }
            ui.add_enabled_ui(idle && model.online() && complete, |ui| {
                if secondary(ui, "Repair")
                    .on_hover_text("Check every file and download any that are missing or damaged")
                    .clicked()
                {
                    model.send(Command::Install { app, os });
                }
            });
            ui.add_enabled_ui(idle, |ui| {
                if secondary(ui, "Uninstall").clicked() {
                    model.confirm_uninstall = Some(app);
                }
            });
        });
    }
}

fn unowned(ui: &mut Ui, model: &mut Model, app: u32) {
    let item = model.store.get(&app).cloned().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        if item.free && model.online() {
            if primary(ui, "Add to library").clicked() {
                model.send(Command::AddFreeGame(app));
            }
            if secondary(ui, "View on Steam").clicked() {
                model.send(Command::Open(store::page_link(app)));
            }
        } else {
            if primary(ui, "View on Steam").clicked() {
                model.send(Command::Open(store::page_link(app)));
            }
            if !item.free {
                muted(ui, "Buying happens on Steam's website.");
            }
        }
    });
}

fn facts(ui: &mut Ui, model: &Model, app: u32) {
    ui.horizontal_wrapped(|ui| {
        if let Some(game) = model.games.get(&app) {
            if game.owned {
                fact(ui, "Playtime", &widgets::playtime(game.minutes_played));
            }
            if game.last_played > 0 {
                fact(ui, "Last played", &widgets::ago(game.last_played));
            }
            let size = game
                .ours
                .as_ref()
                .filter(|o| o.complete)
                .map(|o| o.size)
                .or(game.steam.as_ref().map(|s| s.size));
            if let Some(size) = size {
                fact(ui, "On disk", &format_bytes(size));
            }
        }
        if let Some((unlocked, total)) = model.achievements.get(&app) {
            fact(ui, "Achievements", &format!("{unlocked} of {total}"));
        }
        let Some(item) = model.store.get(&app) else {
            return;
        };
        if !model.games.contains_key(&app) {
            let price = match &item.price {
                Some(price) if item.discount > 0 => format!("{price} (-{}%)", item.discount),
                Some(price) => price.clone(),
                None if item.free => "Free".into(),
                None => "Not on sale yet".into(),
            };
            fact(ui, "Price", &price);
        }
        if let Some(review) = &item.review {
            fact(ui, "Reviews", review);
        }
        let systems: Vec<_> = [
            (item.windows, "Windows"),
            (item.mac, "macOS"),
            (item.linux, "Linux"),
        ]
        .iter()
        .filter(|s| s.0)
        .map(|s| s.1)
        .collect();
        if !systems.is_empty() {
            fact(ui, "Runs on", &systems.join(", "));
        }
        if !item.developers.is_empty() {
            fact(ui, "Made by", &item.developers.join(", "));
        }
    });
}

fn about(ui: &mut Ui, model: &Model, app: u32) {
    if let Some(item) = model.store.get(&app).filter(|i| !i.summary.is_empty()) {
        ui.add_space(12.0);
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            ui.add(
                Label::new(RichText::new(&item.summary).font(crate::theme::regular(15.5))).wrap(),
            );
        });
    }
}
