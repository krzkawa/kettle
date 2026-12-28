//! What Kettle does behind its interface: talking to Aurelia, which does the
//! Steam work, and reading Steam's public store.

pub mod appinfo;
pub mod engine;
pub mod kv;
pub mod launch;
pub mod official;
mod paths;
mod platform;
pub mod session;
pub mod steam;
pub mod storage;
pub mod store;
mod webapi;

pub use appinfo::AppInfo;
pub use engine::Engine;
pub use official::OfficialSteam;
pub use platform::Os;
pub use session::Session;
pub use storage::Settings;

use anyhow::{Context, Result};
use std::path::Path;
use std::time::Duration;

pub use reqwest::Client as HttpClient;

pub fn http_client() -> HttpClient {
    reqwest::Client::builder()
        .user_agent(concat!("Kettle/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("the TLS backend is compiled in")
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Replace a file in one step, so a crash can't leave half of it behind.
pub(crate) fn write_atomically(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("no folder to write to")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("couldn't create {}", parent.display()))?;
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, data)
        .and_then(|()| std::fs::rename(&temporary, path))
        .with_context(|| format!("couldn't write {}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_sizes() {
        assert_eq!(super::format_bytes(999), "999 B");
        assert_eq!(super::format_bytes(1_500_000), "1.5 MB");
        assert_eq!(super::format_bytes(123_000_000_000), "123 GB");
    }
}
