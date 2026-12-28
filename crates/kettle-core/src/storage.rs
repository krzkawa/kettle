//! Kettle's own settings. The sign-in is Aurelia's to keep.

use crate::write_atomically;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub library: PathBuf,
    /// Steam's name for the game language, such as `english` or `polish`.
    pub language: String,
    /// Two-letter country for store prices.
    pub country: String,
    pub theme: Theme,
    /// Smallest width of a cover in the library.
    pub cover_width: u32,
    pub status: Status,
    /// Bytes per second, or 0 for no limit.
    pub speed_limit: u64,
    /// Sync cloud saves before and after playing.
    pub sync_saves: bool,
    /// Signing out hasn't finished clearing the browser yet.
    pub clear_browser: bool,
    pub favourites: BTreeSet<u32>,
    pub hidden: BTreeSet<u32>,
    /// The player's own groups of games.
    pub collections: BTreeMap<String, BTreeSet<u32>>,
    /// Programs from outside Steam.
    pub shortcuts: BTreeMap<u32, Shortcut>,
    /// Whether a game uses the official Steam app. Missing means automatic.
    pub steam_use: BTreeMap<u32, SteamUse>,
    /// Extra arguments for programs from outside Steam.
    pub arguments: BTreeMap<u32, String>,
}

/// How a game relates to the official Steam app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SteamUse {
    /// Start without it, and offer it if that doesn't work.
    #[default]
    Automatic,
    Always,
    Never,
}

/// How the player appears to friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Online,
    Offline,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shortcut {
    pub name: String,
    pub program: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            library: dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("Games")
                .join("Kettle"),
            language: "english".into(),
            country: "US".into(),
            theme: Theme::Dark,
            cover_width: 138,
            status: Status::Online,
            speed_limit: 0,
            sync_saves: true,
            clear_browser: false,
            favourites: BTreeSet::new(),
            hidden: BTreeSet::new(),
            collections: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            steam_use: BTreeMap::new(),
            arguments: BTreeMap::new(),
        }
    }
}

fn settings_path() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("this system has no settings folder")?
        .join("Kettle")
        .join("settings.json"))
}

impl Settings {
    pub fn steam_use(&self, app: u32) -> SteamUse {
        self.steam_use.get(&app).copied().unwrap_or_default()
    }

    pub fn set_steam_use(&mut self, app: u32, choice: SteamUse) {
        if choice == SteamUse::Automatic {
            self.steam_use.remove(&app);
        } else {
            self.steam_use.insert(app, choice);
        }
    }

    /// Add a program from outside Steam and return its id. These ids have the
    /// top bit set, which no Steam app does.
    pub fn add_shortcut(&mut self, name: &str, program: PathBuf) -> u32 {
        const FIRST: u32 = 1 << 31;
        let id = self.shortcuts.keys().last().map_or(FIRST, |id| id + 1);
        let name = name.to_owned();
        self.shortcuts.insert(id, Shortcut { name, program });
        id
    }

    /// Missing or unreadable settings fall back to the defaults.
    pub fn load() -> Self {
        settings_path()
            .ok()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        write_atomically(&settings_path()?, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_from_an_older_version_still_load() {
        let settings: Settings = serde_json::from_str(r#"{"language":"polish"}"#).unwrap();
        assert_eq!(settings.language, "polish");
        assert_eq!(settings.country, Settings::default().country);
    }

    #[test]
    fn shortcuts_get_their_own_ids() {
        let mut settings = Settings::default();
        let first = settings.add_shortcut("One", "/bin/one".into());
        let second = settings.add_shortcut("Two", "/bin/two".into());
        assert!(first >= 1 << 31 && second != first);
        let saved = serde_json::to_vec(&settings).unwrap();
        assert_eq!(
            serde_json::from_slice::<Settings>(&saved).unwrap(),
            settings
        );
    }
}
