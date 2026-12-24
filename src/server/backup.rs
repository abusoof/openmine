//! World backups: `save hold`, `save query`, copy each file to its listed length, `save resume`.
//! A backup is a plain folder: `<backups>\<world id>\YYYY-MM-DD_HHMM\`. Only the packs in it are
//! one zip each, which backups share while a pack stays the same: a world can hold over ten
//! thousand small pack files, and Windows takes a millisecond or two to make each one, a hard link
//! too (measured 2026-12-24: 13,000 files, 25 to 30 seconds for every mod added or removed).

use crate::app::config::WorldConfig;
use crate::error::{Error, Result};
use crate::server::layout::{hard_link_or_copy, read_dir};
use crate::server::output::Line;
use crate::server::packs::link_dir;
use crate::server::seen::{listed, mark};
use crate::zip::{Entry, Zip, files_under, read_whole, write_with, written_size};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const QUERY_EVERY: Duration = Duration::from_secs(1);
const READY_LIMIT: Duration = Duration::from_secs(60);
/// The world's own settings, kept with each backup.
pub const SETTINGS: [&str; 4] = ["server.properties", "allowlist.json", "permissions.json", crate::server::players::SEEN_FILE];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupStep {
    Hold,
    Query,
    Copy(Vec<(String, u64)>),
    Resume,
    Done(Result<PathBuf>),
}

/// One backup of a running server, with no I/O. `Resume` always comes before `Done`.
pub struct BackupRun {
    started: Instant,
    next_query: Instant,
    ready: bool,
    over: bool,
}

impl BackupRun {
    pub fn start(now: Instant) -> (BackupRun, Vec<BackupStep>) {
        let run = BackupRun { started: now, next_query: now + QUERY_EVERY, ready: false, over: false };
        (run, vec![BackupStep::Hold, BackupStep::Query])
    }

    pub fn is_over(&self) -> bool {
        self.over
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        if self.over {
            None
        } else if self.ready {
            Some(self.started + READY_LIMIT)
        } else {
            Some(self.next_query.min(self.started + READY_LIMIT))
        }
    }

    pub fn on_line(&mut self, line: &Line) -> Vec<BackupStep> {
        match line {
            _ if self.over => vec![],
            Line::SaveReady => {
                self.ready = true;
                vec![]
            }
            Line::SaveFiles(files) if self.ready => {
                self.over = true;
                vec![BackupStep::Copy(files.clone())]
            }
            _ => vec![],
        }
    }

    /// The copy has finished, well or not.
    pub fn copied(&mut self, result: Result<PathBuf>) -> Vec<BackupStep> {
        self.over = true;
        vec![BackupStep::Resume, BackupStep::Done(result)]
    }

    pub fn tick(&mut self, now: Instant) -> Vec<BackupStep> {
        if self.over {
            return vec![];
        }
        if now >= self.started + READY_LIMIT {
            return self.copied(Err(Error::Invalid("The server did not get the world ready for copying in 60 s. Try again later.".into())));
        }
        if !self.ready && now >= self.next_query {
            self.next_query = now + QUERY_EVERY;
            return vec![BackupStep::Query];
        }
        vec![]
    }
}

/// Where a world's backups go. A chosen folder on a drive that is not there falls back to
/// `<home>\backups`, with a warning to show.
/// The file that names the folder backups go to when a world has none of its own.
pub fn default_root_file(home: &Path) -> PathBuf {
    home.join("backup_folder.txt")
}

/// The chosen default backup folder, if any.
pub fn default_root(home: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(default_root_file(home)).ok()?;
    let dir = PathBuf::from(text.trim());
    dir.is_absolute().then_some(dir)
}

pub fn backup_dir(home: &Path, world: &WorldConfig) -> (PathBuf, Option<String>) {
    let default = home.join("backups").join(&world.id);
    match world.backup.dir.clone().or_else(|| default_root(home)).as_ref() {
        None => (default, None),
        Some(dir) => {
            let root_exists = dir.ancestors().last().is_some_and(Path::exists);
            if dir.is_absolute() && (dir.exists() || root_exists) {
                (dir.join(&world.id), None)
            } else {
                let warning = format!("The backup folder {} is not available (is the drive plugged in?). Backing up to {} instead.", dir.display(), default.display());
                (default, Some(warning))
            }
        }
    }
}

/// A name from the server's list, as a path that stays inside `root`.
fn inside(root: &Path, name: &str) -> Result<PathBuf> {
    let relative = Path::new(name);
    if relative.components().all(|c| matches!(c, Component::Normal(_))) {
        Ok(root.join(relative))
    } else {
        Err(Error::Protocol(format!("the server listed a file outside the world: {name}")))
    }
}

/// Copies the first `length` bytes of each listed file, which is what the server promises is
/// complete while it holds saving.
pub fn copy_truncated(src_root: &Path, files: &[(String, u64)], target: &Path) -> Result<()> {
    for (name, length) in files {
        let (from, to) = (inside(src_root, name)?, inside(target, name)?);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io("creating a backup folder", &e))?;
        }
        let source = std::fs::File::open(&from).map_err(|e| Error::io("reading a world file", &e))?;
        let mut copy = std::fs::File::create(&to).map_err(|e| Error::io("writing a backup file", &e))?;
        let copied = std::io::copy(&mut source.take(*length), &mut copy).map_err(|e| Error::io("writing a backup file", &e))?;
        if copied != *length {
            return Err(Error::Invalid(format!("{name} was shorter than the server said. Try the backup again.")));
        }
        copy.flush().map_err(|e| Error::io("writing a backup file", &e))?;
    }
    Ok(())
}

/// Copies the world's settings next to its saved files.
fn copy_settings(world_dir: &Path, target: &Path) -> Result<()> {
    for name in SETTINGS {
        let from = world_dir.join(name);
        if from.exists() {
            std::fs::copy(&from, target.join(name)).map_err(|e| Error::io("copying a settings file", &e))?;
        }
    }
    Ok(())
}

/// What `make` says when a backup of this minute exists already.
pub const MADE_THIS_MINUTE: &str = "A backup was made less than a minute ago.";

/// Builds a backup in `<target>.tmp` with `fill`, then names it `target`. Never replaces one.
pub fn make(world_dir: &Path, target: &Path, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    if target.exists() {
        return Err(Error::Invalid(MADE_THIS_MINUTE.into()));
    }
    let mut name = target.as_os_str().to_owned();
    name.push(".tmp");
    let staging = PathBuf::from(name);
    let _ = std::fs::remove_dir_all(&staging);
    let result = std::fs::create_dir_all(&staging)
        .map_err(|e| Error::io("creating a backup folder", &e))
        .and_then(|()| fill(&staging))
        .and_then(|()| copy_settings(world_dir, &staging))
        .and_then(|()| std::fs::rename(&staging, target).map_err(|e| Error::io("naming a backup folder", &e)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// A backup of a world whose server is not running: a plain copy.
pub fn backup_offline(world_dir: &Path, level: &str, target: &Path) -> Result<()> {
    let level_dir = inside(&world_dir.join("worlds"), level)?;
    if !level_dir.is_dir() {
        return Err(Error::Invalid(format!("The world folder {} does not exist yet. Start the world once first.", level_dir.display())));
    }
    let earlier = saved_levels(target.parent().unwrap_or(target));
    make(world_dir, target, |staging| {
        let staged = staging.join("worlds").join(level);
        std::fs::create_dir_all(&staged).map_err(|e| Error::io("creating a backup folder", &e))?;
        for entry in read_dir(&level_dir)? {
            let (path, to) = (entry.path(), staged.join(entry.file_name()));
            match path.is_dir() {
                true if holds_packs(&entry.file_name()) => keep_packs(&path, &to, &earlier)?,
                true => copy_dir(&path, &to)?,
                false => copy_file(&path, &to)?,
            }
        }
        Ok(())
    })
}

/// The end of the name of a pack that a backup keeps as one file: `<folder>.<mark>.oc24.zip`.
const PACKED: &str = ".oc24.zip";

/// Whether this folder of a level holds its packs.
fn holds_packs(name: &OsStr) -> bool {
    ["behavior_packs", "resource_packs"].iter().any(|folder| name.eq_ignore_ascii_case(folder))
}

/// The folder and the mark ([`mark`]) in the name of a pack that a backup keeps as one file.
fn packed(name: &str) -> Option<(&str, &str)> {
    let (folder, mark) = name.strip_suffix(PACKED)?.rsplit_once('.')?;
    (!folder.is_empty() && !folder.contains('/') && mark.len() == 16 && mark.bytes().all(|b| b.is_ascii_hexdigit())).then_some((folder, mark))
}

/// Puts the packs of a level's folder `from` into a backup, each as one file. A pack that is as it
/// was in one of the `earlier` backups shares the file it has there.
fn keep_packs(from: &Path, to: &Path, earlier: &[PathBuf]) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io("creating a backup folder", &e))?;
    let kind = from.file_name().unwrap_or_default();
    for entry in read_dir(from)? {
        let (path, folder) = (entry.path(), entry.file_name());
        if !path.is_dir() {
            copy_file(&path, &to.join(&folder))?;
            continue;
        }
        let files = listed(&path)?;
        let name = format!("{}.{}{PACKED}", folder.to_string_lossy(), mark(&files));
        let size = written_size(files.iter().map(|file| (file.name.as_str(), file.size)));
        let target = to.join(&name);
        // One that was cut off must not go from backup to backup. Its size tells, without opening it.
        let whole = |file: &PathBuf| std::fs::metadata(file).is_ok_and(|about| about.is_file() && about.len() == size);
        let known = earlier.iter().map(|level| level.join(kind).join(&name)).find(whole);
        if known.is_some_and(|file| hard_link_or_copy(&file, &target).is_ok()) {
            continue;
        }
        let files: Vec<(String, PathBuf)> = files.into_iter().map(|file| (file.name, file.path)).collect();
        if crate::zip::write(&target, &files).is_err() {
            // More than one zip can hold: then as a folder.
            let _ = std::fs::remove_file(&target);
            copy_dir(&path, &to.join(&folder))?;
        }
    }
    Ok(())
}

/// The level folders in the finished backups in `dir`, newest first.
fn saved_levels(dir: &Path) -> Vec<PathBuf> {
    let levels = |name: String| std::fs::read_dir(dir.join(name).join("worlds")).into_iter().flatten().flatten().map(|e| e.path());
    stamps(dir).into_iter().flat_map(levels).filter(|path| path.is_dir()).collect()
}

/// Copies a backup's level folder to `to`, every pack as a folder again. A pack that `live`, the
/// level folder of the world now, still has as it was comes from there: links are faster to make.
pub fn copy_saved_level(saved: &Path, to: &Path, live: Option<&Path>) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io("creating the world folder", &e))?;
    for entry in read_dir(saved)? {
        let (path, name) = (entry.path(), entry.file_name());
        let target = to.join(&name);
        if !path.is_dir() {
            copy_file(&path, &target)?;
            continue;
        }
        if !holds_packs(&name) {
            copy_dir(&path, &target)?;
            continue;
        }
        std::fs::create_dir_all(&target).map_err(|e| Error::io("creating a pack folder", &e))?;
        for pack in read_dir(&path)? {
            let (path, file) = (pack.path(), pack.file_name());
            if path.is_dir() {
                copy_dir(&path, &target.join(&file))?;
            } else if let Some((folder, was)) = packed(&file.to_string_lossy()) {
                let now = live.map(|level| level.join(&name).join(folder)).filter(|now| listed(now).is_ok_and(|files| mark(&files) == was));
                match now {
                    Some(now) => link_dir(&now, &target.join(folder))?,
                    None => Zip::open(&path)?.extract(&target.join(folder), "")?,
                }
            } else {
                copy_file(&path, &target.join(&file))?;
            }
        }
    }
    Ok(())
}

/// Writes a backup's level folder as a `.mcworld` file, every pack as a folder again.
pub fn export_saved_level(saved: &Path, to: &Path) -> Result<()> {
    enum Bytes {
        Disk(PathBuf),
        Zip(usize, Entry),
    }
    let mut zips = Vec::new();
    let mut files = Vec::new();
    for (name, path) in files_under(saved, "")? {
        let folder = name.split_once('/').filter(|(kind, _)| holds_packs(OsStr::new(kind))).and_then(|(kind, file)| Some(format!("{kind}/{}", packed(file)?.0)));
        let Some(folder) = folder else {
            files.push((name, Bytes::Disk(path)));
            continue;
        };
        let zip = Zip::open(&path)?;
        files.extend(zip.entries.iter().filter(|e| !e.is_dir()).map(|e| (format!("{folder}/{}", e.name), Bytes::Zip(zips.len(), e.clone()))));
        zips.push(zip);
    }
    write_with(to, &files, |bytes| match bytes {
        Bytes::Disk(path) => read_whole(path),
        Bytes::Zip(at, entry) => zips[*at].read(entry),
    })
}

/// The files of a world's level folder that are not world data but go with it: its packs,
/// their lists, the record of the mods added to it, and what people picked for them.
pub const PACK_FILES: [&str; 8] = [
    "behavior_packs",
    "resource_packs",
    "world_behavior_packs.json",
    "world_resource_packs.json",
    "world_behavior_pack_settings.json",
    "oc24_mods.json",
    "oc24_order.json",
    "oc24_subpacks.json",
];

/// Copies a world's packs and mod records next to a backup's copy of its level files. A running
/// world's backup copies only what the server lists, which leaves these out. `backups`: the folder
/// with the world's other backups.
pub fn copy_world_packs(live_level: &Path, staged_level: &Path, backups: &Path) -> Result<()> {
    let earlier = saved_levels(backups);
    for name in PACK_FILES {
        let from = live_level.join(name);
        if from.is_dir() {
            keep_packs(&from, &staged_level.join(name), &earlier)?;
        } else if from.is_file() {
            std::fs::create_dir_all(staged_level).map_err(|e| Error::io("creating a backup folder", &e))?;
            copy_file(&from, &staged_level.join(name))?;
        }
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to).map(drop).map_err(|e| Error::io("copying a world file", &e))
}

pub(crate) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io("creating a backup folder", &e))?;
    for entry in read_dir(from)? {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()))?;
        } else {
            copy_file(&path, &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn is_stamp(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 15
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'_',
            _ => c.is_ascii_digit(),
        })
}

/// A finished backup: its folder name (`2026-12-15_0400`) and the bytes of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    pub name: String,
    pub bytes: u64,
}

fn size_of(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).map_or(0, |d| d.flatten().map(|e| size_of(&e.path())).sum()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// The names of the finished backups in `dir`, newest first.
fn stamps(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_stamp(n)).collect();
    names.sort_by(|a, b| b.cmp(a));
    names
}

/// The finished backups in `dir`, newest first.
pub fn list(dir: &Path) -> Vec<BackupInfo> {
    stamps(dir).into_iter().map(|name| BackupInfo { bytes: size_of(&dir.join(&name)), name }).collect()
}

/// Whether `name` is a finished backup's folder name.
pub fn is_backup_name(name: &str) -> bool {
    is_stamp(name)
}

/// Settings the engine itself writes, which a restore keeps as they are now.
const MANAGED: [&str; 5] = ["level-name", "server-port", "server-portv6", "server-public-ip", "server-udp-ports"];

/// Puts a backup in place of the world's level folder `worlds\<level>`, and its settings files.
/// The backup is copied next to the world first and swapped in only after `before_swap` (which
/// backs the world up) succeeds, so a failure leaves the world as it was.
/// Puts `worlds\<level>.old` back when `worlds\<level>` is missing: a restore that was cut off
/// between its two renames leaves the world only there. True when it put the folder back.
pub fn recover_level(world_dir: &Path, level: &str) -> Result<bool> {
    let worlds = world_dir.join("worlds");
    let (live, old) = (inside(&worlds, level)?, worlds.join(format!("{level}.old")));
    if live.exists() || !old.is_dir() {
        return Ok(false);
    }
    std::fs::rename(&old, &live).map_err(|e| Error::io("putting the world back after a cut-off restore", &e))?;
    Ok(true)
}

pub fn restore_into(backup: &Path, world_dir: &Path, level: &str, before_swap: impl FnOnce() -> Result<()>) -> Result<()> {
    let saved_level = crate::server::properties::Properties::load(&backup.join("server.properties")).ok().and_then(|p| p.get("level-name").map(String::from));
    let source = backup.join("worlds").join(saved_level.as_deref().unwrap_or(level));
    if !source.is_dir() {
        return Err(Error::Invalid("That backup has no world folder.".into()));
    }
    // Before the safety backup, so it holds the world a cut-off restore left aside.
    recover_level(world_dir, level)?;
    let worlds = world_dir.join("worlds");
    let (live, staged, old) = (inside(&worlds, level)?, worlds.join(format!("{level}.restoring")), worlds.join(format!("{level}.old")));
    let _ = std::fs::remove_dir_all(&staged);
    let mut settings = Vec::new();
    let prepared = copy_saved_level(&source, &staged, Some(&live)).and_then(|()| {
        for name in SETTINGS {
            if let Ok(text) = std::fs::read(backup.join(name)) {
                settings.push((name, text));
            }
        }
        before_swap()
    });
    if let Err(e) = prepared {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);
    if live.exists() {
        std::fs::rename(&live, &old).map_err(|e| Error::io("moving the world aside", &e))?;
    }
    if let Err(e) = std::fs::rename(&staged, &live) {
        let _ = std::fs::rename(&old, &live);
        return Err(Error::io("putting the backup in place", &e));
    }
    let _ = std::fs::remove_dir_all(&old);
    for (name, bytes) in settings {
        let path = world_dir.join(name);
        if name == "server.properties" {
            let now = crate::server::properties::Properties::load(&path).ok();
            let mut props = crate::server::properties::Properties::parse(&String::from_utf8_lossy(&bytes));
            for key in MANAGED {
                match now.as_ref().and_then(|p| p.get(key)) {
                    Some(value) => props.set(key, value),
                    None => props.remove(key),
                }
            }
            props.save(&path)?;
        } else {
            std::fs::write(&path, bytes).map_err(|e| Error::io("restoring a settings file", &e))?;
        }
    }
    Ok(())
}

/// The name of the newest finished backup in `dir`, like `2026-12-15_0400`.
pub fn newest(dir: &Path) -> Option<String> {
    stamps(dir).into_iter().next()
}

/// Keeps the newest `keep` backups and removes unfinished ones. Other folders are left alone.
pub fn prune(dir: &Path, keep: u32) -> Result<()> {
    let mut stamps = Vec::new();
    for entry in crate::server::layout::read_dir(dir)? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_stamp(&name) {
            stamps.push(name);
        } else if name.strip_suffix(".tmp").is_some_and(is_stamp) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    stamps.sort();
    let extra = stamps.len().saturating_sub(keep.max(1) as usize);
    for name in &stamps[..extra] {
        // Out of the list at once: one with thousands of files takes seconds to go. What a cut-off
        // removal leaves counts as unfinished, and goes the next time.
        let (old, going) = (dir.join(name), dir.join(format!("{name}.tmp")));
        let going = if std::fs::rename(&old, &going).is_ok() { going } else { old };
        std::fs::remove_dir_all(going).map_err(|e| Error::io("removing an old backup", &e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::fake::TempDir;
    use std::fs;
    use std::time::{Duration, Instant};

    fn files() -> Vec<(String, u64)> {
        vec![("L/db/1.ldb".into(), 4)]
    }

    #[test]
    fn steps_are_hold_query_copy_resume() {
        let t = Instant::now();
        let (mut run, first) = BackupRun::start(t);
        assert_eq!(first, [BackupStep::Hold, BackupStep::Query]);
        assert_eq!(run.tick(t + Duration::from_millis(500)), []);
        assert_eq!(run.tick(t + Duration::from_secs(1)), [BackupStep::Query]);
        assert_eq!(run.on_line(&Line::Other), []);
        assert_eq!(run.on_line(&Line::SaveFiles(files())), [], "a list before the ready line is not ours");
        assert_eq!(run.on_line(&Line::SaveReady), []);
        assert_eq!(run.tick(t + Duration::from_secs(2)), [], "no more queries once ready");
        assert_eq!(run.on_line(&Line::SaveFiles(files())), [BackupStep::Copy(files())]);
        let done = run.copied(Ok(PathBuf::from("b")));
        assert_eq!(done, [BackupStep::Resume, BackupStep::Done(Ok(PathBuf::from("b")))]);
    }

    #[test]
    fn resume_is_sent_when_copying_fails() {
        let t = Instant::now();
        let (mut run, _) = BackupRun::start(t);
        run.on_line(&Line::SaveReady);
        run.on_line(&Line::SaveFiles(files()));
        let failed = run.copied(Err(Error::Invalid("disk full".into())));
        assert_eq!(failed, [BackupStep::Resume, BackupStep::Done(Err(Error::Invalid("disk full".into())))]);
        // And a copy into a place that cannot be made is an error, not a panic.
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        fs::write(dir.0.join("blocker"), "a file, not a folder").unwrap();
        assert!(copy_truncated(&dir.0, &[("blocker".into(), 1)], &dir.0.join("blocker").join("x")).is_err());
    }

    #[test]
    fn resume_is_sent_when_query_never_answers() {
        let t = Instant::now();
        let (mut run, _) = BackupRun::start(t);
        assert_eq!(run.tick(t + Duration::from_secs(59)), [BackupStep::Query]);
        let late = run.tick(t + Duration::from_secs(60));
        assert_eq!(late[0], BackupStep::Resume);
        assert!(matches!(&late[1], BackupStep::Done(Err(e)) if e.to_string().contains("60 s")), "{late:?}");
        assert!(run.is_over());
    }

    #[test]
    fn files_are_truncated_to_the_listed_length() {
        let dir = TempDir::new();
        let (src, target) = (dir.0.join("worlds"), dir.0.join("backup"));
        fs::create_dir_all(src.join("My World/db")).unwrap();
        fs::write(src.join("My World/db/a b.ldb"), "0123456789").unwrap();
        fs::write(src.join("My World/level.dat"), "abc").unwrap();
        copy_truncated(&src, &[("My World/db/a b.ldb".into(), 4), ("My World/level.dat".into(), 3)], &target).unwrap();
        assert_eq!(fs::read_to_string(target.join("My World/db/a b.ldb")).unwrap(), "0123");
        assert_eq!(fs::read_to_string(target.join("My World/level.dat")).unwrap(), "abc");
        assert!(copy_truncated(&src, &[("../outside".into(), 1)], &target).is_err(), "names stay inside the world");
    }

    #[test]
    fn prune_keeps_the_newest_and_ignores_other_folders() {
        let dir = TempDir::new();
        for day in 1..=9 {
            fs::create_dir_all(dir.0.join(format!("2026-12-0{day}_0400"))).unwrap();
        }
        fs::create_dir_all(dir.0.join("keep me")).unwrap();
        fs::create_dir_all(dir.0.join("2026-11-30_0400.tmp")).unwrap();
        prune(&dir.0, 7).unwrap();
        let mut left: Vec<String> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut wanted: Vec<String> = (3..=9).map(|d| format!("2026-12-0{d}_0400")).collect();
        wanted.push("keep me".into());
        assert_eq!(left, wanted);
    }

    #[test]
    fn missing_drive_falls_back_with_a_warning() {
        let home = PathBuf::from(r"C:\MinecraftServer");
        let mut world = WorldConfig { id: "a1".into(), ..WorldConfig::default() };
        assert_eq!(backup_dir(&home, &world), (home.join(r"backups\a1"), None));
        world.backup.dir = Some(PathBuf::from(r"Q:\nothing"));
        if !Path::new(r"Q:\").exists() {
            let (dir, warning) = backup_dir(&home, &world);
            assert_eq!(dir, home.join(r"backups\a1"));
            assert!(warning.unwrap().contains(r"Q:\nothing"));
        }
        world.backup.dir = Some(std::env::temp_dir().join("oc24 backups"));
        assert_eq!(backup_dir(&home, &world), (std::env::temp_dir().join(r"oc24 backups\a1"), None));
    }

    #[test]
    fn offline_backup_copies_the_world_and_its_settings() {
        let dir = TempDir::new();
        let world = dir.0.join("worlds/a1");
        fs::create_dir_all(world.join("worlds/L/db")).unwrap();
        fs::write(world.join("worlds/L/db/1.ldb"), "data").unwrap();
        fs::write(world.join("server.properties"), "level-name=L").unwrap();
        fs::write(world.join("permissions.json"), "[]").unwrap();
        let target = dir.0.join("backups/a1/2026-12-15_0400");
        backup_offline(&world, "L", &target).unwrap();
        assert_eq!(fs::read_to_string(target.join("worlds/L/db/1.ldb")).unwrap(), "data");
        assert_eq!(fs::read_to_string(target.join("server.properties")).unwrap(), "level-name=L");
        assert!(target.join("permissions.json").exists() && !target.join("allowlist.json").exists());
        assert!(backup_offline(&world, "L", &target).is_err(), "an existing backup is never replaced");
    }

    fn a_backup(root: &Path, name: &str, level: &str, data: &str) -> PathBuf {
        let backup = root.join(name);
        fs::create_dir_all(backup.join("worlds").join(level).join("db")).unwrap();
        fs::write(backup.join("worlds").join(level).join("level.dat"), data).unwrap();
        fs::write(backup.join("worlds").join(level).join("db/1.ldb"), "1234").unwrap();
        fs::write(backup.join("server.properties"), format!("level-name={level}\nserver-port=1\ngamemode=creative\n")).unwrap();
        fs::write(backup.join("allowlist.json"), "[old]").unwrap();
        backup
    }

    #[test]
    fn backups_are_listed_newest_first_with_sizes() {
        let dir = TempDir::new();
        a_backup(&dir.0, "2026-12-14_0400", "L", "ab");
        a_backup(&dir.0, "2026-12-15_0400", "L", "abcdef");
        fs::create_dir_all(dir.0.join("2026-12-16_0400.tmp")).unwrap();
        fs::create_dir_all(dir.0.join("notes")).unwrap();
        let found = list(&dir.0);
        let names: Vec<&str> = found.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["2026-12-15_0400", "2026-12-14_0400"]);
        let settings = "level-name=L\nserver-port=1\ngamemode=creative\n".len() as u64 + 5;
        assert_eq!(found[0].bytes, 6 + 4 + settings);
        assert_eq!(found[1].bytes, 2 + 4 + settings);
        assert!(list(&dir.0.join("missing")).is_empty());
    }

    #[test]
    fn restore_replaces_the_level_and_keeps_managed_settings() {
        let dir = TempDir::new();
        let backup = a_backup(&dir.0.join("backups"), "2026-12-14_0400", "Old name", "old");
        let world = dir.0.join("world");
        fs::create_dir_all(world.join("worlds/L/db")).unwrap();
        fs::write(world.join("worlds/L/level.dat"), "new").unwrap();
        fs::write(world.join("worlds/L/db/9.ldb"), "x").unwrap();
        fs::write(world.join("server.properties"), "level-name=L\nserver-port=19134\nserver-public-ip=1.2.3.4\ngamemode=survival\n").unwrap();
        let mut called = false;
        restore_into(&backup, &world, "L", || {
            called = true;
            Ok(())
        })
        .unwrap();
        assert!(called);
        assert_eq!(fs::read(world.join("worlds/L/level.dat")).unwrap(), b"old");
        assert!(!world.join("worlds/L/db/9.ldb").exists());
        assert!(!world.join("worlds/L.restoring").exists() && !world.join("worlds/L.old").exists());
        let props = crate::server::properties::Properties::load(&world.join("server.properties")).unwrap();
        assert_eq!((props.get("level-name"), props.get("server-port"), props.get("server-public-ip"), props.get("gamemode")), (Some("L"), Some("19134"), Some("1.2.3.4"), Some("creative")));
        assert_eq!(fs::read(world.join("allowlist.json")).unwrap(), b"[old]");
    }

    #[test]
    fn restore_into_keeps_the_world_when_the_copy_fails() {
        let dir = TempDir::new();
        let backup = a_backup(&dir.0.join("backups"), "2026-12-14_0400", "L", "old");
        fs::remove_dir_all(backup.join("worlds")).unwrap();
        let world = dir.0.join("world");
        fs::create_dir_all(world.join("worlds/L")).unwrap();
        fs::write(world.join("worlds/L/level.dat"), "new").unwrap();
        let error = restore_into(&backup, &world, "L", || Ok(())).unwrap_err();
        assert_eq!(error.to_string(), "That backup has no world folder.");
        assert_eq!(fs::read(world.join("worlds/L/level.dat")).unwrap(), b"new");
        let failed_before_swap = restore_into(&a_backup(&dir.0.join("backups"), "2026-12-13_0400", "L", "old"), &world, "L", || Err(Error::Invalid("no backup".into())));
        assert!(failed_before_swap.is_err());
        assert_eq!(fs::read(world.join("worlds/L/level.dat")).unwrap(), b"new");
        assert!(!world.join("worlds/L.restoring").exists());
    }

    #[test]
    fn a_restore_cut_off_after_moving_the_world_aside_is_put_back() {
        let dir = TempDir::new();
        let world = dir.0.join("world");
        // The engine stopped between the two renames: only L.old holds the world.
        fs::create_dir_all(world.join("worlds/L.old")).unwrap();
        fs::write(world.join("worlds/L.old/level.dat"), "only copy").unwrap();
        fs::write(world.join("server.properties"), "level-name=L\n").unwrap();
        let backup = a_backup(&dir.0.join("backups"), "2026-12-14_0400", "L", "old");
        let mut seen = None;
        restore_into(&backup, &world, "L", || {
            // The safety backup runs here; it must find the world in place.
            seen = fs::read(world.join("worlds/L/level.dat")).ok();
            Ok(())
        })
        .unwrap();
        assert_eq!(seen.as_deref(), Some(&b"only copy"[..]), "the safety backup saw the world");
        assert!(recover_level(&world, "L").is_ok());
        fs::create_dir_all(world.join("worlds/M.old")).unwrap();
        fs::write(world.join("worlds/M.old/level.dat"), "m").unwrap();
        assert!(recover_level(&world, "M").unwrap(), "put back");
        assert_eq!(fs::read(world.join("worlds/M/level.dat")).unwrap(), b"m");
        assert!(!recover_level(&world, "M").unwrap(), "nothing to do when the level is there");
    }
}
