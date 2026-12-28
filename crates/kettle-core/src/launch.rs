//! Starting programs from outside Steam. Steam games are started by Aurelia.

use crate::paths::safe_path;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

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
    async fn runs_programs_from_outside_steam() {
        let mut child = start_shortcut(Path::new("/bin/sh"), "-c \"exit 3\"").unwrap();
        assert_eq!(child.wait().await.unwrap().code(), Some(3));
        assert!(start_shortcut(Path::new("/nowhere/x"), "").is_err());
    }
}
