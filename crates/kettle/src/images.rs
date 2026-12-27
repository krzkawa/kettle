//! Artwork: downloaded once, cached on disk, and kept in memory while in use.

use anyhow::{Context as _, Result};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use kettle_core::HttpClient;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

const MAX_IN_MEMORY: usize = 300;
const MAX_BYTES: usize = 16 << 20;
const MAX_SIDE: u32 = 4096;

enum Slot {
    Loading,
    Ready { texture: TextureHandle, used: u64 },
    Failed,
}

pub struct Images {
    slots: HashMap<String, Slot>,
    loader: Option<Loader>,
    sender: mpsc::Sender<(String, Option<TextureHandle>)>,
    receiver: mpsc::Receiver<(String, Option<TextureHandle>)>,
}

#[derive(Clone)]
struct Loader {
    ctx: egui::Context,
    http: HttpClient,
    runtime: Handle,
    limit: Arc<Semaphore>,
    cache: Option<PathBuf>,
}

impl Images {
    /// Without a runtime nothing is ever fetched and placeholders are shown.
    pub fn new(ctx: &egui::Context, runtime: Option<Handle>) -> Self {
        let (sender, receiver) = mpsc::channel();
        Images {
            slots: HashMap::new(),
            loader: runtime.map(|runtime| Loader {
                ctx: ctx.clone(),
                http: kettle_core::http_client(),
                runtime,
                limit: Arc::new(Semaphore::new(8)),
                cache: dirs::cache_dir().map(|d| d.join("Kettle").join("images")),
            }),
            sender,
            receiver,
        }
    }

    /// Call once per frame.
    pub fn collect(&mut self, frame: u64) {
        while let Ok((url, texture)) = self.receiver.try_recv() {
            let slot = texture.map_or(Slot::Failed, |texture| Slot::Ready {
                texture,
                used: frame,
            });
            self.slots.insert(url, slot);
        }
        let mut ages: Vec<u64> = self
            .slots
            .values()
            .filter_map(|s| match s {
                Slot::Ready { used, .. } => Some(*used),
                _ => None,
            })
            .collect();
        if ages.len() > MAX_IN_MEMORY {
            ages.sort_unstable();
            let cutoff = ages[ages.len() - MAX_IN_MEMORY];
            // Never drop something drawn in the last frame.
            self.slots.retain(|_, s| match s {
                Slot::Ready { used, .. } => *used >= cutoff || *used + 1 >= frame,
                _ => true,
            });
        }
    }

    pub fn get(&mut self, url: &str, frame: u64) -> Option<TextureHandle> {
        match self.slots.get_mut(url) {
            Some(Slot::Ready { texture, used }) => {
                *used = frame;
                return Some(texture.clone());
            }
            Some(_) => return None,
            None => {}
        }
        let loader = self.loader.clone()?;
        self.slots.insert(url.to_owned(), Slot::Loading);
        let (url, sender) = (url.to_owned(), self.sender.clone());
        loader.runtime.clone().spawn(async move {
            let result = loader.load(&url).await;
            if let Err(error) = &result {
                tracing::debug!(%error, url, "couldn't load an image");
            }
            let _ = sender.send((url, result.ok()));
            loader.ctx.request_repaint();
        });
        None
    }
}

impl Loader {
    async fn load(&self, url: &str) -> Result<TextureHandle> {
        let _permit = self.limit.acquire().await?;
        let file = self
            .cache
            .as_ref()
            .map(|dir| dir.join(hex::encode(Sha1::digest(url))));
        let cached = match &file {
            Some(file) => tokio::fs::read(file).await.ok(),
            None => None,
        };
        let fresh = cached.is_none();
        let bytes = match cached {
            Some(bytes) => bytes,
            None => {
                let response = self.http.get(url).send().await?.error_for_status()?;
                if response.content_length().unwrap_or(0) > MAX_BYTES as u64 {
                    anyhow::bail!("image is too large");
                }
                response.bytes().await?.to_vec()
            }
        };
        let decoded = {
            let bytes = bytes.clone();
            tokio::task::spawn_blocking(move || decode(&bytes)).await?
        };
        let image = match decoded {
            Ok(image) => image,
            Err(error) => {
                // Don't keep a damaged file around.
                if let Some(file) = &file {
                    let _ = tokio::fs::remove_file(file).await;
                }
                return Err(error);
            }
        };
        if let Some(file) = file.filter(|_| fresh) {
            if let Some(dir) = file.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(file, &bytes).await;
        }
        Ok(self.ctx.load_texture(url, image, TextureOptions::LINEAR))
    }
}

fn decode(bytes: &[u8]) -> Result<ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let image = reader.decode().context("not a usable image")?.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_images() {
        assert!(decode(b"").is_err());
        assert!(decode(b"\xff\xd8\xff garbage").is_err());
        assert!(decode(include_bytes!("../assets/icon.png")).is_ok());
    }
}
