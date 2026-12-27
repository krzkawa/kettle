//! Games on disk: the ones Kettle installed, and the ones the official Steam
//! client did.

use crate::appinfo::{LaunchOption, PUBLIC};
use crate::content::manifest::safe_path;
use crate::{Os, kv, write_atomically};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// A folder of games managed by Kettle.
///
/// Games live in `games/<folder>`, and `installed/<appid>.json` records exactly
/// which files belong to each so that removing a game never touches anything else.
#[derive(Debug, Clone)]
pub struct Library {
    root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub id: u32,
    pub name: String,
    pub folder: String,
    pub os: Os,
    pub language: String,
    pub build_id: u32,
    #[serde(default = "public")]
    pub branch: String,
    pub depots: BTreeMap<u32, u64>,
    pub size: u64,
    /// False while a download is unfinished.
    pub complete: bool,
    pub launch: Vec<LaunchOption>,
    pub files: BTreeSet<PathBuf>,
}

fn public() -> String {
    PUBLIC.to_owned()
}

impl Library {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Library { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn record(&self, app: u32) -> PathBuf {
        self.root.join("installed").join(format!("{app}.json"))
    }

    /// Where a game's files go. The folder name comes from Steam, so check it.
    pub fn game_dir(&self, folder: &str) -> Result<PathBuf> {
        Ok(self.root.join("games").join(safe_path(folder)?))
    }

    pub fn get(&self, app: u32) -> Option<Installed> {
        serde_json::from_slice(&fs::read(self.record(app)).ok()?).ok()
    }

    pub fn list(&self) -> Vec<Installed> {
        let Ok(entries) = fs::read_dir(self.root.join("installed")) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_slice(&fs::read(e.path()).ok()?).ok())
            .collect()
    }

    pub fn save(&self, game: &Installed) -> Result<()> {
        write_atomically(&self.record(game.id), &serde_json::to_vec(game)?)
    }

    /// Choose a folder for a new install, avoiding one that is already in use.
    pub fn pick_folder(&self, app: u32, wanted: &str) -> Result<String> {
        if let Some(existing) = self.get(app) {
            return Ok(existing.folder);
        }
        let taken = self
            .list()
            .iter()
            .any(|g| g.folder.eq_ignore_ascii_case(wanted));
        let clash = taken || self.game_dir(wanted).is_ok_and(|d| d.exists());
        let folder = if clash || safe_path(wanted).is_err() {
            format!("app_{app}")
        } else {
            wanted.to_owned()
        };
        Ok(folder)
    }

    /// Remove a game's files. Anything Kettle didn't install, such as saves and
    /// mods, stays where it is. Returns the folder if something was left in it.
    pub fn uninstall(&self, app: u32) -> Result<Option<PathBuf>> {
        let game = self.get(app).context("this game isn't installed here")?;
        let dir = self.game_dir(&game.folder)?;
        remove_files(&dir, &game.files)?;
        fs::remove_file(self.record(app))?;
        Ok(dir.exists().then_some(dir))
    }
}

/// Delete the listed files, then any folders that end up empty.
pub(crate) fn remove_files(dir: &Path, files: &BTreeSet<PathBuf>) -> Result<()> {
    let mut parents = BTreeSet::new();
    for file in files {
        let relative = safe_path(&file.to_string_lossy())?;
        if !parents_are_real(dir, &relative) {
            bail!("{} is behind a link; not deleting it", relative.display());
        }
        let path = dir.join(&relative);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                parents.insert(path.clone());
            }
            Ok(_) => fs::remove_file(&path)
                .with_context(|| format!("couldn't delete {}", path.display()))?,
            Err(_) => {}
        }
        parents.extend(
            path.ancestors()
                .skip(1)
                .take_while(|p| p.starts_with(dir))
                .map(Path::to_owned),
        );
    }
    // Children sort after their parents, so go backwards. Folders that still
    // hold something simply refuse to go.
    for parent in parents.iter().rev() {
        let _ = fs::remove_dir(parent);
    }
    Ok(())
}

/// Check that no folder between `dir` and `relative` is a symlink, which could
/// lead outside the install.
pub(crate) fn parents_are_real(dir: &Path, relative: &Path) -> bool {
    relative
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .all(|p| !fs::symlink_metadata(dir.join(p)).is_ok_and(|m| m.is_symlink()))
}

/// A game installed by the official client. Kettle starts these through Steam
/// and never changes their files.
#[derive(Debug, Clone, PartialEq)]
pub struct SteamInstall {
    pub id: u32,
    pub name: String,
    pub dir: PathBuf,
    pub size: u64,
}

pub fn official_installs() -> Vec<SteamInstall> {
    let mut found: Vec<SteamInstall> = Vec::new();
    for root in steam_roots() {
        for game in installs_under(&root) {
            if !found.iter().any(|g| g.id == game.id) {
                found.push(game);
            }
        }
    }
    found
}

fn installs_under(root: &Path) -> Vec<SteamInstall> {
    let mut libraries = vec![root.to_owned()];
    if let Ok(text) = fs::read_to_string(root.join("steamapps/libraryfolders.vdf"))
        && let Ok(doc) = kv::parse(&text)
        && let Some(folders) = doc.table("libraryfolders")
    {
        libraries.extend(
            folders
                .tables()
                .filter_map(|(_, folder)| folder.text("path").map(PathBuf::from)),
        );
    }
    libraries
        .iter()
        .filter_map(|library| fs::read_dir(library.join("steamapps")).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("appmanifest_") && name.ends_with(".acf")
        })
        .filter_map(|e| read_app_manifest(&e.path()))
        .collect()
}

fn read_app_manifest(path: &Path) -> Option<SteamInstall> {
    const FULLY_INSTALLED: u32 = 4;
    let doc = kv::parse(&fs::read_to_string(path).ok()?).ok()?;
    let state = doc.table("AppState")?;
    if state.number::<u32>("StateFlags")? & FULLY_INSTALLED == 0 {
        return None;
    }
    Some(SteamInstall {
        id: state.number("appid")?,
        name: state.text("name")?.to_owned(),
        dir: path
            .parent()?
            .join("common")
            .join(safe_path(state.text("installdir")?).ok()?),
        size: state.number("SizeOnDisk").unwrap_or_default(),
    })
}

#[cfg(windows)]
fn steam_roots() -> Vec<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let registered = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Valve\\Steam")
        .and_then(|key| key.get_value::<String, _>("SteamPath"))
        .map(PathBuf::from);
    let default = PathBuf::from("C:\\Program Files (x86)\\Steam");
    registered.into_iter().chain([default]).collect()
}

#[cfg(target_os = "macos")]
fn steam_roots() -> Vec<PathBuf> {
    let data = dirs::data_dir().map(|d| d.join("Steam"));
    data.into_iter().collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn steam_roots() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    [
        ".steam/steam",
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/data/Steam",
        "snap/steam/common/.local/share/Steam",
    ]
    .iter()
    .map(|p| home.join(p))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(files: &[&str]) -> Installed {
        Installed {
            id: 7,
            name: "Orchard".into(),
            folder: "Orchard".into(),
            os: Os::current(),
            language: "english".into(),
            build_id: 1,
            branch: public(),
            depots: BTreeMap::new(),
            size: 0,
            complete: true,
            launch: Vec::new(),
            files: files.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn uninstall_keeps_files_it_did_not_install() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::new(temp.path());
        let dir = library.game_dir("Orchard").unwrap();
        fs::create_dir_all(dir.join("data/maps")).unwrap();
        fs::create_dir_all(dir.join("saves")).unwrap();
        for file in ["game", "data/maps/one", "saves/mine"] {
            fs::write(dir.join(file), "x").unwrap();
        }
        library.save(&game(&["game", "data/maps/one"])).unwrap();

        assert_eq!(library.uninstall(7).unwrap(), Some(dir.clone()));
        assert!(!dir.join("game").exists() && !dir.join("data").exists());
        assert!(dir.join("saves/mine").exists());
        assert!(library.get(7).is_none());
    }

    #[test]
    fn uninstall_removes_the_folder_when_nothing_is_left() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::new(temp.path());
        let dir = library.game_dir("Orchard").unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("game"), "x").unwrap();
        library.save(&game(&["game"])).unwrap();
        assert_eq!(library.uninstall(7).unwrap(), None);
        assert!(!dir.exists());
    }

    #[test]
    fn uninstall_never_leaves_the_game_folder() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::new(temp.path());
        let outside = temp.path().join("precious");
        fs::write(&outside, "x").unwrap();
        library.save(&game(&["../../precious"])).unwrap();
        assert!(library.uninstall(7).is_err());
        assert!(outside.exists());
    }

    #[test]
    fn folders_never_clash_or_escape() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::new(temp.path());
        assert_eq!(library.pick_folder(9, "Orchard").unwrap(), "Orchard");
        assert_eq!(library.pick_folder(9, "../x").unwrap(), "app_9");
        library.save(&game(&[])).unwrap();
        assert_eq!(library.pick_folder(9, "orchard").unwrap(), "app_9");
        assert_eq!(library.pick_folder(7, "Renamed").unwrap(), "Orchard");
    }

    #[test]
    fn finds_games_from_the_official_client() {
        let temp = tempfile::tempdir().unwrap();
        let (root, other) = (temp.path().join("steam"), temp.path().join("other"));
        for dir in [&root, &other] {
            fs::create_dir_all(dir.join("steamapps")).unwrap();
        }
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\" {{ \"1\" {{ \"path\" \"{}\" }} }}",
                other.display().to_string().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        let manifest = |id, flags| {
            format!(
                "\"AppState\" {{ \"appid\" \"{id}\" \"name\" \"Game {id}\" \"StateFlags\" \"{flags}\" \"installdir\" \"g{id}\" }}"
            )
        };
        fs::write(root.join("steamapps/appmanifest_1.acf"), manifest(1, 1026)).unwrap();
        fs::write(other.join("steamapps/appmanifest_2.acf"), manifest(2, 4)).unwrap();
        let games = installs_under(&root);
        assert_eq!(games.len(), 1);
        assert_eq!(
            games[0].dir,
            other.join("steamapps").join("common").join("g2")
        );
    }
}
