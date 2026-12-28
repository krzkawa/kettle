//! The official Steam client, for games that need it. It's started quietly
//! before such a game and closed again once nothing needs it.
//!
//! Only a client that Kettle started is ever closed. One that was already open
//! belongs to the player.

use crate::Os;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::process::Command;

/// The commands that work the client on this computer.
#[derive(Debug, Clone)]
struct Client {
    start: Vec<String>,
    stop: Vec<String>,
    /// Succeeds while the client is running.
    check: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct Timing {
    /// Left open this long after the last game, so saves can finish uploading
    /// and starting another game doesn't mean waiting for it again.
    grace: Duration,
    starting: Duration,
    stopping: Duration,
    poll: Duration,
}

const TIMING: Timing = Timing {
    grace: Duration::from_secs(20),
    starting: Duration::from_secs(60),
    stopping: Duration::from_secs(45),
    poll: Duration::from_millis(500),
};

#[derive(Debug, Default)]
struct State {
    games: usize,
    started_by_us: bool,
}

#[derive(Debug, Clone)]
pub struct OfficialSteam {
    client: Option<Client>,
    timing: Timing,
    state: Arc<Mutex<State>>,
    /// Starting and stopping happen one at a time.
    busy: Arc<tokio::sync::Mutex<()>>,
}

impl OfficialSteam {
    pub fn find() -> Self {
        Self::with(find_client(), TIMING)
    }

    fn with(client: Option<Client>, timing: Timing) -> Self {
        OfficialSteam {
            client,
            timing,
            state: Arc::default(),
            busy: Arc::default(),
        }
    }

    pub fn is_installed(&self) -> bool {
        self.client.is_some()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Make sure the client is running for a game that's about to start. Every
    /// success must be followed by one [`Self::done`].
    pub async fn need(&self) -> Result<()> {
        let client = self.client.as_ref().context(
            "This game is set to use the official Steam app, which isn't installed. Get it from store.steampowered.com/about",
        )?;
        // Counted first, so a close that's waiting sees that it's needed.
        self.state().games += 1;
        let _one_at_a_time = self.busy.lock().await;
        let result = async {
            if succeeds(&client.check).await {
                return Ok(());
            }
            if !succeeds(&client.start).await {
                bail!("The official Steam app didn't start.");
            }
            self.state().started_by_us = true;
            if !self.wait_until(true, client, self.timing.starting).await {
                bail!("The official Steam app took too long to start.");
            }
            Ok(())
        };
        let result = result.await;
        if result.is_err() {
            self.state().games -= 1;
        }
        result
    }

    /// A game has ended. Closes the client if nothing else needs it; returns
    /// whether it did.
    pub async fn done(&self) -> bool {
        {
            let mut state = self.state();
            state.games = state.games.saturating_sub(1);
            if state.games > 0 || !state.started_by_us {
                return false;
            }
        }
        tokio::time::sleep(self.timing.grace).await;
        self.close().await
    }

    /// Close it now if Kettle started it and no game needs it.
    pub async fn close(&self) -> bool {
        let Some(client) = &self.client else {
            return false;
        };
        let _one_at_a_time = self.busy.lock().await;
        {
            let state = self.state();
            if state.games > 0 || !state.started_by_us {
                return false;
            }
        }
        // Asking a client that has already gone would open it again.
        if succeeds(&client.check).await {
            succeeds(&client.stop).await;
            if !self.wait_until(false, client, self.timing.stopping).await {
                tracing::warn!("the official Steam app is taking its time to close");
                return false;
            }
        }
        self.state().started_by_us = false;
        true
    }

    async fn wait_until(&self, running: bool, client: &Client, limit: Duration) -> bool {
        let wait = async {
            while succeeds(&client.check).await != running {
                tokio::time::sleep(self.timing.poll).await;
            }
        };
        tokio::time::timeout(limit, wait).await.is_ok()
    }
}

/// Run a command to its end and say whether it worked.
async fn succeeds(command: &[String]) -> bool {
    let Some((program, arguments)) = command.split_first() else {
        return false;
    };
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // no console window
    command.status().await.is_ok_and(|s| s.success())
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

fn find_client() -> Option<Client> {
    match Os::current() {
        Os::Macos => {
            let home = dirs::home_dir().unwrap_or_default();
            let places = [PathBuf::from("/Applications"), home.join("Applications")];
            let app = places
                .iter()
                .map(|p| p.join("Steam.app"))
                .find(|p| p.is_dir())?;
            let app = app.to_string_lossy();
            Some(Client {
                // -g keeps it behind whatever the player is looking at.
                start: words(&["/usr/bin/open", "-g", "-a", &app, "--args", "-silent"]),
                stop: words(&["/usr/bin/open", "-g", "steam://exit"]),
                check: words(&["/usr/bin/pgrep", "-x", "steam_osx"]),
            })
        }
        Os::Windows => {
            let program = ["ProgramFiles(x86)", "ProgramFiles"]
                .iter()
                .filter_map(std::env::var_os)
                .map(|p| Path::new(&p).join("Steam").join("steam.exe"))
                .chain(registered())
                .find(|p| p.is_file())?;
            let program = program.to_string_lossy().into_owned();
            // `start` returns at once instead of lasting as long as Steam does.
            let run = |word: &str| words(&["cmd", "/c", "start", "", &program, word]);
            Some(Client {
                start: run("-silent"),
                stop: run("-shutdown"),
                check: words(&[
                    "cmd",
                    "/c",
                    "tasklist /NH /FI \"IMAGENAME eq steam.exe\" | find /I \"steam.exe\"",
                ]),
            })
        }
        Os::Linux => {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let has = |name: &str| std::env::split_paths(&path).any(|p| p.join(name).is_file());
            let flatpak = [
                dirs::home_dir().map(|h| h.join(".local/share/flatpak")),
                Some("/var/lib/flatpak".into()),
            ]
            .into_iter()
            .flatten()
            .any(|p| p.join("app/com.valvesoftware.Steam").is_dir());
            let steam = if has("steam") {
                "steam"
            } else if flatpak && has("flatpak") {
                "flatpak run com.valvesoftware.Steam"
            } else {
                return None;
            };
            let run = |word: &str| words(&["sh", "-c", &format!("setsid {steam} {word} &")]);
            Some(Client {
                start: run("-silent"),
                stop: run("-shutdown"),
                check: words(&["pgrep", "-x", "steam"]),
            })
        }
    }
}

/// Where Steam says it was installed, if that's somewhere unusual.
#[cfg(windows)]
fn registered() -> Option<PathBuf> {
    let output = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamExe"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (_, path) = text.split_once("REG_SZ")?;
    Some(PathBuf::from(path.trim()))
}

#[cfg(not(windows))]
fn registered() -> Option<PathBuf> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A pretend client: running means a file exists.
    fn pretend(folder: &Path) -> OfficialSteam {
        let file = folder.join("running");
        let shell = |script: String| words(&["sh", "-c", &script]);
        let file = file.display();
        let log = folder.join("log");
        let log = log.display();
        let client = Client {
            start: shell(format!("echo start >> '{log}'; touch '{file}'")),
            stop: shell(format!("echo stop >> '{log}'; rm '{file}'")),
            check: shell(format!("test -e '{file}'")),
        };
        let timing = Timing {
            grace: Duration::from_millis(150),
            starting: Duration::from_secs(2),
            stopping: Duration::from_secs(2),
            poll: Duration::from_millis(10),
        };
        OfficialSteam::with(Some(client), timing)
    }

    fn log(folder: &Path) -> String {
        let text = std::fs::read_to_string(folder.join("log")).unwrap_or_default();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[tokio::test]
    async fn opens_for_a_game_and_closes_after() {
        let temp = tempfile::tempdir().unwrap();
        let steam = pretend(temp.path());
        steam.need().await.unwrap();
        assert!(temp.path().join("running").exists());
        assert!(steam.done().await);
        assert!(!temp.path().join("running").exists());
        assert_eq!(log(temp.path()), "start stop");
    }

    #[tokio::test]
    async fn leaves_the_players_own_steam_alone() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("running"), "").unwrap();
        let steam = pretend(temp.path());
        steam.need().await.unwrap();
        assert!(!steam.done().await);
        assert!(!steam.close().await);
        assert_eq!(log(temp.path()), "");
    }

    #[tokio::test]
    async fn stays_open_while_another_game_needs_it() {
        let temp = tempfile::tempdir().unwrap();
        let steam = pretend(temp.path());
        steam.need().await.unwrap();
        steam.need().await.unwrap();
        assert!(!steam.done().await);
        // The next game starts while it's waiting to close.
        let closing = tokio::spawn({
            let steam = steam.clone();
            async move { steam.done().await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        steam.need().await.unwrap();
        assert!(!closing.await.unwrap());
        assert_eq!(log(temp.path()), "start");
        assert!(steam.done().await);
        assert_eq!(log(temp.path()), "start stop");
    }

    #[tokio::test]
    async fn never_reopens_one_the_player_closed() {
        let temp = tempfile::tempdir().unwrap();
        let steam = pretend(temp.path());
        steam.need().await.unwrap();
        std::fs::remove_file(temp.path().join("running")).unwrap();
        assert!(steam.done().await);
        assert_eq!(log(temp.path()), "start");
    }

    #[tokio::test]
    async fn a_failed_start_is_not_counted() {
        let temp = tempfile::tempdir().unwrap();
        let mut steam = pretend(temp.path());
        steam.client.as_mut().unwrap().start = words(&["false"]);
        assert!(steam.need().await.is_err());
        assert_eq!(steam.state().games, 0);
        let missing = OfficialSteam::with(None, TIMING);
        assert!(missing.need().await.is_err() && !missing.is_installed());
    }
}
