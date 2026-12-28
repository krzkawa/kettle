//! Talking to Aurelia, the separate program that does the Steam work: signing
//! in, installing, launching, cloud saves, the Workshop and chat.
//!
//! Aurelia is a project of its own (<https://github.com/Drackrath/Aurelia>,
//! GPL-3.0-or-later). Kettle contains none of its code. It runs the program,
//! reads the JSON it prints, and keeps its settings apart from any other copy.

use crate::{HttpClient, Os};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub const VERSION: &str = "0.7.1";
const RELEASES: &str = "https://github.com/Drackrath/Aurelia/releases/download";
const PATIENCE: Duration = Duration::from_secs(120);

/// The published program for this computer, with the SHA-256 it must have.
fn release() -> Option<(&'static str, &'static str)> {
    let arm = cfg!(target_arch = "aarch64");
    if !arm && !cfg!(target_arch = "x86_64") {
        return None;
    }
    Some(match (Os::current(), arm) {
        (Os::Linux, false) => (
            "aurelia_linux_x86_64",
            "0cce5223a95d369c704ecfde297c8812b73ea8d280fdab811c8aff69ee29d714",
        ),
        (Os::Linux, true) => (
            "aurelia_linux_arm64",
            "8356ae936a8b40d30909cab850a7b5194d9853dbed1aaae786f4c7f13cb6b5eb",
        ),
        (Os::Macos, false) => (
            "aurelia_macos_x86_64",
            "9fe8b8ec205c5bca7f61ce8bee49b3cb84feb7e09cf470b1c8bf55e7f0f471dc",
        ),
        (Os::Macos, true) => (
            "aurelia_macos_arm64",
            "cd2d68682f9247d5575c7b6a5e8cba7f087908e7c2e5559a983c8703d2ae240a",
        ),
        (Os::Windows, false) => (
            "aurelia_windows_x86_64.exe",
            "f14670694a5d682eecb6ddd05b1a9478e13b72124dc4c0c409988719f63e8f14",
        ),
        (Os::Windows, true) => (
            "aurelia_windows_arm64.exe",
            "16c1fa792de25b9845b31686388354f46ce281955b57743b20f98f4dd62d1eda",
        ),
    })
}

#[derive(Debug, Clone)]
pub struct Engine {
    folder: PathBuf,
    /// Set to use a particular copy, for development.
    chosen: Option<PathBuf>,
}

/// Aurelia's own account of what went wrong.
#[derive(Debug, Clone, Deserialize)]
pub struct Failure {
    pub error: String,
    /// A fixed word, such as `auth_required`.
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub hint: Option<String>,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for Failure {}

impl Engine {
    pub fn standard() -> Self {
        let data = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
        Engine {
            folder: data.join("Kettle").join("engine"),
            chosen: std::env::var_os("KETTLE_AURELIA").map(PathBuf::from),
        }
    }

    pub fn at(folder: impl Into<PathBuf>, program: Option<PathBuf>) -> Self {
        Engine {
            folder: folder.into(),
            chosen: program,
        }
    }

    fn program(&self) -> PathBuf {
        self.chosen.clone().unwrap_or_else(|| {
            let ending = if cfg!(windows) { ".exe" } else { "" };
            self.folder.join(format!("aurelia-{VERSION}{ending}"))
        })
    }

    pub fn is_set_up(&self) -> bool {
        self.program().is_file()
    }

    /// Fetch the exact version Kettle was made for from its own releases.
    pub async fn set_up(&self, http: &HttpClient) -> Result<()> {
        let (name, expected) =
            release().context("Aurelia isn't published for this kind of computer")?;
        let response = http
            .get(format!("{RELEASES}/v{VERSION}/{name}"))
            .timeout(Duration::from_secs(600))
            .send()
            .await?
            .error_for_status()?;
        let data = response.bytes().await?;
        if hex::encode(Sha256::digest(&data)) != expected {
            bail!("the download isn't the file Kettle expects, so it wasn't used");
        }
        let program = self.program();
        crate::write_atomically(&program, &data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(self.program());
        command
            .arg("--json")
            .args(arguments)
            // Its own settings and background process, apart from any other copy.
            .env("AURELIA_CONFIG_DIR", self.folder.join("config"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // no console window
        command
    }

    /// Make the folder that holds the sign-in, readable only by its owner.
    fn protect(&self) -> Result<()> {
        let config = self.folder.join("config");
        std::fs::create_dir_all(&config)
            .with_context(|| format!("couldn't create {}", config.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    /// Run a command that reads text from its input. Unlike an argument, that
    /// can't be seen by other people using the computer.
    pub async fn tell(&self, arguments: &[&str], text: &str) -> Result<()> {
        self.protect()?;
        let mut child = self
            .command(arguments)
            .stdin(Stdio::piped())
            .spawn()
            .context("couldn't start Aurelia")?;
        let mut stdin = child.stdin.take().context("Aurelia has no input")?;
        // It takes one line at a time.
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        stdin.write_all(format!("{line}\n").as_bytes()).await?;
        // Closing the input tells it that was all.
        drop(stdin);
        let output = tokio::time::timeout(PATIENCE, child.wait_with_output())
            .await
            .context("Aurelia took too long to answer")??;
        let output_text = String::from_utf8_lossy(&output.stdout);
        for line in output_text.lines() {
            if let Ok(event) = serde_json::from_str::<Value>(line)
                && event["event"] == "error"
            {
                bail!(
                    "{}",
                    event["message"].as_str().unwrap_or("Steam refused it")
                );
            }
        }
        answer(&output_text, output.status.success()).map(|_| ())
    }

    /// Run a command and read its answer.
    pub async fn ask<T: DeserializeOwned>(&self, arguments: &[&str]) -> Result<T> {
        self.protect()?;
        let output = tokio::time::timeout(PATIENCE, self.command(arguments).output())
            .await
            .context("Aurelia took too long to answer")?
            .context("couldn't start Aurelia")?;
        let text = String::from_utf8_lossy(&output.stdout);
        let value = answer(&text, output.status.success())?;
        serde_json::from_value(value).context("Aurelia's answer wasn't what Kettle expected")
    }

    /// Run a command that reports as it goes. `input` is typed into it, line by
    /// line. Dropping the future stops it.
    pub async fn follow(
        &self,
        arguments: &[&str],
        environment: &[(&str, &str)],
        mut input: mpsc::UnboundedReceiver<String>,
        mut on_event: impl FnMut(Value),
    ) -> Result<Value> {
        self.protect()?;
        let mut child = self
            .command(arguments)
            .envs(environment.iter().copied())
            .stdin(Stdio::piped())
            .spawn()
            .context("couldn't start Aurelia")?;
        let mut stdin = child.stdin.take().context("Aurelia has no input")?;
        let mut stdout = BufReader::new(child.stdout.take().context("Aurelia has no output")?);
        let stderr = child.stderr.take().context("Aurelia has no output")?;
        let mut events = BufReader::new(stderr).lines();
        let result = tokio::spawn(async move {
            let mut text = String::new();
            stdout.read_to_string(&mut text).await.map(|_| text)
        });
        let mut typing = true;
        loop {
            tokio::select! {
                line = events.next_line() => match line? {
                    // Ordinary log lines share this stream.
                    Some(line) => if let Ok(value) = serde_json::from_str::<Value>(&line)
                        && value.get("event").is_some()
                    {
                        on_event(value);
                    },
                    None => break,
                },
                line = input.recv(), if typing => match line {
                    Some(line) => stdin.write_all(format!("{line}\n").as_bytes()).await?,
                    None => typing = false,
                },
            }
        }
        let text = result.await??;
        let status = child.wait().await?;
        answer(&text, status.success())
    }

    /// Stop the background process that keeps the session open.
    pub async fn stop(&self) {
        let mut command = self.command(&["daemon", "stop"]);
        let _ = tokio::time::timeout(Duration::from_secs(5), command.output()).await;
    }
}

/// The result is either all of the output or, for commands that report as they
/// go, its last line.
fn answer(text: &str, success: bool) -> Result<Value> {
    let text = text.trim();
    let value: Option<Value> = serde_json::from_str(text)
        .ok()
        .or_else(|| serde_json::from_str(text.lines().next_back()?).ok());
    match value {
        Some(value) if value.get("error").is_some_and(Value::is_string) => {
            Err(serde_json::from_value::<Failure>(value)?.into())
        }
        Some(value) if success => Ok(value),
        None if success => Ok(Value::Null),
        _ => bail!("Aurelia stopped without saying why"),
    }
}

/// The kind of failure, if it came from Aurelia.
pub fn failure_kind(error: &anyhow::Error) -> Option<&str> {
    error.downcast_ref::<Failure>().map(|f| f.kind.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_answers_and_failures() {
        assert_eq!(answer("{\n \"a\": 1\n}\n", true).unwrap()["a"], 1);
        assert_eq!(answer("{\"x\":1}\n{\"a\":2}", true).unwrap()["a"], 2);
        assert_eq!(answer("", true).unwrap(), Value::Null);
        assert!(answer("", false).is_err());
        assert!(answer("nonsense", false).is_err());
        let text = r#"{"error":"log in first","type":"auth_required","hint":"Run login"}"#;
        let error = answer(text, false).unwrap_err();
        assert_eq!(failure_kind(&error), Some("auth_required"));
        // Some answers have an empty error field.
        assert!(answer(r#"{"error":null,"ok":true}"#, true).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn follows_a_program_that_asks_for_something() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("fake");
        let script = "#!/bin/sh\necho 'just a log' >&2\necho '{\"event\":\"guard_required\"}' >&2\nread code\necho \"{\\\"ok\\\":\\\"$code $1 $SECRET\\\"}\"\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = Engine::at(temp.path(), Some(program));
        let (sender, input) = mpsc::unbounded_channel();
        let mut seen = 0;
        let result = engine
            .follow(&["login"], &[("SECRET", "s")], input, |event| {
                assert_eq!(event["event"], "guard_required");
                seen += 1;
                sender.send("12345".into()).unwrap();
            })
            .await
            .unwrap();
        assert_eq!((seen, result["ok"].as_str()), (1, Some("12345 --json s")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_text_never_becomes_an_argument() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("fake");
        let script = "#!/bin/sh\necho \"$@\" > \"$AURELIA_CONFIG_DIR/arguments\"\ncat > \"$AURELIA_CONFIG_DIR/input\"\necho '{\"event\":\"closed\"}'\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = Engine::at(temp.path(), Some(program.clone()));
        engine
            .tell(&["chat", "open", "5"], "meet at\nnine")
            .await
            .unwrap();
        let config = temp.path().join("config");
        let read = |name| std::fs::read_to_string(config.join(name)).unwrap();
        assert_eq!(read("arguments"), "--json chat open 5\n");
        assert_eq!(read("input"), "meet at nine\n");
        let mode = std::fs::metadata(&config).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        let refuse = "#!/bin/sh\ncat >/dev/null\necho '{\"event\":\"error\",\"message\":\"not friends\"}'\necho '{\"event\":\"closed\"}'\n";
        std::fs::write(&program, refuse).unwrap();
        let error = engine.tell(&["chat", "open", "5"], "hi").await.unwrap_err();
        assert_eq!(error.to_string(), "not friends");
    }

    #[test]
    fn there_is_a_release_for_this_computer() {
        let (name, hash) = release().unwrap();
        assert!(name.starts_with("aurelia_") && hash.len() == 64);
    }
}
