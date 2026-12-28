//! The official Steam client, for games that need it. It's started quietly
//! before such a game and closed again once nothing needs it.
//!
//! Only a client that Kettle started is ever closed. One that was already open
//! belongs to the player.

use anyhow::{Context, Result, bail};
#[cfg(any(windows, target_os = "macos"))]
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::process::Command;

/// The commands that work the client on this computer.
#[derive(Debug, Clone)]
struct Client {
    start: Vec<String>,
    stop: Vec<String>,
    /// Starting and stopping run the client itself, which can last as long as it
    /// does, so don't wait for them.
    lasting: bool,
    check: Check,
}

/// How to tell whether the client is running.
#[derive(Debug, Clone)]
enum Check {
    /// This command succeeds.
    #[cfg_attr(windows, allow(dead_code))]
    Succeeds(Vec<String>),
    /// This command's output names the program.
    #[cfg_attr(not(windows), allow(dead_code))]
    Lists(Vec<String>, String),
}

impl Client {
    async fn is_running(&self) -> bool {
        match &self.check {
            Check::Succeeds(command) => succeeds(command).await,
            Check::Lists(command, name) => {
                let Some(mut command) = prepare(command) else {
                    return false;
                };
                let output = command.stdout(Stdio::piped()).output().await;
                output.is_ok_and(|o| {
                    let text = String::from_utf8_lossy(&o.stdout).to_lowercase();
                    text.contains(&name.to_lowercase())
                })
            }
        }
    }

    async fn run(&self, command: &[String]) -> bool {
        if self.lasting {
            prepare(command).is_some_and(|mut c| c.spawn().is_ok())
        } else {
            succeeds(command).await
        }
    }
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
            if client.is_running().await {
                return Ok(());
            }
            if !client.run(&client.start).await {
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
        if client.is_running().await {
            client.run(&client.stop).await;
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
            while client.is_running().await != running {
                tokio::time::sleep(self.timing.poll).await;
            }
        };
        tokio::time::timeout(limit, wait).await.is_ok()
    }
}

/// A command on its own: no input, no output, no shell.
fn prepare(command: &[String]) -> Option<Command> {
    let (program, arguments) = command.split_first()?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Its own group, so that closing Kettle doesn't take it along.
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command
        .creation_flags(0x0800_0000) // no console window
        // Windows also looks for libraries in the current folder.
        .current_dir(system_folder());
    Some(command)
}

/// Run a command to its end and say whether it worked.
async fn succeeds(command: &[String]) -> bool {
    match prepare(command) {
        Some(mut command) => command.status().await.is_ok_and(|s| s.success()),
        None => false,
    }
}

/// Where Windows keeps its own tools. They're run from here by full path, so
/// that nothing with the same name can take their place.
#[cfg(windows)]
fn system_folder() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    windows
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
}

#[cfg(windows)]
fn windows_check(program: &str) -> Check {
    let tool = system_folder().join("tasklist.exe");
    let filter = format!("IMAGENAME eq {program}");
    let command = [&*tool.to_string_lossy(), "/NH", "/FI", &filter];
    Check::Lists(words(&command), program.to_owned())
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

#[cfg(target_os = "macos")]
fn find_client() -> Option<Client> {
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
        lasting: false,
        check: Check::Succeeds(words(&["/usr/bin/pgrep", "-x", "steam_osx"])),
    })
}

#[cfg(windows)]
fn find_client() -> Option<Client> {
    let program = ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|p| PathBuf::from(p).join("Steam").join("steam.exe"))
        .chain(registered())
        .find(|p| p.is_absolute() && p.is_file())?;
    let program = program.to_string_lossy();
    Some(Client {
        start: words(&[&program, "-silent"]),
        stop: words(&[&program, "-shutdown"]),
        lasting: true,
        check: windows_check("steam.exe"),
    })
}

/// Where Steam says it was installed, if that's somewhere unusual.
#[cfg(windows)]
fn registered() -> Option<PathBuf> {
    let output = std::process::Command::new(system_folder().join("reg.exe"))
        .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamExe"])
        .current_dir(system_folder())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (_, path) = text.split_once("REG_SZ")?;
    Some(PathBuf::from(path.trim()))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn find_client() -> Option<Client> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let find = |name: &str| {
        std::env::split_paths(&path)
            // A relative entry would depend on the current folder.
            .filter(|p| p.is_absolute())
            .map(|p| p.join(name))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    };
    let flatpak = [
        dirs::home_dir().map(|h| h.join(".local/share/flatpak")),
        Some("/var/lib/flatpak".into()),
    ]
    .into_iter()
    .flatten()
    .any(|p| p.join("app/com.valvesoftware.Steam").is_dir());
    let steam = match find("steam") {
        Some(steam) => vec![steam],
        None if flatpak => vec![
            find("flatpak")?,
            "run".into(),
            "com.valvesoftware.Steam".into(),
        ],
        None => return None,
    };
    let with = |word: &str| [steam.as_slice(), &[word.to_owned()]].concat();
    Some(Client {
        start: with("-silent"),
        stop: with("-shutdown"),
        lasting: true,
        check: Check::Succeeds(words(&[&find("pgrep")?, "-x", "steam"])),
    })
}

/// On the real thing: Windows always has this one running.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[tokio::test]
    async fn sees_running_programs() {
        let client = |name: &str| Client {
            start: Vec::new(),
            stop: Vec::new(),
            lasting: true,
            check: windows_check(name),
        };
        assert!(client("svchost.exe").is_running().await);
        assert!(!client("not-a-real-program.exe").is_running().await);
        assert!(system_folder().join("tasklist.exe").is_file());
        assert!(system_folder().join("reg.exe").is_file());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;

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
            lasting: false,
            check: Check::Succeeds(shell(format!("test -e '{file}'"))),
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
