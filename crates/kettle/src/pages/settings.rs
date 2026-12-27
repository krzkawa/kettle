use crate::app::{Model, scroll_page};
use crate::backend::{Command, Connection};
use crate::widgets::{self, muted, secondary};
use eframe::egui::{ComboBox, TextEdit, Ui};
use kettle_core::storage::Theme;
use kettle_core::{Os, Settings};
use std::path::PathBuf;
use std::sync::mpsc;

const LANGUAGES: [(&str, &str); 29] = [
    ("english", "English"),
    ("arabic", "العربية"),
    ("bulgarian", "Български"),
    ("schinese", "简体中文"),
    ("tchinese", "繁體中文"),
    ("czech", "Čeština"),
    ("danish", "Dansk"),
    ("dutch", "Nederlands"),
    ("finnish", "Suomi"),
    ("french", "Français"),
    ("german", "Deutsch"),
    ("greek", "Ελληνικά"),
    ("hungarian", "Magyar"),
    ("indonesian", "Bahasa Indonesia"),
    ("italian", "Italiano"),
    ("japanese", "日本語"),
    ("koreana", "한국어"),
    ("norwegian", "Norsk"),
    ("polish", "Polski"),
    ("portuguese", "Português"),
    ("brazilian", "Português (Brasil)"),
    ("romanian", "Română"),
    ("russian", "Русский"),
    ("spanish", "Español (España)"),
    ("latam", "Español (Latinoamérica)"),
    ("swedish", "Svenska"),
    ("thai", "ไทย"),
    ("turkish", "Türkçe"),
    ("ukrainian", "Українська"),
];

pub struct View {
    country: String,
    picked: Option<mpsc::Receiver<PathBuf>>,
    saved: Settings,
}

impl View {
    pub fn new(settings: &Settings) -> Self {
        View {
            country: settings.country.clone(),
            picked: None,
            saved: settings.clone(),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        match self.picked.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(path)) => {
                model.settings.library = path;
                self.picked = None;
            }
            // The window was closed without choosing.
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.picked = None,
            _ => {}
        }
        scroll_page(ui, "settings", |ui| {
            ui.set_max_width(620.0);
            widgets::title(ui, "Settings");
            ui.add_space(14.0);
            self.games(ui, model);
            ui.add_space(22.0);
            widgets::subtitle(ui, "Appearance");
            widgets::choices(
                ui,
                &mut model.settings.theme,
                &[
                    (Theme::System, "Match system"),
                    (Theme::Light, "Light"),
                    (Theme::Dark, "Dark"),
                ],
            );
            ui.add_space(22.0);
            account(ui, model);
            ui.add_space(26.0);
            muted(
                ui,
                concat!(
                    "Kettle ",
                    env!("CARGO_PKG_VERSION"),
                    ". An independent project, not affiliated with or endorsed by Valve."
                ),
            );
        });
        // Text fields save when you leave them; everything else right away.
        if model.settings != self.saved && ui.memory(|m| m.focused().is_none()) {
            self.saved = model.settings.clone();
            model.save_settings();
        }
    }

    fn games(&mut self, ui: &mut Ui, model: &mut Model) {
        widgets::subtitle(ui, "Games");
        ui.label("Library folder");
        ui.horizontal_wrapped(|ui| {
            muted(ui, model.settings.library.display().to_string());
            let busy = model.downloads.iter().any(|d| d.busy());
            ui.add_enabled_ui(!busy && self.picked.is_none(), |ui| {
                if secondary(ui, "Change…").clicked() {
                    self.picked = Some(widgets::pick_folder(ui.ctx().clone()));
                }
            });
        });
        muted(
            ui,
            "New games install here. Games in the old folder stay where they are and reappear if you switch back.",
        );
        ui.add_space(8.0);

        ui.label("Game language");
        let current = LANGUAGES
            .iter()
            .find(|l| l.0 == model.settings.language)
            .map_or(model.settings.language.as_str(), |l| l.1)
            .to_owned();
        ComboBox::from_id_salt("language")
            .selected_text(current)
            .width(240.0)
            .height(360.0)
            .show_ui(ui, |ui| {
                for (id, name) in LANGUAGES {
                    ui.selectable_value(&mut model.settings.language, id.to_owned(), name);
                }
            });
        ui.add_space(8.0);

        ui.label("Store country");
        let edit = ui.add(
            TextEdit::singleline(&mut self.country)
                .char_limit(2)
                .desired_width(48.0),
        );
        if edit.changed() {
            self.country = self.country.to_uppercase();
            if self.country.len() == 2 && self.country.bytes().all(|b| b.is_ascii_uppercase()) {
                model.settings.country = self.country.clone();
            }
        }
        muted(
            ui,
            "Two letters, such as US or PL. Sets the currency for prices.",
        );

        ui.add_space(8.0);
        ui.label("Download speed");
        let label = |limit: u64| match limit {
            0 => "No limit".to_owned(),
            limit => format!("Up to {}/s", kettle_core::format_bytes(limit)),
        };
        ComboBox::from_id_salt("speed")
            .selected_text(label(model.settings.speed_limit))
            .width(240.0)
            .show_ui(ui, |ui| {
                for limit in [0, 1, 2, 5, 10, 25, 50, 100].map(|mb| mb * 1_000_000) {
                    ui.selectable_value(&mut model.settings.speed_limit, limit, label(limit));
                }
            });
        muted(ui, "Applies to downloads you start from now on.");

        if Os::current() != Os::Windows {
            ui.add_space(8.0);
            ui.label("Compatibility command for Windows games");
            ui.add(
                TextEdit::singleline(&mut model.settings.runner)
                    .hint_text("wine")
                    .desired_width(360.0),
            );
            muted(
                ui,
                "Kettle puts this in front of the game's program. Leave it empty if you don't use one.",
            );
        }
    }
}

fn account(ui: &mut Ui, model: &mut Model) {
    widgets::subtitle(ui, "Account");
    match &model.connection {
        Connection::SignedOut => {
            muted(ui, "You're not signed in.");
        }
        Connection::Connecting { .. } => {
            muted(ui, "Connecting to Steam…");
        }
        Connection::Online { account, .. } | Connection::Offline { account, .. } => {
            ui.label(format!("Signed in as {account}"));
            muted(
                ui,
                "Change how you appear to friends from the menu at the top right.",
            );
            if secondary(ui, "Sign out").clicked() {
                model.send(Command::SignOut);
            }
        }
    }
}
