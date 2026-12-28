//! What Kettle asks Aurelia for, in Kettle's own terms.

use crate::engine::Engine;
use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Account {
    pub steam_id: u64,
    pub account_name: String,
    #[serde(default)]
    pub persona_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Game {
    #[serde(rename = "app_id")]
    pub id: u32,
    pub name: String,
    pub playtime_forever_minutes: Option<u32>,
    /// Unix time.
    pub last_played: Option<u32>,
    pub is_installed: bool,
    pub install_path: Option<PathBuf>,
    pub update_available: bool,
    pub active_branch: String,
    pub is_owned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Presence {
    Playing,
    Online,
    Away,
    #[default]
    Offline,
}

#[derive(Debug, Clone, Default)]
pub struct Persona {
    pub steam_id: u64,
    pub name: Option<String>,
    pub presence: Presence,
    pub game: Option<String>,
    pub game_id: u32,
    pub avatar: Option<String>,
    /// They asked to be friends and are waiting for an answer.
    pub asking: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub mine: bool,
    pub text: String,
    pub time: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Achievement {
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub unlocked: bool,
    /// Share of players who have it.
    pub rarity: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CloudFile {
    pub filename: String,
    pub size: u64,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Default)]
pub struct WorkshopItem {
    pub id: u64,
    pub title: String,
    pub summary: String,
    pub preview: Option<String>,
    pub installed: bool,
    pub subscribed: bool,
    pub outdated: bool,
}

impl Engine {
    pub async fn account(&self) -> Result<Account> {
        self.ask(&["account"]).await
    }

    pub async fn games(&self) -> Result<Vec<Game>> {
        self.ask(&["list", "--check-updates"]).await
    }

    pub async fn friends(&self) -> Result<Vec<Persona>> {
        let list: Vec<Value> = self.ask(&["friends", "list"]).await?;
        Ok(list.iter().filter_map(persona).collect())
    }

    pub async fn history(&self, friend: u64) -> Result<Vec<ChatMessage>> {
        #[derive(Deserialize)]
        struct Line {
            from_self: bool,
            message: String,
            timestamp: u32,
        }
        let friend = friend.to_string();
        let mut lines: Vec<Line> = self
            .ask(&["chat", "history", &friend, "--count", "50"])
            .await?;
        lines.sort_by_key(|l| l.timestamp);
        Ok(lines
            .into_iter()
            .map(|l| ChatMessage {
                mine: l.from_self,
                text: l.message,
                time: l.timestamp,
            })
            .collect())
    }

    pub async fn send_message(&self, friend: u64, text: &str) -> Result<()> {
        // After the double dash nothing in the message can be taken as an option.
        self.ask::<Value>(&["chat", "send", &friend.to_string(), "--", text])
            .await?;
        Ok(())
    }

    pub async fn achievements(&self, app: u32) -> Result<Vec<Achievement>> {
        let answer: Value = self.ask(&["achievements", &app.to_string()]).await?;
        let mut list: Vec<_> = items(&answer, "achievements").map(achievement).collect();
        list.sort_by_key(|a| !a.unlocked);
        Ok(list)
    }

    pub async fn cloud_files(&self, app: u32) -> Result<Vec<CloudFile>> {
        #[derive(Deserialize)]
        struct Answer {
            files: Vec<CloudFile>,
        }
        let answer: Answer = self.ask(&["cloud", "list", &app.to_string()]).await?;
        Ok(answer.files)
    }

    /// Popular items, or matches for a search, with what's already here first.
    pub async fn workshop(&self, app: u32, search: &str) -> Result<Vec<WorkshopItem>> {
        let app = app.to_string();
        let mut arguments = vec!["workshop", "browse", &app, "--count", "30"];
        if !search.is_empty() {
            arguments.extend(["--sort", "text", "--search", search]);
        }
        let status = ["workshop", "status", &app];
        let (found, status) =
            tokio::join!(self.ask::<Value>(&arguments), self.ask::<Value>(&status));
        let found = found?;
        let status = status.unwrap_or_default();
        Ok(merge(items(&status, "items"), items(&found, "items")))
    }
}

fn items<'a>(answer: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> + use<'a> {
    answer[name].as_array().into_iter().flatten()
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_owned()
}

fn secure_link(value: &Value, name: &str) -> Option<String> {
    let link = value[name].as_str()?;
    link.starts_with("https://").then(|| link.to_owned())
}

fn merge<'a>(
    here: impl Iterator<Item = &'a Value>,
    found: impl Iterator<Item = &'a Value>,
) -> Vec<WorkshopItem> {
    let mut list: Vec<WorkshopItem> = here
        .filter_map(|item| {
            Some(WorkshopItem {
                id: item["id"].as_u64()?,
                title: text(item, "title"),
                installed: item["installed"].as_bool().unwrap_or(false),
                subscribed: item["subscribed"].as_bool().unwrap_or(false),
                outdated: item["update_available"].as_bool().unwrap_or(false),
                ..WorkshopItem::default()
            })
        })
        .collect();
    for item in found {
        let Some(id) = item["id"].as_u64() else {
            continue;
        };
        let (summary, preview) = (
            text(item, "short_description"),
            secure_link(item, "preview_url"),
        );
        if let Some(known) = list.iter_mut().find(|i| i.id == id) {
            (known.summary, known.preview) = (summary, preview);
        } else {
            list.push(WorkshopItem {
                id,
                title: text(item, "title"),
                summary,
                preview,
                ..WorkshopItem::default()
            });
        }
    }
    list
}

fn achievement(value: &Value) -> Achievement {
    let unlocked = value["unlocked"].as_bool().unwrap_or(false);
    let secret = !value["visible"].as_bool().unwrap_or(true) && !unlocked;
    let icon = if unlocked {
        "image_url_unlocked"
    } else {
        "image_url_locked"
    };
    Achievement {
        name: text(value, "name"),
        description: if secret {
            "Hidden until you unlock it".into()
        } else {
            text(value, "description")
        },
        icon: secure_link(value, icon),
        unlocked,
        rarity: value["rarity"].as_f64(),
    }
}

fn persona(value: &Value) -> Option<Persona> {
    const ASKED_US: u64 = 2;
    const FRIEND: u64 = 3;
    let relationship = value["relationship"].as_u64()?;
    if relationship != FRIEND && relationship != ASKED_US {
        return None;
    }
    let game_id = value["game_app_id"].as_u64().unwrap_or(0) as u32;
    let game = Some(text(value, "game_name")).filter(|n| !n.is_empty());
    let avatar = text(value, "avatar_hash");
    let real = avatar.len() == 40
        && avatar.bytes().all(|b| b.is_ascii_hexdigit())
        && avatar.bytes().any(|b| b != b'0');
    Some(Persona {
        steam_id: value["steam_id"].as_u64()?,
        name: Some(text(value, "persona_name")).filter(|n| !n.trim().is_empty()),
        presence: match value["persona_state"].as_u64().unwrap_or(0) {
            0 | 7 => Presence::Offline,
            _ if game_id != 0 || game.is_some() => Presence::Playing,
            3 | 4 => Presence::Away,
            _ => Presence::Online,
        },
        game,
        game_id,
        avatar: real.then(|| format!("https://avatars.steamstatic.com/{avatar}_medium.jpg")),
        asking: relationship == ASKED_US,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_friends() {
        let read = |relationship, state, game| {
            persona(&json!({
                "steam_id": 5, "relationship": relationship, "persona_name": "Wren",
                "persona_state": state, "game_app_id": game, "avatar_hash": "../../x",
            }))
        };
        assert_eq!(read(3, 1, 0).unwrap().presence, Presence::Online);
        assert_eq!(read(3, 1, 620).unwrap().presence, Presence::Playing);
        assert_eq!(read(3, 0, 620).unwrap().presence, Presence::Offline);
        assert!(read(2, 0, 0).unwrap().asking);
        assert!(read(5, 1, 0).is_none(), "ignored people aren't friends");
        assert!(read(3, 1, 0).unwrap().avatar.is_none());
    }

    #[test]
    fn workshop_items_are_listed_once() {
        let here = [json!({"id": 1, "title": "Lamp", "installed": true, "subscribed": true})];
        let found = [
            json!({"id": 1, "title": "Lamp", "short_description": "Bright", "preview_url": "http://x"}),
            json!({"id": 2, "title": "Rug"}),
        ];
        let list = merge(here.iter(), found.iter());
        assert_eq!(list.len(), 2);
        assert!(list[0].installed && list[0].summary == "Bright" && list[0].preview.is_none());
        assert!(!list[1].installed);
    }

    #[test]
    fn a_library_with_missing_details_still_loads() {
        let games: Vec<Game> = serde_json::from_value(json!([
            {"app_id": 7, "name": "Orchard", "is_owned": true, "last_played": null, "something_new": 1}
        ]))
        .unwrap();
        assert!(games[0].is_owned && games[0].last_played.is_none());
    }
}
