//! Depot manifests: the list of files in a build and the chunks they're made of.

use super::{DepotKey, chunk::MAX_CHUNK, decrypt};
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use protobuf::Message;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use steam_vent_proto_steam::content_manifest::{ContentManifestMetadata, ContentManifestPayload};
use unicode_normalization::UnicodeNormalization;

const PAYLOAD: u32 = 0x71F6_17D0;
const METADATA: u32 = 0x1F48_12BE;
const END: u32 = 0x32C4_15AB;
const MAX_MANIFEST: u64 = 1 << 30;
/// How many links in a row to follow, as on Linux.
const MAX_LINKS: u32 = 40;

const FLAG_USER_CONFIG: u32 = 1 | 2;
const FLAG_EXECUTABLE: u32 = 32 | 128;
const FLAG_DIRECTORY: u32 = 64;
const FLAG_SYMLINK: u32 = 512;

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub files: Vec<File>,
}

#[derive(Debug, Clone)]
pub struct File {
    /// Relative to the install folder, and checked to stay inside it.
    pub path: PathBuf,
    pub size: u64,
    pub kind: Kind,
    pub executable: bool,
    /// Settings the player may have changed; never overwritten.
    pub user_config: bool,
    pub chunks: Vec<Chunk>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub sha: [u8; 20],
    pub offset: u64,
    pub size: u32,
    pub compressed: u32,
}

impl Manifest {
    /// Parse a manifest as served by the content servers (a zip with one entry).
    pub fn from_zip(data: &[u8], key: &DepotKey, depot: u32, id: u64) -> Result<Self> {
        let mut raw = Vec::new();
        zip::ZipArchive::new(Cursor::new(data))?
            .by_index(0)?
            .take(MAX_MANIFEST)
            .read_to_end(&mut raw)?;
        Self::parse(&raw, key, depot, id)
    }

    /// `depot` and `id` are what was asked for; anything else is refused.
    pub fn parse(mut raw: &[u8], key: &DepotKey, depot: u32, id: u64) -> Result<Self> {
        let mut payload = None;
        let mut metadata = None;
        while let Some(magic) = take_u32(&mut raw) {
            if magic == END {
                break;
            }
            let length = take_u32(&mut raw).context("manifest is cut short")? as usize;
            let (section, rest) = raw
                .split_at_checked(length)
                .context("manifest is cut short")?;
            raw = rest;
            match magic {
                PAYLOAD => payload = Some(ContentManifestPayload::parse_from_bytes(section)?),
                METADATA => metadata = Some(ContentManifestMetadata::parse_from_bytes(section)?),
                _ => {} // The signature, or something newer.
            }
        }

        let payload = payload.context("manifest lists no files")?;
        let metadata = metadata.context("manifest doesn't say what it is for")?;
        if (metadata.depot_id(), metadata.gid_manifest()) != (depot, id) {
            bail!("content server sent the wrong manifest");
        }
        let encrypted = metadata.filenames_encrypted();
        let mut files = Vec::with_capacity(payload.mappings.len());
        for entry in &payload.mappings {
            let decode = |name: &str| {
                if encrypted {
                    decrypt_name(name, key)
                } else {
                    Ok(name.to_owned())
                }
            };
            let flags = entry.flags();
            let path = safe_path(&decode(entry.filename())?)?;
            let kind = if flags & FLAG_DIRECTORY != 0 {
                Kind::Directory
            } else if flags & FLAG_SYMLINK != 0 {
                let target = decode(entry.linktarget())?.replace('\\', "/");
                Kind::Symlink(safe_link(&path, &target)?)
            } else {
                Kind::File
            };
            let mut chunks = Vec::new();
            if kind == Kind::File {
                for c in &entry.chunks {
                    let end = c.offset().checked_add(c.cb_original().into());
                    if c.cb_original() > MAX_CHUNK || end.is_none_or(|end| end > entry.size()) {
                        bail!("manifest has a chunk outside its file");
                    }
                    chunks.push(Chunk {
                        sha: c.sha().try_into().context("manifest has a bad chunk id")?,
                        offset: c.offset(),
                        size: c.cb_original(),
                        compressed: c.cb_compressed(),
                    });
                }
            }
            files.push(File {
                path,
                size: entry.size(),
                kind,
                executable: flags & FLAG_EXECUTABLE != 0,
                user_config: flags & FLAG_USER_CONFIG != 0,
                chunks,
            });
        }
        Ok(Manifest { files })
    }
}

/// Merge depots into one file list. Later depots replace earlier files.
pub fn merge(manifests: Vec<(u32, Manifest)>) -> Result<Vec<(u32, File)>> {
    let mut seen = HashSet::new();
    let mut files: Vec<_> = manifests
        .into_iter()
        .rev()
        .flat_map(|(depot, m)| m.files.into_iter().map(move |f| (depot, f)))
        .filter(|(_, f)| seen.insert(f.path.clone()))
        .collect();
    files.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    check_links(&files)?;
    Ok(files)
}

/// Check links as a set. Each can look harmless alone and still lead outside
/// the install folder by passing through another.
fn check_links(files: &[(u32, File)]) -> Result<()> {
    // Whether two spellings name the same file depends on the disk, so the
    // links have to be safe either way.
    follow_links(files, slashed)?;
    follow_links(files, folded)
}

/// A path with the same separator on every system, so that names compare equal
/// however they were put together.
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A name with case and accent encoding evened out, as macOS and Windows
/// compare them.
fn folded(path: &Path) -> String {
    slashed(path)
        .chars()
        // Some Mac disks skip over these invisible characters entirely.
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .nfd()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfd()
        .collect()
}

fn follow_links(files: &[(u32, File)], key: impl Fn(&Path) -> String) -> Result<()> {
    let links: HashMap<String, &Path> = files
        .iter()
        .filter_map(|(_, f)| match &f.kind {
            Kind::Symlink(target) => Some((key(&f.path), target.as_path())),
            _ => None,
        })
        .collect();
    if links.is_empty() {
        return Ok(());
    }
    let mut seen = HashSet::new();
    for (_, file) in files {
        let shown = file.path.display();
        let is_link = matches!(file.kind, Kind::Symlink(_));
        if links.contains_key(&key(&file.path)) && (!is_link || !seen.insert(key(&file.path))) {
            bail!("refusing {shown}, which has the same name as a link");
        }
        if file
            .path
            .ancestors()
            .skip(1)
            .any(|p| links.contains_key(&key(p)))
        {
            bail!("refusing {shown}, which is placed inside a link");
        }
        let Kind::Symlink(target) = &file.kind else {
            continue;
        };
        // Follow the link the way the system would.
        let mut at = file.path.parent().unwrap_or(Path::new("")).to_owned();
        let mut ahead: VecDeque<Component> = target.components().collect();
        let mut followed = 0;
        while let Some(part) = ahead.pop_front() {
            match part {
                Component::Normal(name) => {
                    at.push(name);
                    if let Some(next) = links.get(&key(&at)) {
                        followed += 1;
                        if followed > MAX_LINKS {
                            bail!("refusing {shown}, a link that never ends");
                        }
                        at.pop();
                        for part in next.components().rev() {
                            ahead.push_front(part);
                        }
                    }
                }
                Component::CurDir => {}
                Component::ParentDir if at.pop() => {}
                _ => bail!("refusing {shown}, a link that leaves the install folder"),
            }
        }
    }
    Ok(())
}

fn take_u32(raw: &mut &[u8]) -> Option<u32> {
    let (head, rest) = raw.split_first_chunk::<4>()?;
    *raw = rest;
    Some(u32::from_le_bytes(*head))
}

fn decrypt_name(name: &str, key: &DepotKey) -> Result<String> {
    let compact: String = name.split_ascii_whitespace().collect();
    let plain = decrypt(&BASE64_STANDARD.decode(compact)?, key)?;
    let end = plain.iter().position(|b| *b == 0).unwrap_or(plain.len());
    Ok(String::from_utf8(plain[..end].to_vec())?)
}

/// Accept only paths that stay inside the install folder on every platform.
pub fn safe_path(name: &str) -> Result<PathBuf> {
    let normal = name.replace('\\', "/");
    let mut path = PathBuf::new();
    for part in normal.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let single = matches!(
            Path::new(part).components().collect::<Vec<_>>()[..],
            [Component::Normal(_)]
        );
        // On Windows a colon can name a drive or a hidden data stream.
        if !single || part.contains('\0') || (cfg!(windows) && part.contains(':')) {
            bail!("refusing unsafe file path {name:?}");
        }
        path.push(part);
    }
    if path.as_os_str().is_empty() || normal.starts_with('/') {
        bail!("refusing unsafe file path {name:?}");
    }
    Ok(path)
}

/// A symlink may point anywhere inside the install folder and nowhere else.
fn safe_link(link: &Path, target: &str) -> Result<PathBuf> {
    let mut depth = link.components().count() as i64 - 1;
    for part in Path::new(target).components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            _ => depth = -1,
        }
        if depth < 0 {
            bail!("refusing link that leaves the install folder: {target:?}");
        }
    }
    if target.is_empty() {
        bail!("refusing an empty link");
    }
    Ok(PathBuf::from(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::encrypt;
    use steam_vent_proto_steam::content_manifest::content_manifest_payload::{
        FileMapping, file_mapping::ChunkData,
    };

    const KEY: DepotKey = [3; 32];

    fn mapping(name: &str, flags: u32) -> FileMapping {
        FileMapping {
            filename: Some(BASE64_STANDARD.encode(encrypt(format!("{name}\0").as_bytes(), &KEY))),
            flags: Some(flags),
            size: Some(10),
            ..Default::default()
        }
    }

    fn build(mappings: Vec<FileMapping>) -> Vec<u8> {
        let payload = ContentManifestPayload {
            mappings,
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap();
        let metadata = ContentManifestMetadata {
            filenames_encrypted: Some(true),
            depot_id: Some(1),
            gid_manifest: Some(2),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap();
        let mut out = Vec::new();
        for (magic, body) in [(PAYLOAD, payload), (METADATA, metadata)] {
            out.extend(magic.to_le_bytes());
            out.extend((body.len() as u32).to_le_bytes());
            out.extend(body);
        }
        out.extend(END.to_le_bytes());
        out
    }

    #[test]
    fn reads_encrypted_file_lists() {
        let mut file = mapping("bin\\game", 32);
        file.chunks = vec![ChunkData {
            sha: Some(vec![5; 20]),
            offset: Some(0),
            cb_original: Some(10),
            cb_compressed: Some(4),
            ..Default::default()
        }];
        let manifest = Manifest::parse(&build(vec![mapping("bin", 64), file]), &KEY, 1, 2).unwrap();
        assert_eq!(manifest.files[0].kind, Kind::Directory);
        let game = &manifest.files[1];
        assert_eq!(game.path, Path::new("bin").join("game"));
        assert!(game.executable && game.chunks[0].size == 10);
    }

    #[test]
    fn refuses_paths_that_escape() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "\\\\host\\x",
            "",
            ".",
            "a\0b",
        ] {
            assert!(safe_path(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(Manifest::parse(&build(vec![mapping("..\\..\\x", 0)]), &KEY, 1, 2).is_err());
        assert_eq!(safe_path("./a//b").unwrap(), Path::new("a").join("b"));
    }

    #[test]
    fn refuses_links_that_escape() {
        let link = Path::new("Frame.framework/Resources");
        assert!(safe_link(link, "Versions/Current/Resources").is_ok());
        assert!(safe_link(link, "../sibling").is_ok());
        for bad in ["../../x", "/etc", "a/../../../x", ""] {
            assert!(safe_link(link, bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn refuses_chunks_outside_the_file_and_cut_data() {
        let mut file = mapping("a", 0);
        file.chunks = vec![ChunkData {
            sha: Some(vec![5; 20]),
            offset: Some(u64::MAX),
            cb_original: Some(10),
            ..Default::default()
        }];
        let raw = build(vec![file]);
        assert!(Manifest::parse(&raw, &KEY, 1, 2).is_err());
        assert!(Manifest::parse(&raw[..20], &KEY, 1, 2).is_err());
        assert!(Manifest::parse(&[], &KEY, 1, 2).is_err());
    }

    #[test]
    fn later_depots_win() {
        let one =
            Manifest::parse(&build(vec![mapping("a", 0), mapping("b", 0)]), &KEY, 1, 2).unwrap();
        let two = Manifest::parse(&build(vec![mapping("b", 0)]), &KEY, 1, 2).unwrap();
        let owners: Vec<_> = merge(vec![(1, one), (2, two)])
            .unwrap()
            .into_iter()
            .map(|(depot, f)| (depot, f.path.display().to_string()))
            .collect();
        assert_eq!(owners, [(1, "a".into()), (2, "b".into())]);
    }

    #[test]
    fn refuses_a_manifest_for_something_else() {
        let raw = build(vec![mapping("a", 0)]);
        assert!(Manifest::parse(&raw, &KEY, 1, 2).is_ok());
        assert!(Manifest::parse(&raw, &KEY, 1, 3).is_err());
        assert!(Manifest::parse(&raw, &KEY, 9, 2).is_err());
    }

    fn merge_links(entries: &[(&str, Option<&str>)]) -> Result<Vec<(u32, File)>> {
        let files = entries
            .iter()
            .map(|(path, target)| File {
                path: path.into(),
                size: 0,
                kind: target.map_or(Kind::File, |t| Kind::Symlink(t.into())),
                executable: false,
                user_config: false,
                chunks: Vec::new(),
            })
            .collect();
        merge(vec![(1, Manifest { files })])
    }

    #[test]
    fn refuses_chains_of_links_that_escape() {
        // `d/up` is the root itself, so going up from it leaves the folder.
        assert!(merge_links(&[("d/up", Some("..")), ("out", Some("d/up/.."))]).is_err());
        assert!(merge_links(&[("d/up", Some("..")), ("out", Some("D/UP/.."))]).is_err());
        // Something placed inside a link.
        assert!(merge_links(&[("a", Some("b")), ("a/file", None)]).is_err());
        assert!(merge_links(&[("a", Some("b")), ("a/link", Some("c"))]).is_err());
        // Links that never arrive anywhere.
        assert!(merge_links(&[("a", Some("b")), ("b", Some("a"))]).is_err());
    }

    #[test]
    fn allows_the_links_in_a_mac_framework() {
        let links = [
            ("F.framework/F", Some("Versions/Current/F")),
            ("F.framework/Resources", Some("Versions/Current/Resources")),
            ("F.framework/Versions/A/F", None),
            ("F.framework/Versions/Current", Some("A")),
            ("lib/libx.so", Some("../lib/libx.so.1")),
        ];
        assert_eq!(merge_links(&links).unwrap().len(), 5);
    }

    #[test]
    fn refuses_links_disguised_by_spelling() {
        // The same name to a Mac: composed and decomposed accents, a long s.
        for (one, other) in [
            ("\u{e9}/up", "e\u{301}/up"),
            ("\u{17f}/up", "S/up"),
            ("a\u{200d}/up", "a/up"),
        ] {
            let target = format!("{other}/..");
            assert!(merge_links(&[(one, Some("..")), ("out", Some(&target))]).is_err());
        }
        // Escapes only where case matters: there `D` is not the link `d`.
        let links = [
            ("d", Some("p/q/r")),
            ("e/up", Some("..")),
            ("out", Some("D/../e/up/..")),
        ];
        assert!(merge_links(&links).is_err());
        // A link and a file that become one on some systems.
        assert!(merge_links(&[("Data", Some("x")), ("data", None)]).is_err());
        assert!(merge_links(&[("Data", None), ("data", None)]).is_ok());
    }
}
