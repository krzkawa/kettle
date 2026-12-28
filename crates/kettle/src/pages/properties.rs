//! The properties window for one game.

use crate::app::Model;
use crate::backend::Command;
use crate::widgets::{self, muted, primary, secondary};
use eframe::egui::{ComboBox, TextEdit, Ui};
use kettle_core::appinfo::PUBLIC;
use kettle_core::storage::SteamUse;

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

impl View {
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        let Some(app) = model.properties else {
            return;
        };
        let shortcut = model.settings.shortcuts.contains_key(&app);
        if !shortcut {
            model.need_details(app);
        }
        let response = widgets::dialog(ui, "properties").show(ui.ctx(), |ui| {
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
    ui.label("Official Steam app");
    let mut choice = model.settings.steam_use(app);
    let options = [
        (SteamUse::Automatic, "Automatic"),
        (SteamUse::Always, "Always use it"),
        (SteamUse::Never, "Never use it"),
    ];
    widgets::choices(ui, &mut choice, &options);
    model.settings.set_steam_use(app, choice);
    muted(
        ui,
        match choice {
            SteamUse::Automatic => {
                "Starts the game without it, and offers it if the game closes straight away."
            }
            SteamUse::Always => {
                "Opens Steam quietly before the game and closes it about 20 seconds after you stop playing. If Steam was already open, it stays open."
            }
            SteamUse::Never => "Starts the game without it and doesn't ask.",
        },
    );
}

fn updates(ui: &mut Ui, model: &mut Model, app: u32) {
    let Some(info) = model.details.get(&app).cloned() else {
        muted(ui, "Checking the available versions…");
        return;
    };
    let installed = model.games.get(&app).and_then(|g| g.installed.as_ref());
    let Some(current) = installed.map(|i| i.branch.clone()) else {
        muted(ui, "Install the game to choose another version.");
        return;
    };
    let label = |name: &str, about: &str| match (name, about) {
        (PUBLIC, _) => "Public version".to_owned(),
        (name, "") => name.to_owned(),
        (name, about) => format!("{name}: {about}"),
    };
    let about = info.branches.iter().find(|b| b.name == current);
    let mut choice = current.clone();
    ui.label("Version");
    ui.add_enabled_ui(model.online() && idle(model, app), |ui| {
        ComboBox::from_id_salt("branch")
            .selected_text(label(&current, about.map_or("", |b| &b.description)))
            .width(420.0)
            .show_ui(ui, |ui| {
                for branch in info.branches.iter().filter(|b| !b.needs_password) {
                    let text = label(&branch.name, &branch.description);
                    ui.selectable_value(&mut choice, branch.name.clone(), text);
                }
            });
    });
    if choice != current {
        model.send(Command::SetBranch {
            app,
            branch: choice,
        });
    }
    let private = info.branches.iter().filter(|b| b.needs_password).count();
    if private > 0 {
        muted(ui, format!("{private} more need a password."));
    }
    if model.needs_update(app) {
        muted(ui, "Choose Update on the game's page to switch.");
    }
}

fn idle(model: &Model, app: u32) -> bool {
    !model.running.contains(&app) && !model.download(app).is_some_and(|d| d.busy())
}

fn files(ui: &mut Ui, model: &mut Model, app: u32) {
    let installed = model.games.get(&app).and_then(|g| g.installed.as_ref());
    let Some(folder) = installed.map(|i| i.folder.to_string_lossy().into_owned()) else {
        muted(ui, "This game isn't installed.");
        return;
    };
    muted(ui, folder.clone());
    ui.add_space(8.0);
    let idle = idle(model, app);
    ui.horizontal_wrapped(|ui| {
        if secondary(ui, "Open folder").clicked() {
            model.send(Command::Open(folder));
        }
        ui.add_enabled_ui(idle && model.online(), |ui| {
            if secondary(ui, "Check and repair")
                .on_hover_text("Downloads any files that are missing or damaged")
                .clicked()
            {
                model.send(Command::Verify(app));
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
