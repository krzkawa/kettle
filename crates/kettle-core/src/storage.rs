//! Settings on disk, and the sign-in token in the system's password store.

use crate::appinfo::PUBLIC;
use crate::auth::Credentials;
use crate::write_atomically;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const KEYRING_SERVICE: &str = "kettle-steam-client";
const KEYRING_USER: &str = "sign-in";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub library: PathBuf,
    /// Steam's name for the game language, such as `english` or `polish`.
    pub language: String,
    /// Two-letter country for store prices.
    pub country: String,
    /// Runs Windows games on other systems, for example `wine`.
    pub runner: String,
    pub theme: Theme,
    /// Smallest width of a cover in the library.
    pub cover_width: u32,
    pub status: Status,
    /// Bytes per second, or 0 for no limit.
    pub speed_limit: u64,
    pub favourites: BTreeSet<u32>,
    pub hidden: BTreeSet<u32>,
    /// The player's own groups of games.
    pub collections: BTreeMap<String, BTreeSet<u32>>,
    /// Chosen branch by app id, where it isn't the public one.
    pub branches: BTreeMap<u32, String>,
    /// Compatibility command by app id, where it differs from `runner`.
    pub runners: BTreeMap<u32, String>,
    /// Programs from outside Steam.
    pub shortcuts: BTreeMap<u32, Shortcut>,
    /// Extra launch arguments by app id.
    pub arguments: BTreeMap<u32, String>,
}

/// How the player appears to friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Online,
    Away,
    Invisible,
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
            library: dirs::data_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("Kettle"),
            language: "english".into(),
            country: "US".into(),
            runner: String::new(),
            theme: Theme::Dark,
            cover_width: 138,
            status: Status::Online,
            speed_limit: 0,
            favourites: BTreeSet::new(),
            hidden: BTreeSet::new(),
            collections: BTreeMap::new(),
            branches: BTreeMap::new(),
            runners: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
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
    pub fn branch(&self, app: u32) -> &str {
        self.branches.get(&app).map_or(PUBLIC, String::as_str)
    }

    pub fn runner_for(&self, app: u32) -> &str {
        self.runners.get(&app).unwrap_or(&self.runner).trim()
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

fn entry() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)?)
}

pub fn load_credentials() -> Option<Credentials> {
    serde_json::from_slice(&entry().ok()?.get_secret().ok()?).ok()
}

/// Fails if the system has no password store. The token is never written to a
/// plain file instead.
pub fn save_credentials(credentials: &Credentials) -> Result<()> {
    entry()?
        .set_secret(&serde_json::to_vec(credentials)?)
        .context("couldn't save the sign-in to the system's password store")
}

pub fn forget_credentials() -> Result<()> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.into()),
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
