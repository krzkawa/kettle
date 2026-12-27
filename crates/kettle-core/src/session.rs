//! A signed-in connection to Steam and the requests Kettle makes over it.

use crate::appinfo::AppInfo;
use crate::auth::Credentials;
use crate::community::{self, GroupMessage};
use crate::content::DepotKey;
use crate::storage::Status;
use anyhow::{Context, Result, bail};
use futures_util::{Stream, StreamExt, stream};
use std::future::ready;
use std::io::Read;
use std::pin::pin;
use std::time::Duration;
use steam_vent::{Connection, ConnectionError, ConnectionTrait, EResult, LoginError, ServerList};
use steam_vent_proto_steam::steammessages_chat_steamclient::CChatRoom_IncomingChatMessage_Notification;
use steam_vent_proto_steam::steammessages_clientserver::{
    CMsgClientGamesPlayed, cmsg_client_games_played::GamePlayed,
};
use steam_vent_proto_steam::steammessages_clientserver_2::*;
use steam_vent_proto_steam::steammessages_clientserver_appinfo::*;
use steam_vent_proto_steam::steammessages_clientserver_friends::*;
use steam_vent_proto_steam::steammessages_clientserver_login::CMsgClientLoggedOff;
use steam_vent_proto_steam::steammessages_contentsystem_steamclient::*;
use steam_vent_proto_steam::steammessages_friendmessages_steamclient::*;
use steam_vent_proto_steam::steammessages_player_steamclient::*;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const CHAT_TEXT: i32 = 1;

#[derive(Clone)]
pub struct Session {
    pub(crate) connection: Connection,
    pub(crate) http: reqwest::Client,
}

#[derive(Debug, Clone, Default)]
pub struct OwnedGame {
    pub id: u32,
    pub name: String,
    pub minutes_played: u32,
    pub minutes_recent: u32,
    /// Unix time, or 0 if never played.
    pub last_played: u32,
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    /// The other person in the conversation.
    pub friend: u64,
    pub mine: bool,
    pub text: String,
    pub time: u32,
    pub ordinal: u32,
}

#[derive(Debug, Clone)]
pub enum Event {
    Friends {
        ids: Vec<u64>,
        removed: Vec<u64>,
        /// People who have asked to be friends.
        requests: Vec<u64>,
        full: bool,
    },
    Personas(Vec<Persona>),
    Message(ChatMessage),
    GroupMessage(GroupMessage),
    Disconnected(String),
}

impl Session {
    pub async fn sign_in(http: &reqwest::Client, credentials: &Credentials) -> Result<Self> {
        let connect = async {
            let servers = ServerList::discover().await?;
            let connection =
                Connection::access(&servers, &credentials.account, &credentials.refresh_token)
                    .await?;
            anyhow::Ok(connection)
        };
        Self::connect(http, connect).await
    }

    /// Connect without an account. Enough for public information and the free
    /// tools and servers Steam lets anyone download.
    pub async fn anonymous(http: &reqwest::Client) -> Result<Self> {
        let connect = async {
            let servers = ServerList::discover().await?;
            anyhow::Ok(Connection::anonymous(&servers).await?)
        };
        Self::connect(http, connect).await
    }

    async fn connect(
        http: &reqwest::Client,
        connect: impl Future<Output = Result<Connection>>,
    ) -> Result<Self> {
        let mut connection = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .context("Steam took too long to answer")??;
        connection.set_timeout(Duration::from_secs(20));
        Ok(Session {
            connection,
            http: http.clone(),
        })
    }

    pub fn steam_id(&self) -> u64 {
        self.connection.steam_id().into()
    }

    pub async fn owned_games(&self) -> Result<Vec<OwnedGame>> {
        let response = self
            .connection
            .service_method(CPlayer_GetOwnedGames_Request {
                steamid: Some(self.steam_id()),
                include_appinfo: Some(true),
                include_played_free_games: Some(true),
                include_free_sub: Some(true),
                skip_unvetted_apps: Some(false),
                ..Default::default()
            })
            .await?;
        Ok(response
            .games
            .iter()
            .map(|g| OwnedGame {
                id: g.appid() as u32,
                name: g.name().to_owned(),
                minutes_played: g.playtime_forever().max(0) as u32,
                minutes_recent: g.playtime_2weeks().max(0) as u32,
                last_played: g.rtime_last_played(),
            })
            .collect())
    }

    /// Unlocked and total achievements.
    pub async fn achievements(&self, app: u32) -> Result<Option<(u32, u32)>> {
        let response = self
            .connection
            .service_method(CPlayer_GetAchievementsProgress_Request {
                steamid: Some(self.steam_id()),
                appids: vec![app],
                include_unvetted_apps: Some(true),
                ..Default::default()
            })
            .await?;
        Ok(response
            .achievement_progress
            .iter()
            .find(|p| p.appid() == app && p.total() > 0)
            .map(|p| (p.unlocked(), p.total())))
    }

    pub async fn app_info(&self, app: u32) -> Result<AppInfo> {
        let tokens: CMsgClientPICSAccessTokenResponse = self
            .connection
            .job(CMsgClientPICSAccessTokenRequest {
                appids: vec![app],
                ..Default::default()
            })
            .await?;
        let token = tokens
            .app_access_tokens
            .iter()
            .find(|t| t.appid() == app)
            .map(|t| t.access_token());

        let request = CMsgClientPICSProductInfoRequest {
            apps: vec![cmsg_client_picsproduct_info_request::AppInfo {
                appid: Some(app),
                access_token: token,
                ..Default::default()
            }],
            meta_data_only: Some(false),
            ..Default::default()
        };
        let mut responses = pin!(
            self.connection
                .job_multi::<_, CMsgClientPICSProductInfoResponse>(request)
        );
        while let Some(response) = responses.next().await {
            let response = response?;
            let Some(info) = response.apps.iter().find(|a| a.appid() == app) else {
                continue;
            };
            let text = if info.buffer().is_empty() && !response.http_host().is_empty() {
                // Large entries are served over HTTP instead.
                let url = format!(
                    "https://{}/appinfo/{app}/sha/{}.txt.gz",
                    response.http_host(),
                    hex::encode(info.sha())
                );
                let bytes = self.http.get(url).send().await?.error_for_status()?;
                let bytes = bytes.bytes().await?;
                let mut text = Vec::new();
                flate2::read::GzDecoder::new(&bytes[..])
                    .take(64 << 20)
                    .read_to_end(&mut text)?;
                text
            } else {
                info.buffer().to_vec()
            };
            return AppInfo::parse(app, &String::from_utf8_lossy(&text));
        }
        bail!("Steam has no information about app {app}")
    }

    /// Steam only hands out keys for content the account may use. `None` means
    /// this account can't.
    pub async fn depot_key(&self, app: u32, depot: u32) -> Result<Option<DepotKey>> {
        let response: CMsgClientGetDepotDecryptionKeyResponse = self
            .connection
            .job(CMsgClientGetDepotDecryptionKey {
                app_id: Some(app),
                depot_id: Some(depot),
                ..Default::default()
            })
            .await?;
        match EResult::from_result(response.eresult()) {
            Ok(()) => {}
            Err(EResult::AccessDenied | EResult::Blocked) => return Ok(None),
            Err(code) => bail!("Steam gave no key for depot {depot}: {code:?}"),
        }
        let key = response
            .depot_encryption_key()
            .try_into()
            .context("Steam returned a malformed depot key")?;
        Ok(Some(key))
    }

    pub async fn manifest_code(
        &self,
        app: u32,
        depot: u32,
        manifest: u64,
        branch: &str,
    ) -> Result<u64> {
        let response = self
            .connection
            .service_method(CContentServerDirectory_GetManifestRequestCode_Request {
                app_id: Some(app),
                depot_id: Some(depot),
                manifest_id: Some(manifest),
                app_branch: Some(branch.into()),
                ..Default::default()
            })
            .await?;
        match response.manifest_request_code() {
            0 => bail!("Steam refused access to depot {depot}"),
            code => Ok(code),
        }
    }

    /// HTTPS content servers near this connection, best first.
    pub async fn content_servers(&self, app: u32) -> Result<Vec<String>> {
        let response = self
            .connection
            .service_method(CContentServerDirectory_GetServersForSteamPipe_Request {
                cell_id: Some(self.connection.cell_id()),
                max_servers: Some(20),
                ..Default::default()
            })
            .await?;
        let mut servers: Vec<_> = response
            .servers
            .iter()
            .filter(|s| matches!(s.type_(), "SteamCache" | "CDN"))
            .filter(|s| !s.steam_china_only() && !s.use_as_proxy())
            .filter(|s| s.allowed_app_ids.is_empty() || s.allowed_app_ids.contains(&app))
            .filter(|s| matches!(s.https_support(), "mandatory" | "optional"))
            .collect();
        servers.sort_by(|a, b| a.weighted_load().total_cmp(&b.weighted_load()));
        let mut hosts: Vec<String> = Vec::new();
        for server in servers {
            let host = [server.vhost(), server.host()]
                .into_iter()
                .find(|h| !h.is_empty())
                .unwrap_or_default()
                .to_owned();
            if !host.is_empty() && !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        if hosts.is_empty() {
            bail!("Steam offered no content servers");
        }
        Ok(hosts)
    }

    pub async fn cdn_token(&self, app: u32, depot: u32, host: &str) -> Result<String> {
        let response = self
            .connection
            .service_method(CContentServerDirectory_GetCDNAuthToken_Request {
                app_id: Some(app),
                depot_id: Some(depot),
                host_name: Some(host.into()),
                ..Default::default()
            })
            .await?;
        Ok(response.token().to_owned())
    }

    /// Add a free game to the account.
    pub async fn add_free_game(&self, app: u32) -> Result<()> {
        let response: CMsgClientRequestFreeLicenseResponse = self
            .connection
            .job(CMsgClientRequestFreeLicense {
                appids: vec![app],
                ..Default::default()
            })
            .await?;
        if response.granted_appids.contains(&app) || !response.granted_packageids.is_empty() {
            Ok(())
        } else {
            bail!("Steam didn't add this game. It may not be free, or you may already own it.")
        }
    }

    pub async fn set_status(&self, status: Status) -> Result<()> {
        Ok(self
            .connection
            .send(CMsgClientChangeStatus {
                persona_state: Some(match status {
                    Status::Offline => 0,
                    Status::Online => 1,
                    Status::Away => 3,
                    Status::Invisible => 7,
                }),
                persona_set_by_user: Some(true),
                ..Default::default()
            })
            .await?)
    }

    /// Tell Steam what is running, for playtime and friends. Empty for nothing.
    pub async fn set_playing(&self, apps: &[u32]) -> Result<()> {
        Ok(self
            .connection
            .send_with_kind(
                CMsgClientGamesPlayed {
                    games_played: apps
                        .iter()
                        .map(|id| GamePlayed {
                            game_id: Some((*id).into()),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                },
                steam_vent_proto_steam::enums_clientserver::EMsg::k_EMsgClientGamesPlayed,
            )
            .await?)
    }

    pub async fn send_message(&self, friend: u64, text: &str) -> Result<ChatMessage> {
        let response = self
            .connection
            .service_method(CFriendMessages_SendMessage_Request {
                steamid: Some(friend),
                chat_entry_type: Some(CHAT_TEXT),
                message: Some(text.into()),
                contains_bbcode: Some(false),
                ..Default::default()
            })
            .await?;
        let filtered = response.modified_message();
        Ok(ChatMessage {
            friend,
            mine: true,
            text: if filtered.is_empty() { text } else { filtered }.to_owned(),
            time: response.server_timestamp(),
            ordinal: response.ordinal(),
        })
    }

    /// Recent messages with a friend, oldest first.
    pub async fn history(&self, friend: u64) -> Result<Vec<ChatMessage>> {
        let me = self.steam_id();
        let response = self
            .connection
            .service_method(CFriendMessages_GetRecentMessages_Request {
                steamid1: Some(me),
                steamid2: Some(friend),
                count: Some(50),
                bbcode_format: Some(false),
                ..Default::default()
            })
            .await?;
        let mut messages: Vec<_> = response
            .messages
            .iter()
            .map(|m| ChatMessage {
                friend,
                // The low half of a SteamID is the account number.
                mine: m.accountid() == me as u32,
                text: m.message().to_owned(),
                time: m.timestamp(),
                ordinal: m.ordinal(),
            })
            .collect();
        messages.sort_by_key(|m| (m.time, m.ordinal));
        Ok(messages)
    }

    pub async fn request_personas(&self, ids: &[u64]) -> Result<()> {
        // Name, presence, avatar, last seen and current game.
        const FIELDS: u32 = 1 | 2 | 16 | 64 | 256 | 4096;
        for batch in ids.chunks(100) {
            self.connection
                .send(CMsgClientRequestFriendData {
                    persona_state_requested: Some(FIELDS),
                    friends: batch.to_vec(),
                    ..Default::default()
                })
                .await?;
        }
        Ok(())
    }

    /// Everything Steam pushes to us. Ends after `Disconnected`.
    pub fn events(&self) -> impl Stream<Item = Event> + Send + use<> {
        let me = self.steam_id();
        let friends = self.connection.on::<CMsgClientFriendsList>();
        let personas = self.connection.on::<CMsgClientPersonaState>();
        let messages = self
            .connection
            .on_notification::<CFriendMessages_IncomingMessage_Notification>();
        let groups = self
            .connection
            .on_notification::<CChatRoom_IncomingChatMessage_Notification>();
        let logged_off = self.connection.on::<CMsgClientLoggedOff>();

        // Steam sends the friends list right after sign-in, often before
        // anyone is listening for it.
        let mut early = Vec::new();
        for raw in self.connection.take_unprocessed() {
            if let Ok(list) = raw.into_message::<CMsgClientFriendsList>() {
                early.push(friends_event(&list));
            }
        }

        let live = stream::select_all([
            friends
                .filter_map(async |m| m.ok().map(|m| friends_event(&m)))
                .boxed(),
            personas
                .filter_map(async |m| {
                    m.ok()
                        .map(|m| Event::Personas(m.friends.iter().map(persona).collect()))
                })
                .boxed(),
            messages
                .filter_map(move |m| ready(m.ok().and_then(|m| incoming(&m, me))))
                .boxed(),
            groups
                .filter_map(|m| ready(m.ok().and_then(|m| community::group_message(&m))))
                .boxed(),
            logged_off
                .filter_map(async |m| {
                    m.ok().map(|m| {
                        Event::Disconnected(match EResult::from_result(m.eresult()) {
                            Err(EResult::LoggedInElsewhere | EResult::LogonSessionReplaced) => {
                                "This account signed in somewhere else.".into()
                            }
                            _ => "Steam closed the connection.".into(),
                        })
                    })
                })
                .boxed(),
            self.watch_connection().boxed(),
        ]);
        stream::iter(early).chain(live)
    }

    /// The connection itself doesn't report a drop, so check on it regularly.
    fn watch_connection(&self) -> impl Stream<Item = Event> + Send + use<> {
        let session = self.clone();
        stream::once(async move {
            let mut failures = 0;
            loop {
                tokio::time::sleep(Duration::from_secs(if failures == 0 { 45 } else { 5 })).await;
                let ping = CContentServerDirectory_GetServersForSteamPipe_Request {
                    max_servers: Some(1),
                    ..Default::default()
                };
                match session.connection.service_method(ping).await {
                    Ok(_) => failures = 0,
                    Err(_) if failures == 0 => failures = 1,
                    Err(_) => return Event::Disconnected("Lost the connection to Steam.".into()),
                }
            }
        })
    }
}

/// Whether Steam turned down the saved sign-in itself, as opposed to the
/// network or Steam having a bad moment.
pub fn is_rejected(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<ConnectionError>() {
        Some(ConnectionError::AccessToken(_)) => true,
        Some(ConnectionError::LoginError(login)) => matches!(
            login,
            LoginError::InvalidCredentials
                | LoginError::UnavailableAccount
                | LoginError::InvalidSteamId
                | LoginError::Unknown(EResult::AccessDenied | EResult::Expired | EResult::Revoked)
        ),
        _ => false,
    }
}

fn friends_event(list: &CMsgClientFriendsList) -> Event {
    const ASKED_US: u32 = 2;
    const FRIEND: u32 = 3;
    let (mut ids, mut requests, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for entry in &list.friends {
        let id = entry.ulfriendid();
        // Groups share this list; individual accounts have type 1.
        if (id >> 52) & 0xF != 1 {
            continue;
        }
        match entry.efriendrelationship() {
            FRIEND => ids.push(id),
            ASKED_US => requests.push(id),
            _ => removed.push(id),
        }
    }
    Event::Friends {
        ids,
        removed,
        requests,
        full: !list.bincremental(),
    }
}

fn persona(friend: &cmsg_client_persona_state::Friend) -> Persona {
    let game_id = match friend.game_played_app_id() {
        0 => (friend.gameid() & 0xFF_FFFF) as u32,
        id => id,
    };
    let playing = friend.gameid() != 0 || game_id != 0;
    let avatar = hex::encode(friend.avatar_hash());
    Persona {
        steam_id: friend.friendid(),
        name: friend.player_name.clone().filter(|n| !n.trim().is_empty()),
        presence: match friend.persona_state() {
            0 | 7 => Presence::Offline,
            _ if playing => Presence::Playing,
            3 | 4 => Presence::Away,
            _ => Presence::Online,
        },
        game: friend.game_name.clone().filter(|n| !n.is_empty()),
        game_id,
        avatar: (avatar.len() == 40 && avatar.bytes().any(|b| b != b'0'))
            .then(|| format!("https://avatars.steamstatic.com/{avatar}_medium.jpg")),
    }
}

fn incoming(m: &CFriendMessages_IncomingMessage_Notification, me: u64) -> Option<Event> {
    if m.chat_entry_type() != CHAT_TEXT || m.steamid_friend() == me {
        return None;
    }
    let plain = m.message_no_bbcode();
    Some(Event::Message(ChatMessage {
        friend: m.steamid_friend(),
        // An echo is something we sent from another device.
        mine: m.local_echo(),
        text: if plain.is_empty() { m.message() } else { plain }.to_owned(),
        time: m.rtime32_server_timestamp(),
        ordinal: m.ordinal(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friends_list_leaves_out_groups_and_requests() {
        let person = 0x0110_0001_0000_0001;
        let friend = |id, relationship| cmsg_client_friends_list::Friend {
            ulfriendid: Some(id),
            efriendrelationship: Some(relationship),
            ..Default::default()
        };
        let list = CMsgClientFriendsList {
            friends: vec![
                friend(person, 3),
                friend(person + 1, 2),
                friend(person + 2, 0),
                friend(0x0170_0000_0000_0001, 3),
            ],
            ..Default::default()
        };
        let Event::Friends {
            ids,
            removed,
            requests,
            full,
        } = friends_event(&list)
        else {
            panic!("wrong event");
        };
        assert_eq!((ids, requests), (vec![person], vec![person + 1]));
        assert_eq!((removed, full), (vec![person + 2], true));
    }

    #[test]
    fn persona_presence() {
        let state = |state, game| {
            persona(&cmsg_client_persona_state::Friend {
                persona_state: Some(state),
                gameid: Some(game),
                ..Default::default()
            })
            .presence
        };
        assert_eq!(state(0, 400), Presence::Offline);
        assert_eq!(state(1, 400), Presence::Playing);
        assert_eq!(state(1, 0), Presence::Online);
        assert_eq!(state(3, 0), Presence::Away);
    }
}
