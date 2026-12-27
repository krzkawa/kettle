use super::DepotKey;
use super::chunk;
use super::manifest::{Chunk, Manifest};
use crate::session::Session;
use anyhow::{Context, Result, anyhow, bail};
use reqwest::StatusCode;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;

const ATTEMPTS: usize = 6;

/// Fetches content for one app, moving between servers when one misbehaves.
#[derive(Clone)]
pub struct Cdn {
    session: Session,
    http: reqwest::Client,
    app: u32,
    hosts: Arc<Vec<String>>,
    current: Arc<AtomicUsize>,
    tokens: Arc<Mutex<HashMap<(u32, usize), String>>>,
}

impl Cdn {
    pub async fn open(session: &Session, app: u32) -> Result<Self> {
        Ok(Cdn {
            hosts: Arc::new(session.content_servers(app).await?),
            session: session.clone(),
            http: reqwest::Client::builder()
                .user_agent("Valve/Steam HTTP Client 1.0")
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(30))
                .build()?,
            app,
            current: Arc::default(),
            tokens: Arc::default(),
        })
    }

    pub async fn manifest(
        &self,
        content_app: u32,
        depot: u32,
        manifest: u64,
        branch: &str,
        key: &DepotKey,
    ) -> Result<Manifest> {
        let code = self
            .session
            .manifest_code(content_app, depot, manifest, branch)
            .await?;
        let path = format!("depot/{depot}/manifest/{manifest}/5/{code}");
        let key = *key;
        self.fetch(depot, &path, move |data| {
            Manifest::from_zip(&data, &key, depot, manifest)
        })
        .await
        .with_context(|| format!("couldn't get the file list for depot {depot}"))
    }

    pub async fn chunk(&self, depot: u32, chunk: Chunk, key: &DepotKey) -> Result<Vec<u8>> {
        let path = format!("depot/{depot}/chunk/{}", hex::encode(chunk.sha));
        let key = *key;
        self.fetch(depot, &path, move |data| {
            chunk::unpack(&data, &key, chunk.size, &chunk.sha)
        })
        .await
        .context("couldn't download part of the game")
    }

    /// Download and decode, retrying elsewhere if either step fails.
    async fn fetch<T: Send + 'static>(
        &self,
        depot: u32,
        path: &str,
        decode: impl Fn(Vec<u8>) -> Result<T> + Clone + Send + 'static,
    ) -> Result<T> {
        let mut last = anyhow!("no attempt was made");
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
            }
            let server = self.current.load(Ordering::Relaxed);
            let result = match self.get(server % self.hosts.len(), depot, path).await {
                Ok(data) => {
                    let decode = decode.clone();
                    tokio::task::spawn_blocking(move || decode(data)).await?
                }
                Err(error) => Err(error),
            };
            match result {
                Ok(value) => return Ok(value),
                Err(error) => {
                    tracing::debug!(%error, attempt, "content request failed");
                    last = error;
                    // Only the first failure moves everyone off this server.
                    let _ = self.current.compare_exchange(
                        server,
                        server + 1,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    );
                }
            }
        }
        Err(last)
    }

    async fn get(&self, server: usize, depot: u32, path: &str) -> Result<Vec<u8>> {
        let host = &self.hosts[server];
        let token = self.tokens.lock().await.get(&(depot, server)).cloned();
        let had_token = token.is_some();
        let mut response = self.request(host, path, token.as_deref()).await?;
        if response.status() == StatusCode::FORBIDDEN && !had_token {
            let token = self.session.cdn_token(self.app, depot, host).await?;
            response = self.request(host, path, Some(&token)).await?;
            self.tokens.lock().await.insert((depot, server), token);
        }
        if !response.status().is_success() {
            // Let an expired token be replaced next time.
            self.tokens.lock().await.remove(&(depot, server));
            bail!("content server answered with {}", response.status());
        }
        Ok(response
            .bytes()
            .await
            .map_err(reqwest::Error::without_url)?
            .to_vec())
    }

    async fn request(
        &self,
        host: &str,
        path: &str,
        token: Option<&str>,
    ) -> Result<reqwest::Response> {
        self.http
            .get(format!(
                "https://{host}/{path}{}",
                token.unwrap_or_default()
            ))
            .send()
            .await
            // The URL can carry an access token, so keep it out of errors.
            .map_err(|e| e.without_url().into())
    }
}
