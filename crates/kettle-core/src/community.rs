//! People and what they make: friends, groups, achievements, the Workshop and
//! cloud saves.

use crate::content::manifest::safe_path;
use crate::session::{ChatMessage, Event, Session};
use anyhow::{Context, Result, bail};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use steam_vent::ConnectionTrait;
use steam_vent_proto_steam::steammessages_chat_steamclient::*;
use steam_vent_proto_steam::steammessages_cloud_steamclient::*;
use steam_vent_proto_steam::steammessages_player_steamclient::*;
use steam_vent_proto_steam::steammessages_publishedfile_steamclient::*;

/// Steam's id for an ordinary account, from its account number.
pub fn steam_id(account: u32) -> u64 {
    0x0110_0001_0000_0000 | u64::from(account)
}

#[derive(Debug, Clone, Default)]
pub struct Achievement {
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub unlocked: bool,
    /// Share of players who have it, such as "12.5".
    pub rarity: String,
}

#[derive(Debug, Clone, Default)]
pub struct FriendsWhoPlay {
    pub playing: Vec<u64>,
    /// With minutes played in the last two weeks.
    pub recent: Vec<(u64, u32)>,
    /// With minutes played in total.
    pub ever: Vec<(u64, u32)>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkshopItem {
    pub id: u64,
    pub title: String,
    pub summary: String,
    pub preview: Option<String>,
    pub subscribers: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Group {
    pub id: u64,
    pub name: String,
    pub members_online: u32,
    /// Id and name of each text channel.
    pub channels: Vec<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupMessage {
    pub group: u64,
    pub channel: u64,
    pub sender: u64,
    pub text: String,
    pub time: u32,
    pub ordinal: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CloudFile {
    pub name: String,
    pub size: u32,
    pub time: u64,
    sha: Vec<u8>,
}

impl Session {
    pub async fn achievement_list(&self, app: u32) -> Result<Vec<Achievement>> {
        let all = self
            .connection
            .service_method(CPlayer_GetGameAchievements_Request {
                appid: Some(app),
                language: Some("english".into()),
                ..Default::default()
            });
        // Despite the name, this lists everything the player has unlocked.
        let mine = self
            .connection
            .service_method(CPlayer_GetTopAchievementsForGames_Request {
                steamid: Some(self.steam_id()),
                language: Some("english".into()),
                max_achievements: Some(10_000),
                appids: vec![app],
                ..Default::default()
            });
        let (all, mine) = tokio::try_join!(all, mine)?;
        let unlocked: Vec<(&str, &str)> = mine
            .games
            .iter()
            .filter(|g| g.appid() == app)
            .flat_map(|g| &g.achievements)
            .map(|a| (a.name(), a.icon()))
            .collect();
        let mut list: Vec<_> = all
            .achievements
            .iter()
            .map(|a| {
                let got = unlocked.contains(&(a.localized_name(), a.icon()));
                let icon = if got { a.icon() } else { a.icon_gray() };
                Achievement {
                    name: a.localized_name().to_owned(),
                    description: if a.hidden() && !got {
                        "Hidden until you unlock it".into()
                    } else {
                        a.localized_desc().to_owned()
                    },
                    icon: (!icon.is_empty()).then(|| {
                        format!("https://shared.steamstatic.com/community_assets/images/apps/{app}/{icon}")
                    }),
                    unlocked: got,
                    rarity: a.player_percent_unlocked().to_owned(),
                }
            })
            .collect();
        list.sort_by_key(|a| !a.unlocked);
        Ok(list)
    }

    pub async fn friends_who_play(&self, app: u32) -> Result<FriendsWhoPlay> {
        let response = self
            .connection
            .service_method(CPlayer_GetFriendsGameplayInfo_Request {
                appid: Some(app),
                ..Default::default()
            })
            .await?;
        Ok(FriendsWhoPlay {
            playing: response.in_game.iter().map(|f| f.steamid()).collect(),
            recent: response
                .played_recently
                .iter()
                .map(|f| (f.steamid(), f.minutes_played()))
                .collect(),
            ever: response
                .played_ever
                .iter()
                .map(|f| (f.steamid(), f.minutes_played_forever()))
                .collect(),
        })
    }

    /// Private names the player has given friends.
    pub async fn nicknames(&self) -> Result<HashMap<u64, String>> {
        let response = self
            .connection
            .service_method(CPlayer_GetNicknameList_Request::default())
            .await?;
        Ok(response
            .nicknames
            .iter()
            .map(|n| (steam_id(n.accountid()), n.nickname().to_owned()))
            .collect())
    }

    /// Ask someone to be friends, or accept their request.
    pub async fn add_friend(&self, id: u64) -> Result<()> {
        let response = self
            .connection
            .service_method(CPlayer_AddFriend_Request {
                steamid: Some(id),
                ..Default::default()
            })
            .await?;
        if response.invite_sent() || response.friend_relationship() == 3 {
            Ok(())
        } else {
            bail!("Steam didn't send that friend request.")
        }
    }

    /// Remove a friend, or turn down their request.
    pub async fn remove_friend(&self, id: u64) -> Result<()> {
        self.connection
            .service_method(CPlayer_RemoveFriend_Request {
                steamid: Some(id),
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    pub async fn workshop_popular(&self, app: u32, search: &str) -> Result<Vec<WorkshopItem>> {
        // Ranked by trend, or by relevance when there's something to search for.
        let query_type = if search.is_empty() { 3 } else { 12 };
        let response = self
            .connection
            .service_method(CPublishedFile_QueryFiles_Request {
                query_type: Some(query_type),
                appid: Some(app),
                creator_appid: Some(app),
                numperpage: Some(24),
                page: Some(1),
                days: Some(90),
                search_text: (!search.is_empty()).then(|| search.into()),
                return_short_description: Some(true),
                return_previews: Some(true),
                ..Default::default()
            })
            .await?;
        Ok(workshop_items(&response.publishedfiledetails))
    }

    pub async fn workshop_subscribed(&self, app: u32) -> Result<Vec<WorkshopItem>> {
        let response = self
            .connection
            .service_method(CPublishedFile_GetUserFiles_Request {
                steamid: Some(self.steam_id()),
                appid: Some(app),
                numperpage: Some(100),
                page: Some(1),
                type_: Some("mysubscriptions".into()),
                return_short_description: Some(true),
                ..Default::default()
            })
            .await?;
        Ok(workshop_items(&response.publishedfiledetails))
    }

    pub async fn workshop_subscribe(&self, app: u32, item: u64, subscribe: bool) -> Result<()> {
        const SUBSCRIBED: u32 = 1;
        if subscribe {
            self.connection
                .service_method(CPublishedFile_Subscribe_Request {
                    publishedfileid: Some(item),
                    list_type: Some(SUBSCRIBED),
                    appid: Some(app as i32),
                    notify_client: Some(true),
                    ..Default::default()
                })
                .await?;
        } else {
            self.connection
                .service_method(CPublishedFile_Unsubscribe_Request {
                    publishedfileid: Some(item),
                    list_type: Some(SUBSCRIBED),
                    appid: Some(app as i32),
                    notify_client: Some(true),
                    ..Default::default()
                })
                .await?;
        }
        Ok(())
    }

    pub async fn groups(&self) -> Result<Vec<Group>> {
        let response = self
            .connection
            .service_method(CChatRoom_GetMyChatRoomGroups_Request::default())
            .await?;
        Ok(response
            .chat_room_groups
            .iter()
            .map(|pair| {
                let group = &pair.group_summary;
                Group {
                    id: group.chat_group_id(),
                    name: group.chat_group_name().to_owned(),
                    members_online: group.active_member_count(),
                    channels: group
                        .chat_rooms
                        .iter()
                        .map(|room| {
                            let name = match room.chat_name() {
                                "" => "Home",
                                name => name,
                            };
                            (room.chat_id(), name.to_owned())
                        })
                        .collect(),
                }
            })
            .collect())
    }

    pub async fn group_history(&self, group: u64, channel: u64) -> Result<Vec<GroupMessage>> {
        let response = self
            .connection
            .service_method(CChatRoom_GetMessageHistory_Request {
                chat_group_id: Some(group),
                chat_id: Some(channel),
                max_count: Some(50),
                ..Default::default()
            })
            .await?;
        let mut messages: Vec<_> = response
            .messages
            .iter()
            .filter(|m| !m.deleted() && !m.message().is_empty())
            .map(|m| GroupMessage {
                group,
                channel,
                sender: steam_id(m.sender()),
                text: m.message().to_owned(),
                time: m.server_timestamp(),
                ordinal: m.ordinal(),
            })
            .collect();
        messages.sort_by_key(|m| (m.time, m.ordinal));
        Ok(messages)
    }

    pub async fn send_to_group(
        &self,
        group: u64,
        channel: u64,
        text: &str,
    ) -> Result<GroupMessage> {
        let response = self
            .connection
            .service_method(CChatRoom_SendChatMessage_Request {
                chat_group_id: Some(group),
                chat_id: Some(channel),
                message: Some(text.into()),
                echo_to_sender: Some(false),
                ..Default::default()
            })
            .await?;
        let filtered = response.modified_message();
        Ok(GroupMessage {
            group,
            channel,
            sender: self.steam_id(),
            text: if filtered.is_empty() { text } else { filtered }.to_owned(),
            time: response.server_timestamp(),
            ordinal: response.ordinal(),
        })
    }

    pub async fn cloud_files(&self, app: u32) -> Result<Vec<CloudFile>> {
        const PERSISTED: i32 = 0;
        let response = self
            .connection
            .service_method(CCloud_GetAppFileChangelist_Request {
                appid: Some(app),
                synced_change_number: Some(0),
                ..Default::default()
            })
            .await?;
        Ok(response
            .files
            .iter()
            .filter(|f| f.persist_state.is_none_or(|s| s.value() == PERSISTED))
            .map(|f| {
                // Folders are listed once and referred to by position.
                let prefix = f
                    .path_prefix_index
                    .and_then(|i| response.path_prefixes.get(i as usize))
                    .map_or("", String::as_str);
                CloudFile {
                    name: format!("{prefix}{}", f.file_name()),
                    size: f.raw_file_size(),
                    time: f.time_stamp(),
                    sha: f.sha_file().to_vec(),
                }
            })
            .collect())
    }

    /// Copy every cloud save into a new folder. Nothing in the cloud, or in the
    /// game's own save folder, is changed.
    pub async fn copy_cloud_files(&self, app: u32, folder: &Path) -> Result<usize> {
        let files = self.cloud_files(app).await?;
        for file in &files {
            let path = folder.join(local_name(&file.name)?);
            let data = self
                .cloud_file(app, file)
                .await
                .with_context(|| format!("couldn't get {}", file.name))?;
            crate::write_atomically(&path, &data)?;
        }
        Ok(files.len())
    }

    async fn cloud_file(&self, app: u32, file: &CloudFile) -> Result<Vec<u8>> {
        let place = self
            .connection
            .service_method(CCloud_ClientFileDownload_Request {
                appid: Some(app),
                filename: Some(file.name.clone()),
                realm: Some(1),
                ..Default::default()
            })
            .await?;
        if place.encrypted() {
            bail!("Steam encrypted this file for the official client");
        }
        let mut request =
            self.http
                .get(format!("https://{}{}", place.url_host(), place.url_path()));
        for header in &place.request_headers {
            request = request.header(header.name(), header.value());
        }
        // These links are private, so keep them out of error messages.
        let response = request.send().await.map_err(reqwest::Error::without_url)?;
        let response = response
            .error_for_status()
            .map_err(reqwest::Error::without_url)?;
        let raw = response
            .bytes()
            .await
            .map_err(reqwest::Error::without_url)?;
        let data = if place.file_size() != place.raw_file_size() {
            let mut out = Vec::new();
            zip::ZipArchive::new(std::io::Cursor::new(&raw[..]))?
                .by_index(0)?
                .take(u64::from(place.raw_file_size()) + 1)
                .read_to_end(&mut out)?;
            out
        } else {
            raw.to_vec()
        };
        if Sha1::digest(&data).as_slice() != file.sha {
            bail!("the download was damaged");
        }
        Ok(data)
    }
}

/// Cloud paths start with a placeholder such as `%WinMyDocuments%`. Keep it as
/// an ordinary folder name.
fn local_name(name: &str) -> Result<PathBuf> {
    safe_path(&name.replace('%', ""))
}

fn workshop_items(details: &[PublishedFileDetails]) -> Vec<WorkshopItem> {
    details
        .iter()
        .filter(|d| d.result() == 1 && !d.banned())
        .map(|d| WorkshopItem {
            id: d.publishedfileid(),
            title: d.title().to_owned(),
            summary: d.short_description().to_owned(),
            preview: d.preview_url.clone().filter(|u| u.starts_with("https://")),
            subscribers: d.subscriptions(),
        })
        .collect()
}

pub(crate) fn group_message(m: &CChatRoom_IncomingChatMessage_Notification) -> Option<Event> {
    let text = match m.message_no_bbcode() {
        "" => m.message(),
        plain => plain,
    };
    (!text.is_empty()).then(|| {
        Event::GroupMessage(GroupMessage {
            group: m.chat_group_id(),
            channel: m.chat_id(),
            sender: m.steamid_sender(),
            text: text.to_owned(),
            time: m.timestamp(),
            ordinal: m.ordinal(),
        })
    })
}

/// A friend code is an account number; a SteamID is the full 17 digits.
pub fn parse_friend_code(text: &str) -> Option<u64> {
    let digits: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    let number: u64 = digits.parse().ok()?;
    match u32::try_from(number) {
        Ok(0) => None,
        Ok(account) => Some(steam_id(account)),
        Err(_) => (number >> 32 == 0x0110_0001).then_some(number),
    }
}

/// Whether two messages are the same one arriving twice.
pub fn same_message(a: &ChatMessage, b: &ChatMessage) -> bool {
    (a.time, a.ordinal, a.mine) == (b.time, b.ordinal, b.mine) && a.text == b.text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friend_codes() {
        assert_eq!(parse_friend_code(" 22202 "), Some(76_561_197_960_287_930));
        assert_eq!(
            parse_friend_code("76561197960287930"),
            Some(76_561_197_960_287_930)
        );
        for bad in ["", "0", "abc", "-5x", "99999999999", "18446744073709551616"] {
            assert_eq!(parse_friend_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn cloud_names_stay_in_their_folder() {
        assert_eq!(
            local_name("%WinMyDocuments%My Games/save.dat").unwrap(),
            Path::new("WinMyDocumentsMy Games").join("save.dat")
        );
        assert!(local_name("%Root%/../../x").is_err());
        assert!(local_name(".%%./x").is_err());
    }
}
