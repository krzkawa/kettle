//! Installing, updating, repairing and resuming games.
//!
//! All four are the same operation: compare what's on disk with the current
//! manifest, chunk by chunk, and download whatever differs.

use super::cdn::Cdn;
use super::manifest::{self, Chunk, File, Kind};
use super::{DepotKey, chunk};
use crate::Os;
use crate::appinfo::{AppInfo, Build, Depot, PUBLIC};
use crate::library::{Installed, Library, parents_are_real, remove_files};
use crate::session::Session;
use anyhow::{Context, Result, bail};
use futures_util::{StreamExt, TryStreamExt, stream};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const PARALLEL_DOWNLOADS: usize = 16;
const PARALLEL_CHECKS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Preparing,
    Checking,
    Downloading,
    Finishing,
}

/// Shared with whoever is showing progress.
#[derive(Debug, Default)]
pub struct Progress {
    stage: AtomicU64,
    /// Bytes on disk that are known good.
    done: AtomicU64,
    total: AtomicU64,
    /// Bytes received over the network.
    received: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Snapshot {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
    pub received: u64,
}

impl Progress {
    /// A download part-way through, for showing without a real one.
    pub fn sample(done: u64, total: u64) -> Self {
        let progress = Progress::default();
        progress.enter(Stage::Downloading);
        progress.done.store(done, Ordering::Relaxed);
        progress.total.store(total, Ordering::Relaxed);
        progress
    }

    fn enter(&self, stage: Stage) {
        self.stage.store(stage as u64, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            stage: match self.stage.load(Ordering::Relaxed) {
                0 => Stage::Preparing,
                1 => Stage::Checking,
                2 => Stage::Downloading,
                _ => Stage::Finishing,
            },
            done: self.done.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
            received: self.received.load(Ordering::Relaxed),
        }
    }
}

pub struct Request<'a> {
    pub session: &'a Session,
    pub library: &'a Library,
    pub app: &'a AppInfo,
    pub os: Os,
    pub language: &'a str,
    pub branch: &'a str,
    /// Bytes per second, or 0 for no limit.
    pub speed_limit: u64,
    pub progress: Arc<Progress>,
    pub cancel: CancellationToken,
}

/// Bring a game up to date. Returns `None` if it was cancelled; calling again
/// picks up where it stopped.
pub async fn install(request: Request<'_>) -> Result<Option<Installed>> {
    let cancel = request.cancel.clone();
    tokio::select! {
        result = run(request) => result.map(Some),
        () = cancel.cancelled() => Ok(None),
    }
}

async fn run(request: Request<'_>) -> Result<Installed> {
    let Request {
        session,
        library,
        app,
        os,
        language,
        branch,
        speed_limit,
        progress,
        ..
    } = request;
    progress.enter(Stage::Preparing);

    let base = app.depots_for(os, language);
    if base.is_empty() {
        bail!("{} has nothing to download for {os}", app.name);
    }
    // Asking for a key is how we learn which depots this account may use.
    let mut depots: Vec<Depot> = base
        .into_iter()
        .chain(app.dlc_depots_for(os, language))
        .cloned()
        .collect();
    depots.sort_by_key(|d| app.depots.iter().position(|o| o.id == d.id));
    let keyed: Vec<_> = stream::iter(depots)
        .map(|depot| {
            let (session, app) = (session.clone(), app.id);
            async move {
                let key = session.depot_key(app, depot.id).await?;
                anyhow::Ok((depot, key))
            }
        })
        .buffered(PARALLEL_CHECKS)
        .try_collect()
        .await?;

    let cdn = Cdn::open(session, app.id).await?;
    let mut keys: HashMap<u32, DepotKey> = HashMap::new();
    let mut versions = BTreeMap::new();
    let mut manifests = Vec::new();
    for (depot, key) in keyed {
        let Some(key) = key else {
            if depot.dlc_app.is_none() {
                tracing::warn!(depot = depot.id, "this account can't use this depot");
            }
            continue;
        };
        let (content_app, build) = match depot.from_app {
            Some(other) => {
                let source = session.app_info(other).await?;
                let shared = source.depots.iter().find(|d| d.id == depot.id);
                (other, shared.and_then(|d| d.build(PUBLIC)))
            }
            None => (app.id, depot.build(branch)),
        };
        // A depot that only exists on some other branch.
        let Some(Build { manifest: id, .. }) = build else {
            continue;
        };
        let source_branch = if depot.from_app.is_none() && depot.builds.contains_key(branch) {
            branch
        } else {
            PUBLIC
        };
        manifests.push((
            depot.id,
            cdn.manifest(content_app, depot.id, id, source_branch, &key)
                .await?,
        ));
        keys.insert(depot.id, key);
        versions.insert(depot.id, id);
    }
    if keys.is_empty() {
        bail!(
            "This account can't download {} for {os}. Is it in your library?",
            app.name
        );
    }
    let files = manifest::merge(manifests)?;
    if files.is_empty() {
        bail!("{} has no files for {os}", app.name);
    }

    let previous = library.get(app.id);
    let folder = library.pick_folder(app.id, &app.install_dir)?;
    let dir = library.game_dir(&folder)?;
    let total: u64 = files.iter().map(|(_, f)| f.size).sum();
    progress.total.store(total, Ordering::Relaxed);

    // Record everything we might write before writing any of it, so that an
    // interrupted install can still be resumed or removed.
    let current: BTreeSet<PathBuf> = files.iter().map(|(_, f)| f.path.clone()).collect();
    let mut record = Installed {
        id: app.id,
        name: app.name.clone(),
        folder,
        os,
        language: language.to_owned(),
        build_id: app.build_on(branch),
        branch: branch.to_owned(),
        depots: versions,
        size: total,
        complete: false,
        launch: app.launch_for(os).into_iter().cloned().collect(),
        files: previous
            .iter()
            .flat_map(|p| p.files.iter().cloned())
            .chain(current.iter().cloned())
            .collect(),
    };
    fs::create_dir_all(&dir).with_context(|| format!("couldn't create {}", dir.display()))?;
    library.save(&record)?;

    clear_links(&dir, &record.files, &files)?;

    // Compare against what's already there.
    progress.enter(Stage::Checking);
    let missing: Vec<Vec<Job>> = stream::iter(files.clone())
        .map(|(depot, file)| {
            let (dir, progress) = (dir.clone(), progress.clone());
            async move {
                tokio::task::spawn_blocking(move || prepare(&dir, depot, &file, &progress)).await?
            }
        })
        .buffered(PARALLEL_CHECKS)
        .try_collect()
        .await?;
    let missing: Vec<Job> = missing.into_iter().flatten().collect();

    let needed: u64 = missing.iter().map(|j| u64::from(j.chunk.size)).sum();
    if let Ok(free) = fs4::available_space(&dir)
        && free < needed
    {
        bail!(
            "not enough disk space: {} needed, {} free",
            crate::format_bytes(needed),
            crate::format_bytes(free)
        );
    }

    progress.enter(Stage::Downloading);
    let throttle = Throttle::new(speed_limit);
    stream::iter(missing.into_iter().map(Ok))
        .try_for_each_concurrent(PARALLEL_DOWNLOADS, |job| {
            let (cdn, throttle, progress) = (&cdn, &throttle, progress.clone());
            let key = keys[&job.depot];
            async move {
                throttle.wait_for(job.chunk.compressed).await;
                let data = cdn.chunk(job.depot, job.chunk, &key).await?;
                progress
                    .received
                    .fetch_add(job.chunk.compressed.into(), Ordering::Relaxed);
                let size = data.len() as u64;
                tokio::task::spawn_blocking(move || {
                    write_at(&job.path, job.chunk.offset, &data)
                        .with_context(|| format!("couldn't write {}", job.path.display()))
                })
                .await??;
                progress.done.fetch_add(size, Ordering::Relaxed);
                anyhow::Ok(())
            }
        })
        .await?;

    progress.enter(Stage::Finishing);
    // Old files go first, so no link from a previous version is left to follow.
    let stale = &record.files - &current;
    remove_files(&dir, &stale)?;
    for (_, file) in &files {
        finish(&dir, file)?;
    }
    verify_links(&dir, &files)?;
    record.files = current;
    record.complete = true;
    library.save(&record)?;
    Ok(record)
}

/// Spaces out downloads so that together they stay under a speed limit.
struct Throttle {
    bytes_per_second: u64,
    next: Mutex<Instant>,
}

impl Throttle {
    fn new(bytes_per_second: u64) -> Self {
        Throttle {
            bytes_per_second,
            next: Mutex::new(Instant::now()),
        }
    }

    async fn wait_for(&self, bytes: u32) {
        if self.bytes_per_second == 0 {
            return;
        }
        let start = {
            let mut next = self.next.lock().await;
            let start = (*next).max(Instant::now());
            let seconds = f64::from(bytes) / self.bytes_per_second as f64;
            *next = start + Duration::from_secs_f64(seconds);
            start
        };
        tokio::time::sleep_until(start).await;
    }
}

struct Job {
    depot: u32,
    path: PathBuf,
    chunk: Chunk,
}

/// Get a file ready for writing and list the chunks it still needs.
fn prepare(dir: &Path, depot: u32, file: &File, progress: &Progress) -> Result<Vec<Job>> {
    if !parents_are_real(dir, &file.path) {
        bail!("{} would be written through a link", file.path.display());
    }
    let path = dir.join(&file.path);
    match file.kind {
        Kind::Directory => {
            fs::create_dir_all(&path)?;
            return Ok(Vec::new());
        }
        Kind::Symlink(_) => return Ok(Vec::new()),
        Kind::File => {}
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::symlink_metadata(&path).ok();
    if file.user_config && existing.as_ref().is_some_and(|m| m.is_file()) {
        progress.done.fetch_add(file.size, Ordering::Relaxed);
        return Ok(Vec::new());
    }
    if existing.as_ref().is_some_and(|m| m.is_symlink()) {
        fs::remove_file(&path)?;
    }
    let had_data = existing.is_some_and(|m| m.is_file() && m.len() > 0);
    make_writable(&path)?;
    let mut handle = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("couldn't open {}", path.display()))?;
    handle.set_len(file.size)?;

    let mut missing = Vec::new();
    let mut buffer = Vec::new();
    for chunk in &file.chunks {
        if had_data {
            buffer.resize(chunk.size as usize, 0);
            handle.seek(SeekFrom::Start(chunk.offset))?;
            handle.read_exact(&mut buffer)?;
            if chunk::matches(&buffer, &chunk.sha) {
                progress
                    .done
                    .fetch_add(chunk.size.into(), Ordering::Relaxed);
                continue;
            }
        }
        missing.push(Job {
            depot,
            path: path.clone(),
            chunk: *chunk,
        });
    }
    Ok(missing)
}

/// Remove links left by an earlier version, unless this version has the very
/// same one. Otherwise files meant for a new folder could follow an old link.
fn clear_links(dir: &Path, known: &BTreeSet<PathBuf>, files: &[(u32, File)]) -> Result<()> {
    let wanted: HashMap<&Path, &Path> = files
        .iter()
        .filter_map(|(_, f)| match &f.kind {
            Kind::Symlink(target) => Some((f.path.as_path(), target.as_path())),
            _ => None,
        })
        .collect();
    // Parents sort first, so a link is gone before anything inside it is looked at.
    for relative in known {
        // This list can come from a saved record, so don't take it on trust.
        let relative = manifest::safe_path(&relative.to_string_lossy())?;
        let path = dir.join(&relative);
        if parents_are_real(dir, &relative)
            && let Ok(target) = fs::read_link(&path)
            && wanted.get(relative.as_path()) != Some(&target.as_path())
        {
            fs::remove_file(&path)
                .with_context(|| format!("couldn't remove the old link {}", path.display()))?;
        }
    }
    Ok(())
}

/// Ask the system where each link leads, in case the disk treats names in a way
/// the manifest check didn't foresee. Removes any that lead outside.
fn verify_links(dir: &Path, files: &[(u32, File)]) -> Result<()> {
    let root = fs::canonicalize(dir)?;
    let mut refused = None;
    for (_, file) in files {
        let path = dir.join(&file.path);
        if matches!(file.kind, Kind::Symlink(_))
            && fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink())
            && !leads_inside(&root, &path, 0)
        {
            fs::remove_file(&path)?;
            refused.get_or_insert(file.path.display());
        }
    }
    match refused {
        Some(path) => bail!("{path} leads outside the game's folder"),
        None => Ok(()),
    }
}

/// Whether a link certainly ends up under `root`. A link to something missing
/// counts only if the place it would be created is inside too.
fn leads_inside(root: &Path, link: &Path, followed: u32) -> bool {
    match fs::canonicalize(link) {
        Ok(end) => return end.starts_with(root),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && followed < 40 => {}
        Err(_) => return false,
    }
    let (Some(parent), Ok(target)) = (link.parent(), fs::read_link(link)) else {
        return false;
    };
    let full = parent.join(target);
    let Some((existing, real)) = full
        .ancestors()
        .find_map(|p| Some((p, fs::canonicalize(p).ok()?)))
    else {
        return false;
    };
    let Ok(missing) = full.strip_prefix(existing) else {
        return false;
    };
    let mut parts = missing.components();
    let plain = missing
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    // The first missing part may itself be a link to something missing.
    let next = parts.next().map(|part| real.join(part));
    let next_is_safe = next.is_none_or(|next| {
        !fs::symlink_metadata(&next).is_ok_and(|m| m.is_symlink())
            || leads_inside(root, &next, followed + 1)
    });
    real.starts_with(root) && plain && next_is_safe
}

fn finish(dir: &Path, file: &File) -> Result<()> {
    // Check again: links are created here, after `prepare` looked.
    if !parents_are_real(dir, &file.path) {
        bail!("{} would be written through a link", file.path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let path = dir.join(&file.path);
        if let Kind::Symlink(target) = &file.kind {
            if fs::read_link(&path).is_ok_and(|t| t == *target) {
                return Ok(());
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_dir()) {
                fs::remove_file(&path)?;
            }
            symlink(target, &path)
                .with_context(|| format!("couldn't create the link {}", path.display()))?;
        } else if file.kind == Kind::File && file.executable {
            if !fs::symlink_metadata(&path)?.is_file() {
                bail!("{} is not an ordinary file", path.display());
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

fn make_writable(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::metadata(path)
        && meta.permissions().readonly()
    {
        let mut permissions = meta.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

fn write_at(path: &Path, offset: u64, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = OpenOptions::new().write(true).open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::{Digest, Sha1};

    fn file(path: &str, parts: &[&[u8]]) -> File {
        let mut offset = 0;
        let chunks = parts
            .iter()
            .map(|p| {
                let chunk = Chunk {
                    sha: Sha1::digest(p).into(),
                    offset,
                    size: p.len() as u32,
                    compressed: 0,
                };
                offset += p.len() as u64;
                chunk
            })
            .collect();
        File {
            path: path.into(),
            size: offset,
            kind: Kind::File,
            executable: false,
            user_config: false,
            chunks,
        }
    }

    #[tokio::test]
    async fn downloads_stay_under_the_limit() {
        let throttle = Throttle::new(10_000);
        let start = Instant::now();
        for _ in 0..4 {
            throttle.wait_for(1000).await;
        }
        // The first goes straight away; three more wait a tenth of a second each.
        assert!(start.elapsed() >= Duration::from_millis(295));
        let start = Instant::now();
        Throttle::new(0).wait_for(u32::MAX).await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn only_differing_chunks_are_fetched() {
        let temp = tempfile::tempdir().unwrap();
        let progress = Progress::default();
        let wanted = file("a/b", &[b"one", b"two", b"three"]);

        let jobs = prepare(temp.path(), 1, &wanted, &progress).unwrap();
        assert_eq!(jobs.len(), 3);
        for (job, data) in jobs.iter().zip([&b"one"[..], b"two", b"three"]) {
            write_at(&job.path, job.chunk.offset, data).unwrap();
        }
        assert!(
            prepare(temp.path(), 1, &wanted, &progress)
                .unwrap()
                .is_empty()
        );

        fs::write(temp.path().join("a/b"), "oneTWOthreeextra").unwrap();
        let progress = Progress::default();
        let jobs = prepare(temp.path(), 1, &wanted, &progress).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].chunk.offset, 3);
        assert_eq!(progress.snapshot().done, 8);
        assert_eq!(fs::metadata(temp.path().join("a/b")).unwrap().len(), 11);
    }

    #[test]
    fn player_settings_are_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("cfg"), "mine").unwrap();
        let mut wanted = file("cfg", &[b"default"]);
        wanted.user_config = true;
        assert!(
            prepare(temp.path(), 1, &wanted, &Progress::default())
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(temp.path().join("cfg")).unwrap(), b"mine");
    }

    #[cfg(unix)]
    #[test]
    fn never_writes_through_a_link() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, outside) = (temp.path().join("game"), temp.path().join("outside"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("data")).unwrap();
        assert!(prepare(&dir, 1, &file("data/x", &[b"x"]), &Progress::default()).is_err());

        fs::write(outside.join("target"), "keep").unwrap();
        std::os::unix::fs::symlink(outside.join("target"), dir.join("y")).unwrap();
        prepare(&dir, 1, &file("y", &[b"new"]), &Progress::default()).unwrap();
        assert_eq!(fs::read(outside.join("target")).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn never_creates_a_link_through_a_link() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, outside) = (temp.path().join("game"), temp.path().join("outside"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x"), "keep").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("data")).unwrap();
        let mut link = file("data/x", &[]);
        link.kind = Kind::Symlink("elsewhere".into());
        assert!(finish(&dir, &link).is_err());
        assert_eq!(fs::read(outside.join("x")).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_can_replace_a_link_from_an_older_version() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, outside) = (temp.path().join("game"), temp.path().join("outside"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("data")).unwrap();
        let mut folder = file("data", &[]);
        folder.kind = Kind::Directory;
        let wanted = [(1, folder), (1, file("data/x", &[b"x"]))];
        let known = wanted.iter().map(|(_, f)| f.path.clone()).collect();

        clear_links(&dir, &known, &wanted).unwrap();
        for (_, file) in &wanted {
            prepare(&dir, 1, file, &Progress::default()).unwrap();
        }
        assert!(fs::symlink_metadata(dir.join("data")).unwrap().is_dir());
        assert!(!outside.join("x").exists());
    }

    #[cfg(unix)]
    #[test]
    fn never_changes_permissions_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (dir, outside) = (temp.path().join("game"), temp.path().join("outside"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(&outside, "x").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("run")).unwrap();
        let mut program = file("run", &[]);
        program.executable = true;
        assert!(finish(&dir, &program).is_err());
        let mode = fs::metadata(&outside).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_checked_where_they_really_land() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, outside) = (temp.path().join("game"), temp.path().join("outside"));
        fs::create_dir_all(dir.join("real")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("mine")).unwrap();
        let link = |path: &str, target: &str| {
            let mut link = file(path, &[]);
            link.kind = Kind::Symlink(target.into());
            (1, link)
        };
        let (good, bad) = (link("good", "real"), link("bad", "mine"));
        finish(&dir, &good.1).unwrap();
        assert!(verify_links(&dir, &[good]).is_ok());
        finish(&dir, &bad.1).unwrap();
        assert!(verify_links(&dir, &[bad]).is_err());
        assert!(fs::symlink_metadata(dir.join("bad")).is_err());

        // Links to things that don't exist, directly and through another link.
        let (inside, outward) = (link("later", "real/new"), link("new", "mine/new"));
        let chained = link("chain", "new");
        for (_, link) in [&inside, &outward, &chained] {
            finish(&dir, link).unwrap();
        }
        assert!(verify_links(&dir, std::slice::from_ref(&inside)).is_ok());
        assert!(verify_links(&dir, &[inside, chained, outward]).is_err());
        for gone in ["chain", "new"] {
            assert!(fs::symlink_metadata(dir.join(gone)).is_err(), "{gone}");
        }
        assert!(fs::symlink_metadata(dir.join("later")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_record_cannot_point_outside() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("game");
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("anywhere", temp.path().join("theirs")).unwrap();
        let known = [PathBuf::from("../theirs")].into();
        assert!(clear_links(&dir, &known, &[]).is_err());
        assert!(fs::symlink_metadata(temp.path().join("theirs")).is_ok());
    }
}
