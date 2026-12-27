//! Starting games.

use crate::Os;
use crate::appinfo::LaunchOption;
use crate::content::manifest::safe_path;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

/// Start a game installed by Kettle.
///
/// `runner` is an optional command such as `wine`, used for Windows games on
/// other systems. `extra` holds the player's own arguments.
pub fn start(
    app: u32,
    dir: &Path,
    os: Os,
    option: &LaunchOption,
    runner: &str,
    extra: &str,
) -> Result<Child> {
    let program = resolve(dir, &option.executable)?;
    let mut command = if os == Os::current() {
        Command::new(&program)
    } else if os == Os::Windows {
        let mut parts = split_arguments(runner).into_iter();
        let Some(runner) = parts.next() else {
            bail!(
                "This is the Windows version. Set a compatibility command, such as wine, in Settings to run it."
            );
        };
        let mut command = Command::new(runner);
        command.args(parts).arg(&program);
        command
    } else {
        bail!("The {os} version can't run on {}.", Os::current());
    };

    let working_dir = if option.working_dir.is_empty() {
        dir.to_owned()
    } else {
        dir.join(safe_path(&option.working_dir)?)
    };
    let id = app.to_string();
    command
        .args(split_arguments(&option.arguments))
        .args(split_arguments(extra))
        .current_dir(working_dir)
        // Games that use Steam features read these to know which app they are.
        .env("SteamAppId", &id)
        .env("SteamGameId", &id)
        .stdin(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("couldn't start {}", program.display()))
}

/// Start a program from outside Steam.
pub fn start_shortcut(program: &Path, extra: &str) -> Result<Child> {
    let runs = if program.is_dir() && program.extension().is_some_and(|e| e == "app") {
        bundle_program(program)?
    } else {
        program.to_owned()
    };
    let mut command = Command::new(&runs);
    if let Some(folder) = program.parent().filter(|p| p.is_dir()) {
        command.current_dir(folder);
    }
    command
        .args(split_arguments(extra))
        .stdin(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("couldn't start {}", program.display()))
}

/// The link that makes the official client start a game.
pub fn official_link(app: u32) -> String {
    format!("steam://rungameid/{app}")
}

fn resolve(dir: &Path, executable: &str) -> Result<PathBuf> {
    let path = dir.join(safe_path(executable)?);
    if !path.exists() {
        bail!("{executable} is missing. Repair the game and try again.");
    }
    if path.is_dir() && path.extension().is_some_and(|e| e == "app") {
        return bundle_program(&path);
    }
    Ok(path)
}

/// The program inside a macOS app bundle.
fn bundle_program(bundle: &Path) -> Result<PathBuf> {
    let info = plist::Value::from_file(bundle.join("Contents/Info.plist"))
        .with_context(|| format!("couldn't read {}", bundle.display()))?;
    let name = info
        .as_dictionary()
        .and_then(|d| d.get("CFBundleExecutable")?.as_string())
        .context("this app bundle doesn't say what to run")?;
    Ok(bundle.join("Contents/MacOS").join(safe_path(name)?))
}

/// Split on spaces outside double quotes. Backslashes are ordinary characters,
/// because Windows paths are full of them.
pub fn split_arguments(text: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = None::<String>;
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => arguments.extend(current.take()),
            c => current.get_or_insert_default().push(c),
        }
    }
    arguments.extend(current);
    arguments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_arguments() {
        assert_eq!(
            split_arguments(r#" -w 1280  -path "C:\My Games\x" "" -n"#),
            ["-w", "1280", "-path", r"C:\My Games\x", "", "-n"]
        );
        assert!(split_arguments("  ").is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_with_arguments_and_app_id() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("game.sh");
        std::fs::write(&script, "#!/bin/sh\necho \"$SteamAppId $1 $2\" > out\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let option = LaunchOption {
            executable: "game.sh".into(),
            arguments: "-a".into(),
            ..Default::default()
        };
        let mut child = start(42, temp.path(), Os::current(), &option, "", "\"b c\"").unwrap();
        assert!(child.wait().await.unwrap().success());
        let out = std::fs::read_to_string(temp.path().join("out")).unwrap();
        assert_eq!(out.trim(), "42 -a b c");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_programs_from_outside_steam() {
        let mut child = start_shortcut(Path::new("/bin/sh"), "-c \"exit 3\"").unwrap();
        assert_eq!(child.wait().await.unwrap().code(), Some(3));
        assert!(start_shortcut(Path::new("/nowhere/x"), "").is_err());
    }

    #[test]
    fn refuses_programs_outside_the_game_and_foreign_systems() {
        let temp = tempfile::tempdir().unwrap();
        assert!(resolve(temp.path(), "../../bin/sh").is_err());
        assert!(resolve(temp.path(), "missing").is_err());
    }
}
