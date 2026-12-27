//! The properties window for one game.

use crate::app::Model;
use crate::backend::Command;
use crate::widgets::{self, muted, primary, secondary};
use eframe::egui::{self, ComboBox, Id, Modal, TextEdit, Ui};
use kettle_core::appinfo::PUBLIC;
use kettle_core::{Os, format_bytes};

#[derive(Default)]
pub struct View {
    tab: Tab,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    General,
    Updates,
    Files,
}

fn launch_key(app: u32) -> Id {
    Id::unique(("launch option", app))
}

/// The launch option picked for a game, for as long as the app is open.
pub fn launch_option(ctx: &egui::Context, app: u32) -> usize {
    ctx.data(|d| d.get_temp(launch_key(app))).unwrap_or(0)
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        let Some(app) = model.properties else {
            return;
        };
        let shortcut = model.settings.shortcuts.contains_key(&app);
        if !shortcut {
            model.need_details(app);
        }
        let response = Modal::new(Id::unique("properties")).show(ui.ctx(), |ui| {
            ui.set_width(500.0);
            ui.set_min_height(300.0);
            widgets::title(ui, &model.name_of(app));
            if shortcut {
                self.program(ui, model, app);
            } else {
                let tabs = [
                    (Tab::General, "General"),
                    (Tab::Updates, "Updates and betas"),
                    (Tab::Files, "Installed files"),
                ];
                widgets::choices(ui, &mut self.tab, &tabs);
                ui.add_space(10.0);
                match self.tab {
                    Tab::General => general(ui, model, app),
                    Tab::Updates => updates(ui, model, app),
                    Tab::Files => files(ui, model, app),
                }
            }
            ui.add_space(14.0);
            primary(ui, "Done").clicked()
        });
        if response.inner || response.should_close() {
            model.properties = None;
            model.save_settings();
            model.sync_shortcuts();
        }
    }

    fn program(&mut self, ui: &mut Ui, model: &mut Model, app: u32) {
        let Some(shortcut) = model.settings.shortcuts.get_mut(&app) else {
            return;
        };
        ui.label("Name");
        ui.add(TextEdit::singleline(&mut shortcut.name).desired_width(420.0));
        ui.label("Program");
        muted(ui, shortcut.program.display().to_string());
        arguments(ui, model, app);
        ui.add_space(8.0);
        if secondary(ui, "Remove from library")
            .on_hover_text("The program itself isn't deleted")
            .clicked()
        {
            model.settings.shortcuts.remove(&app);
            model.settings.arguments.remove(&app);
            if model.page == crate::app::Page::Game(app) {
                model.page = crate::app::Page::Library;
            }
            model.properties = None;
            model.save_settings();
            model.sync_shortcuts();
        }
    }
}

fn arguments(ui: &mut Ui, model: &mut Model, app: u32) {
    ui.label("Launch arguments");
    let arguments = &mut model.settings.arguments;
    edit_entry(ui, arguments, app, "None");
}

/// Edit one app's text in a map, removing it when it's emptied.
fn edit_entry(
    ui: &mut Ui,
    map: &mut std::collections::BTreeMap<u32, String>,
    app: u32,
    hint: &str,
) {
    let mut text = map.get(&app).cloned().unwrap_or_default();
    let edit = TextEdit::singleline(&mut text)
        .hint_text(hint.to_owned())
        .desired_width(420.0);
    if ui.add(edit).changed() {
        if text.is_empty() {
            map.remove(&app);
        } else {
            map.insert(app, text);
        }
    }
}

fn general(ui: &mut Ui, model: &mut Model, app: u32) {
    let ours = model.games.get(&app).and_then(|g| g.ours.as_ref());
    if let Some(ours) = ours.filter(|o| o.launch.len() > 1) {
        ui.label("What Play starts");
        let label = |i: usize| match ours.launch.get(i) {
            Some(o) if !o.description.is_empty() => o.description.clone(),
            Some(o) => o.executable.clone(),
            None => "First option".into(),
        };
        let mut choice = launch_option(ui.ctx(), app);
        ComboBox::from_id_salt("launch option")
            .selected_text(label(choice))
            .width(300.0)
            .show_ui(ui, |ui| {
                for i in 0..ours.launch.len() {
                    ui.selectable_value(&mut choice, i, label(i));
                }
            });
        ui.data_mut(|d| d.insert_temp(launch_key(app), choice));
        ui.add_space(8.0);
    }
    arguments(ui, model, app);
    if Os::current() != Os::Windows {
        ui.add_space(8.0);
        ui.label("Compatibility command for the Windows version");
        let hint = match model.settings.runner.trim() {
            "" => "None".to_owned(),
            usual => format!("{usual} (from Settings)"),
        };
        edit_entry(ui, &mut model.settings.runners, app, &hint);
    }
    ui.add_space(6.0);
    muted(ui, "Used when Kettle starts the game, not when Steam does.");
}

fn updates(ui: &mut Ui, model: &mut Model, app: u32) {
    if let Some(ours) = model.games.get(&app).and_then(|g| g.ours.as_ref()) {
        muted(ui, format!("Installed build {}", ours.build_id));
    }
    let Some(info) = model.details.get(&app).cloned() else {
        muted(ui, "Connect to Steam to see the available versions.");
        return;
    };
    let current = model.settings.branch(app).to_owned();
    let label = |name: &str, about: &str| match (name, about) {
        (PUBLIC, _) => "Public version".to_owned(),
        (name, "") => name.to_owned(),
        (name, about) => format!("{name}: {about}"),
    };
    let about = info.branches.iter().find(|b| b.name == current);
    let mut choice = current.clone();
    ui.label("Version");
    ComboBox::from_id_salt("branch")
        .selected_text(label(&current, about.map_or("", |b| &b.description)))
        .width(420.0)
        .show_ui(ui, |ui| {
            for branch in info.branches.iter().filter(|b| !b.needs_password) {
                let text = label(&branch.name, &branch.description);
                ui.selectable_value(&mut choice, branch.name.clone(), text);
            }
        });
    if choice != current {
        if choice == PUBLIC {
            model.settings.branches.remove(&app);
        } else {
            model.settings.branches.insert(app, choice);
        }
        model.save_settings();
    }
    let private = info.branches.iter().filter(|b| b.needs_password).count();
    if private > 0 {
        muted(
            ui,
            format!("{private} more need a password, which Kettle can't use yet."),
        );
    }
    if model.needs_update(app) {
        muted(ui, "Choose Update on the game's page to switch.");
    }
}

fn files(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(game) = model.games.get(&app) else {
        return;
    };
    if let (None, Some(steam)) = (&game.ours, &game.steam) {
        muted(
            ui,
            format!("Installed by Steam, {}.", format_bytes(steam.size)),
        );
        let folder = steam.dir.to_string_lossy().into_owned();
        if secondary(ui, "Open folder").clicked() {
            model.send(Command::Open(folder));
        }
        return;
    }
    let Some(ours) = &game.ours else {
        muted(ui, "This game isn't installed.");
        return;
    };
    let (os, complete) = (ours.os, ours.complete);
    let folder = model.settings.library.join("games").join(&ours.folder);
    ui.label(format!("{} version, {}", os, format_bytes(ours.size)));
    muted(ui, folder.display().to_string());
    ui.add_space(8.0);
    let idle = !model.running.contains(&app) && !model.download(app).is_some_and(|d| d.busy());
    ui.horizontal_wrapped(|ui| {
        if secondary(ui, "Open folder").clicked() {
            model.send(Command::Open(folder.to_string_lossy().into_owned()));
        }
        ui.add_enabled_ui(idle && model.online() && complete, |ui| {
            if secondary(ui, "Check and repair")
                .on_hover_text("Downloads any files that are missing or damaged")
                .clicked()
            {
                model.send(Command::Install { app, os });
                model.properties = None;
            }
        });
        ui.add_enabled_ui(idle, |ui| {
            if secondary(ui, "Uninstall").clicked() {
                model.confirm_uninstall = Some(app);
                model.properties = None;
            }
        });
    });
}
