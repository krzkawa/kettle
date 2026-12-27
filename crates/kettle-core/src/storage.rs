//! Settings on disk, and the sign-in token in the system's password store.

use crate::auth::Credentials;
use crate::write_atomically;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    pub appear_online: bool,
    /// Extra launch arguments by app id.
    pub arguments: BTreeMap<u32, String>,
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
            theme: Theme::System,
            appear_online: true,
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
}
