//! Public details about apps, straight from Steam without an account.

use crate::HttpClient;
use crate::appinfo::AppInfo;
use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use std::io::Read;
use std::pin::pin;
use std::time::Duration;
use steam_vent::{Connection, ConnectionTrait, ServerList};
use steam_vent_proto_steam::steammessages_clientserver_appinfo::*;

#[derive(Clone)]
pub struct Session {
    connection: Connection,
    http: HttpClient,
}

impl Session {
    pub async fn anonymous(http: &HttpClient) -> Result<Self> {
        let connect = async {
            let servers = ServerList::discover().await?;
            anyhow::Ok(Connection::anonymous(&servers).await?)
        };
        let mut connection = tokio::time::timeout(Duration::from_secs(30), connect)
            .await
            .context("Steam took too long to answer")??;
        connection.set_timeout(Duration::from_secs(20));
        Ok(Session {
            connection,
            http: http.clone(),
        })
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
}
