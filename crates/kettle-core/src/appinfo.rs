//! What Steam knows about an app: its depots, launch options and builds.

use crate::kv::{self, Table, Value};
use crate::platform::Os;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// "Steamworks Common Redistributables": Windows installers shared by many games.
const REDISTRIBUTABLES_APP: u32 = 228980;

#[derive(Debug, Clone, Default)]
pub struct AppInfo {
    pub id: u32,
    pub name: String,
    pub kind: String,
    pub install_dir: String,
    pub build_id: u32,
    pub branches: Vec<Branch>,
    pub dlc: Vec<u32>,
    pub depots: Vec<Depot>,
    pub launch: Vec<LaunchOption>,
}

/// A version of a game that can be chosen, such as a beta.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Branch {
    pub name: String,
    pub description: String,
    pub build_id: u32,
    pub needs_password: bool,
}

/// One depot's content on one branch.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Build {
    pub manifest: u64,
    pub size: u64,
    pub download_size: u64,
}

/// The branch everyone gets unless they choose another.
pub const PUBLIC: &str = "public";

#[derive(Debug, Clone, Default)]
pub struct Depot {
    pub id: u32,
    pub os: Vec<Os>,
    pub arch: Option<String>,
    pub language: Option<String>,
    pub dlc_app: Option<u32>,
    pub builds: BTreeMap<String, Build>,
    /// The depot's content is published by another app.
    pub from_app: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchOption {
    pub executable: String,
    pub arguments: String,
    pub working_dir: String,
    pub description: String,
    pub kind: String,
    pub os: Vec<Os>,
    pub arch: Option<String>,
    pub beta: Option<String>,
}

impl AppInfo {
    pub fn parse(id: u32, text: &str) -> Result<Self> {
        let doc = kv::parse(text)?;
        let root = doc.table("appinfo").context("Steam sent no app details")?;
        let common = root.table("common");
        let config = root.table("config");
        let depots = root.table("depots");
        let name = common
            .and_then(|c| c.text("name"))
            .map_or_else(|| format!("App {id}"), str::to_owned);

        Ok(AppInfo {
            id,
            kind: common
                .and_then(|c| c.text("type"))
                .unwrap_or_default()
                .to_ascii_lowercase(),
            install_dir: config
                .and_then(|c| c.text("installdir"))
                .filter(|d| !d.trim().is_empty())
                .map_or_else(|| format!("app_{id}"), str::to_owned),
            build_id: depots
                .and_then(|d| d.table("branches")?.table("public")?.number("buildid"))
                .unwrap_or_default(),
            branches: depots
                .and_then(|d| d.table("branches"))
                .into_iter()
                .flat_map(Table::tables)
                .map(|(name, table)| Branch {
                    name: name.to_owned(),
                    description: table.text("description").unwrap_or_default().to_owned(),
                    build_id: table.number("buildid").unwrap_or_default(),
                    needs_password: table.flag("pwdrequired"),
                })
                .collect(),
            dlc: root
                .table("extended")
                .and_then(|e| e.text("listofdlc"))
                .unwrap_or_default()
                .split(',')
                .filter_map(|id| id.trim().parse().ok())
                .collect(),
            depots: depots
                .into_iter()
                .flat_map(Table::tables)
                .filter_map(|(key, table)| Some(Depot::parse(key.parse().ok()?, table)))
                .collect(),
            launch: config
                .and_then(|c| c.table("launch"))
                .into_iter()
                .flat_map(Table::tables)
                .map(|(_, table)| LaunchOption::parse(table))
                // Tools often just link back into the official client.
                .filter(|l| !l.executable.is_empty() && !l.executable.contains("://"))
                .collect(),
            name,
        })
    }

    /// The build number of a branch, or of the public one if it's gone.
    pub fn build_on(&self, branch: &str) -> u32 {
        self.branches
            .iter()
            .find(|b| b.name == branch)
            .map_or(self.build_id, |b| b.build_id)
    }

    pub fn size_on(&self, os: Os, language: &str, branch: &str) -> u64 {
        self.depots_for(os, language)
            .iter()
            .filter_map(|d| Some(d.build(branch)?.size))
            .sum()
    }

    /// The depots that make up an install for the given platform and language.
    pub fn depots_for(&self, os: Os, language: &str) -> Vec<&Depot> {
        self.matching(os, language)
            .filter(|d| d.dlc_app.is_none())
            .collect()
    }

    /// Depots that also need a DLC to be owned.
    pub fn dlc_depots_for(&self, os: Os, language: &str) -> Vec<&Depot> {
        self.matching(os, language)
            .filter(|d| d.dlc_app.is_some())
            .collect()
    }

    fn matching(&self, os: Os, language: &str) -> impl Iterator<Item = &Depot> {
        self.depots
            .iter()
            .filter(|d| !d.builds.is_empty() || d.from_app.is_some())
            .filter(|d| d.from_app != Some(REDISTRIBUTABLES_APP))
            .filter(move |d| d.os.is_empty() || d.os.contains(&os))
            .filter(|d| arch_matches(d.arch.as_deref()))
            .filter(move |d| {
                d.language
                    .as_deref()
                    .is_none_or(|l| l.eq_ignore_ascii_case(language))
            })
    }

    /// Platforms with something to download.
    pub fn platforms(&self, language: &str) -> Vec<Os> {
        Os::ALL
            .into_iter()
            .filter(|os| !self.depots_for(*os, language).is_empty())
            // A game whose depots are all untagged still only starts where it
            // has a launch option.
            .filter(|os| self.launch.is_empty() || !self.launch_for(*os).is_empty())
            .collect()
    }

    /// Launch options for a platform, best choice first.
    pub fn launch_for(&self, os: Os) -> Vec<&LaunchOption> {
        let mut options: Vec<_> = self
            .launch
            .iter()
            .filter(|l| l.beta.is_none())
            // Options without a platform predate the Mac and Linux clients.
            .filter(|l| l.os.contains(&os) || (l.os.is_empty() && runs_untagged(&l.executable, os)))
            .filter(|l| arch_matches(l.arch.as_deref()))
            .collect();
        options.sort_by_key(|l| match l.kind.as_str() {
            "default" => 0,
            "none" | "" => 1,
            _ => 2,
        });
        options
    }
}

fn runs_untagged(executable: &str, os: Os) -> bool {
    let name = executable.to_ascii_lowercase();
    let windows_only = [".exe", ".bat", ".cmd"].iter().any(|e| name.ends_with(e));
    match os {
        Os::Windows => !name.ends_with(".app") && !name.ends_with(".sh"),
        Os::Macos => !windows_only,
        Os::Linux => !windows_only && !name.ends_with(".app"),
    }
}

fn arch_matches(arch: Option<&str>) -> bool {
    match arch.map(str::trim) {
        None | Some("") | Some("64") => true,
        Some("arm64") => cfg!(target_arch = "aarch64"),
        Some(_) => false,
    }
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

impl Depot {
    /// This depot's content on a branch. Depots a branch doesn't mention are the
    /// same as on the public one.
    pub fn build(&self, branch: &str) -> Option<Build> {
        self.builds
            .get(branch)
            .or_else(|| self.builds.get(PUBLIC))
            .copied()
    }

    fn parse(id: u32, table: &Table) -> Self {
        let config = table.table("config");
        let builds = table
            .table("manifests")
            .into_iter()
            .flat_map(|m| &m.0)
            .filter_map(|(branch, value)| {
                let build = match value {
                    // Older entries store just the manifest id.
                    Value::Text(gid) => Build {
                        manifest: gid.parse().ok()?,
                        size: table.number("maxsize").unwrap_or_default(),
                        download_size: 0,
                    },
                    Value::Table(t) => Build {
                        manifest: t.number("gid")?,
                        size: t.number("size").unwrap_or_default(),
                        download_size: t.number("download").unwrap_or_default(),
                    },
                };
                Some((branch.clone(), build))
            })
            .collect();
        Depot {
            id,
            os: config
                .and_then(|c| c.text("oslist"))
                .map(Os::parse_list)
                .unwrap_or_default(),
            arch: non_empty(config.and_then(|c| c.text("osarch"))),
            language: non_empty(config.and_then(|c| c.text("language"))),
            dlc_app: table.number("dlcappid"),
            builds,
            from_app: table.number("depotfromapp"),
        }
    }
}

impl LaunchOption {
    fn parse(table: &Table) -> Self {
        let text = |key| table.text(key).unwrap_or_default().trim().to_owned();
        let config = table.table("config");
        LaunchOption {
            executable: text("executable"),
            arguments: text("arguments"),
            working_dir: text("workingdir"),
            description: text("description"),
            kind: text("type").to_ascii_lowercase(),
            os: config
                .and_then(|c| c.text("oslist"))
                .map(Os::parse_list)
                .unwrap_or_default(),
            arch: non_empty(config.and_then(|c| c.text("osarch"))),
            beta: non_empty(config.and_then(|c| c.text("betakey"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
"appinfo" {
  "common" { "name" "Orchard" "type" "Game" }
  "config" { "installdir" "Orchard" "launch" {
    "0" { "executable" "orchard.exe" }
    "1" { "executable" "Orchard.app" "config" { "oslist" "macos" } }
    "2" { "executable" "editor.sh" "type" "option1" "config" { "oslist" "linux" } }
    "3" { "executable" "orchard.sh" "type" "default" "config" { "oslist" "linux" } }
    "4" { "executable" "beta.sh" "config" { "oslist" "linux" "BetaKey" "next" } }
  } }
  "depots" {
    "10" { "manifests" { "public" { "gid" "111" "size" "50" "download" "20" } } }
    "11" { "config" { "oslist" "windows" } "manifests" { "public" "222" } }
    "12" { "config" { "language" "polish" } "manifests" { "public" { "gid" "333" } } }
    "13" { "dlcappid" "99" "manifests" { "public" { "gid" "444" } } }
    "14" { "config" { "osarch" "32" } "manifests" { "public" { "gid" "555" } } }
    "15" { "config" { "oslist" "windows" } "manifests" { "secret" { "gid" "666" } } }
    "228983" { "depotfromapp" "228980" "sharedinstall" "1" }
    "branches" { "public" { "buildid" "77" } "secret" { "buildid" "78" "pwdrequired" "1" } }
  }
  "extended" { "listofdlc" "99, 100" }
}"#;

    fn ids(depots: Vec<&Depot>) -> Vec<u32> {
        depots.iter().map(|d| d.id).collect()
    }

    #[test]
    fn picks_depots_for_the_platform_and_language() {
        let app = AppInfo::parse(1, SAMPLE).unwrap();
        assert_eq!((app.name.as_str(), app.build_id), ("Orchard", 77));
        assert_eq!(ids(app.depots_for(Os::Linux, "english")), [10]);
        assert_eq!(ids(app.depots_for(Os::Windows, "english")), [10, 11, 15]);
        // Nothing for the public branch, and other branches fall back to it.
        assert_eq!(app.depots[5].build(PUBLIC), None);
        assert_eq!(app.depots[5].build("secret").unwrap().manifest, 666);
        assert_eq!(app.depots[0].build("secret").unwrap().manifest, 111);
        assert_eq!((app.build_on("secret"), app.build_on("gone")), (78, 77));
        assert!(app.branches[1].needs_password && app.dlc == [99, 100]);
        assert_eq!(ids(app.depots_for(Os::Macos, "polish")), [10, 12]);
        assert_eq!(app.depots[1].build(PUBLIC).unwrap().manifest, 222);
        assert_eq!(app.size_on(Os::Linux, "english", PUBLIC), 50);
        assert_eq!(ids(app.dlc_depots_for(Os::Linux, "english")), [13]);
    }

    #[test]
    fn orders_launch_options_and_skips_betas() {
        let app = AppInfo::parse(1, SAMPLE).unwrap();
        let exe = |os| {
            app.launch_for(os)
                .iter()
                .map(|l| l.executable.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(exe(Os::Linux), ["orchard.sh", "editor.sh"]);
        assert_eq!(exe(Os::Macos), ["Orchard.app"]);
        assert_eq!(exe(Os::Windows), ["orchard.exe"]);
    }
}
