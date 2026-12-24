//! What the world page asks of the engine: long jobs on one world, the log of one world, and the
//! changes a person makes to a world (name, picture, copies, backups).

use super::*;
use crate::server::backup::{MADE_THIS_MINUTE, SETTINGS, copy_dir, copy_saved_level, is_backup_name, list, restore_into};
use crate::server::import::{VISITOR_WARNING, visitor_by_default};
use crate::server::names::level_name;
use crate::server::properties::Properties;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

/// How long a clone, delete or restore waits for a backup that is being made.
const BACKUP_WAIT: Duration = Duration::from_secs(15 * 60);
/// How often each server's memory and processor use is measured, and how many are kept (an hour).
const METRICS_EVERY: Duration = Duration::from_secs(10);
const METRICS_KEPT: usize = 360;

/// One world's measurements. A new server process starts a new series.
#[derive(Default)]
pub(super) struct Metrics {
    pub(super) memory_mb: VecDeque<u32>,
    pub(super) cpu: VecDeque<f32>,
    last: Option<(u32, Instant, u64)>,
}

impl Metrics {
    pub(super) fn add(&mut self, pid: u32, now: Instant, usage: crate::win::proc::Usage, cores: u32) {
        match self.last {
            Some((last_pid, at, cpu)) if last_pid == pid => {
                let wall = now.saturating_duration_since(at).as_nanos() as f64 / 100.0;
                if wall > 0.0 {
                    let used = usage.cpu_100ns.saturating_sub(cpu) as f64;
                    self.cpu.push_back((used / (wall * f64::from(cores.max(1))) * 100.0).clamp(0.0, 100.0) as f32);
                }
            }
            _ => {
                self.memory_mb.clear();
                self.cpu.clear();
            }
        }
        self.memory_mb.push_back((usage.memory_bytes >> 20) as u32);
        self.last = Some((pid, now, usage.cpu_100ns));
        while self.memory_mb.len() > METRICS_KEPT {
            self.memory_mb.pop_front();
        }
        while self.cpu.len() > METRICS_KEPT {
            self.cpu.pop_front();
        }
    }
}

/// Measures every running server every 10 s, until the engine ends.
pub(super) fn start_sampling(inner: std::sync::Weak<Inner>) {
    std::thread::spawn(move || {
        loop {
            for _ in 0..METRICS_EVERY.as_secs() {
                std::thread::sleep(Duration::from_secs(1));
                match inner.upgrade() {
                    Some(me) if !me.exit.load(Ordering::SeqCst) => {}
                    _ => return,
                }
            }
            let Some(me) = inner.upgrade() else { return };
            me.sample_now(Instant::now());
        }
    });
}

/// How long a restore waits for the world to stop.
pub(super) const STOP_WAIT: Duration = Duration::from_secs(60);
/// The longer side of a world's picture, in pixels.
const PICTURE_SIDE: u32 = 256;
/// What shows through a see-through picture: the window's background colour.
const PICTURE_BACKGROUND: u32 = 0x1b1a18;

/// Whether two paths name the same folder: Windows names ignore case.
fn same_folder(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// How much of today's log a `log` request reads: the end of a big file only.
pub(super) const LOG_TAIL_BYTES: u64 = 1 << 20;
/// A following client with nothing new gets an empty line this often, so it can notice it was
/// dropped and hang up.
pub(super) const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// The lines a `log` request for one world sends first.
pub(super) const WORLD_LOG_LINES: usize = 500;

/// The last `limit` bytes of a file, from the first whole line in them. Empty when it cannot be read.
pub(super) fn read_tail(path: &Path, limit: u64) -> String {
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let length = file.metadata().map_or(0, |m| m.len());
    let start = length.saturating_sub(limit);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.take(limit).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    match (start, text.find('\n')) {
        (0, _) => text.into_owned(),
        (_, Some(end)) => text[end + 1..].to_string(),
        (_, None) => String::new(),
    }
}

/// Commands that would fight the engine: it stops worlds itself, and it holds saving during a
/// backup, so a `save hold` typed by hand would leave saving held.
pub(super) fn check_command(text: &str) -> Result<()> {
    let words: Vec<String> = text.split_whitespace().map(str::to_ascii_lowercase).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["stop", ..] => Err(Error::Invalid("Use the Stop button.".into())),
        ["save", "hold" | "resume" | "query", ..] => Err(Error::Invalid("One Click 24 manages saving. Use Back up now.".into())),
        _ => Ok(()),
    }
}

/// While it lives, its world is busy with one long job.
pub(super) struct LongGuard<'a> {
    inner: &'a Inner,
    id: String,
}

impl Drop for LongGuard<'_> {
    fn drop(&mut self) {
        lock(&self.inner.long).remove(&self.id);
    }
}

/// The installed server versions under `<home>\\versions`, newest first.
pub(super) fn installed_versions(home: &Path) -> Vec<String> {
    let mut versions: Vec<String> = crate::server::layout::read_dir(&home.join("versions"))
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.path().join("bedrock_server.exe").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let number = |v: &String| v.split('.').map(|part| part.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    versions.sort_by_key(|v| std::cmp::Reverse(number(v)));
    versions
}

/// The world's `server.properties` and its `level-name`.
pub(super) fn level(wdir: &Path) -> Result<(Properties, String)> {
    let props = Properties::load(&wdir.join("server.properties"))?;
    let level = props.get("level-name").unwrap_or("Bedrock level").to_string();
    Ok((props, level))
}

impl Inner {
    pub(super) fn versions(&self) -> Reply {
        let versions = installed_versions(&self.home).iter().map(s).collect();
        Reply::done("Versions").with(obj(vec![("versions", Json::Arr(versions))]))
    }

    /// Refuses unless the world's server is stopped (or failed) and not running outside.
    fn need_stopped(&self, id: &str, runner: &WorldRunner) -> Result<()> {
        if lock(&self.outside).contains_key(id) {
            return Err(Error::Invalid(format!("{} is running outside One Click 24. End it first.", self.world_name(id))));
        }
        match runner.state() {
            WorldState::Stopped | WorldState::Failed(_) => Ok(()),
            _ => Err(Error::Invalid("Stop the world first.".into())),
        }
    }

    pub(super) fn world_name(&self, id: &str) -> String {
        lock(&self.config).worlds.iter().find(|w| w.id == id).map_or_else(|| id.to_string(), |w| w.name.clone())
    }

    pub(super) fn rename(&self, id: &str, runner: &WorldRunner, name: &str) -> Result<Reply> {
        let name = check_world_name(name)?;
        // The guard first: a Start is refused from here on, so it cannot slip in after the check.
        let _busy = self.begin_long(id, "renaming")?;
        self.need_stopped(id, runner)?;
        let wdir = world_dir(&self.home, id);
        let (mut props, old) = level(&wdir)?;
        let new = level_name(&name, id);
        let (from, to) = (wdir.join("worlds").join(&old), wdir.join("worlds").join(&new));
        if new != old {
            if to.exists() && !same_folder(&from, &to) {
                return Err(Error::Invalid(format!("A world folder named {new} already exists.")));
            }
            if from.exists() {
                std::fs::rename(&from, &to).map_err(|e| Error::io("renaming the world folder", &e))?;
            }
            props.set("level-name", &new);
            if let Err(e) = props.save(&wdir.join("server.properties")) {
                if to.exists() && !from.exists() {
                    let _ = std::fs::rename(&to, &from);
                }
                return Err(e);
            }
        }
        let world = self.change_world(id, |w| w.name.clone_from(&name))?;
        runner.update(world);
        crate::log::line(LOG, &format!("World {id} is now called {name}."));
        Ok(Reply::done(format!("Renamed to {name}.")))
    }

    pub(super) fn set_picture(&self, id: &str, path: &str) -> Result<Reply> {
        let wdir = world_dir(&self.home, id);
        let (_, level) = level(&wdir)?;
        let folder = wdir.join("worlds").join(&level);
        std::fs::create_dir_all(&folder).map_err(|e| Error::io("creating the world folder", &e))?;
        let _com = crate::win::com::init();
        crate::win::wic::save_jpeg_from(Path::new(path), &folder.join("world_icon.jpeg"), PICTURE_SIDE, PICTURE_BACKGROUND).map_err(|e| match e {
            Error::Os { call: "saving the picture", .. } => e,
            _ => Error::Invalid("That file is not a picture Windows can read.".into()),
        })?;
        Ok(Reply::done("The picture is changed."))
    }

    /// A backup of the world as it is now. A backup made this same minute is as good.
    pub(super) fn fresh_backup(&self, id: &str, runner: &WorldRunner) -> Result<PathBuf> {
        match runner.backup_after(BACKUP_WAIT) {
            Err(Error::Invalid(why)) if why == MADE_THIS_MINUTE => {
                let world = self.world_config(id)?;
                let dir = backup_dir(&self.home, &world).0;
                newest(&dir).map(|name| dir.join(name)).ok_or(Error::Invalid(why))
            }
            other => other,
        }
    }

    pub(super) fn world_config(&self, id: &str) -> Result<WorldConfig> {
        lock(&self.config).worlds.iter().find(|w| w.id == id).cloned().ok_or_else(|| Error::Invalid(format!("There is no world {id}.")))
    }

    /// A new world's settings: the next id and free ports. Hold `building` while it is made.
    fn draft(&self, name: &str, version: &str) -> WorldConfig {
        let config = lock(&self.config);
        let (port, port_v6) = config.free_ports();
        WorldConfig { id: config.new_id(), name: name.to_string(), version: version.to_string(), port, port_v6, ..WorldConfig::default() }
    }

    /// Makes the world's folder in `<folder>.tmp` (the version's files, then `fill`), names it,
    /// adds the world to the config and starts its runner (stopped).
    fn build_world(&self, world: &WorldConfig, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let vdir = version_dir(&self.home, &world.version);
        if !vdir.join("bedrock_server.exe").exists() {
            return Err(Error::Invalid(format!("Version {} is not installed. Import a server of that version first.", world.version)));
        }
        let wdir = world_dir(&self.home, &world.id);
        let mut name = wdir.as_os_str().to_owned();
        name.push(".tmp");
        let staging = PathBuf::from(name);
        let built = (|| {
            let _ = std::fs::remove_dir_all(&staging);
            link_world(&vdir, &staging)?;
            fill(&staging)?;
            std::fs::rename(&staging, &wdir).map_err(|e| Error::io("naming the world folder", &e))
        })();
        if let Err(e) = built {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        {
            let mut config = lock(&self.config);
            config.worlds.push(world.clone());
            if let Err(e) = self.save(&config) {
                config.worlds.pop();
                let _ = std::fs::remove_dir_all(&wdir);
                return Err(e);
            }
        }
        self.add_runner(world.clone());
        Ok(())
    }

    fn made(&self, message: String, world: &WorldConfig) -> Reply {
        Reply::done(message).with(obj(vec![("id", s(&world.id)), ("admin", self.firewall_job(&world.id))]))
    }

    pub(super) fn clone_world(&self, id: &str, runner: &WorldRunner, name: &str) -> Result<Reply> {
        let name = check_world_name(name)?;
        let _busy = self.begin_long(id, "cloning")?;
        let source = self.world_config(id)?;
        let backup = self.fresh_backup(id, runner)?;
        let (_, old_level) = level(&world_dir(&self.home, id))?;
        let building = lock(&self.building);
        let world = WorldConfig { account: source.account.clone(), backup: source.backup.clone(), ..self.draft(&name, &source.version) };
        let cores = (self.probes.cores)();
        self.build_world(&world, |staging| {
            for file in SETTINGS {
                if backup.join(file).is_file() {
                    std::fs::copy(backup.join(file), staging.join(file)).map_err(|e| Error::io("copying a settings file", &e))?;
                }
            }
            let level = level_name(&name, &world.id);
            copy_saved_level(&backup.join("worlds").join(&old_level), &staging.join("worlds").join(&level), None)?;
            let path = staging.join("server.properties");
            let mut props = Properties::load(&path).unwrap_or_else(|_| new_world_properties(&name, &level, world.port, world.port_v6, cores));
            props.set("level-name", &level);
            props.set("server-port", &world.port.to_string());
            props.set("server-portv6", &world.port_v6.to_string());
            // The copy has no tunnel: those two belong to the source's tunnel.
            props.remove("server-public-ip");
            props.remove("server-udp-ports");
            props.save(&path)
        })?;
        drop(building);
        crate::log::line(LOG, &format!("Cloned world {id} as {} ({}).", world.name, world.id));
        Ok(self.made(format!("Cloned {} as {}.", source.name, world.name), &world))
    }

    pub(super) fn delete(&self, id: &str, runner: &WorldRunner) -> Result<Reply> {
        // The guard first: a Start is refused from here on, so it cannot slip in after the check.
        let _busy = self.begin_long(id, "deleting")?;
        self.need_stopped(id, runner)?;
        let world = self.world_config(id)?;
        let wdir = world_dir(&self.home, id);
        // Every delete is preceded by a backup: a world whose level cannot be found is not deleted.
        let Ok((_, level)) = level(&wdir) else {
            return Err(Error::Invalid("The world's server.properties cannot be read, so it cannot be backed up. Nothing was deleted.".into()));
        };
        crate::server::backup::recover_level(&wdir, &level)?;
        if wdir.join("worlds").join(&level).is_dir() {
            self.fresh_backup(id, runner)?;
        }
        let removed = {
            let mut worlds = lock(&self.worlds);
            worlds.iter().position(|r| r.id() == id).map(|at| worlds.remove(at))
        };
        if let Some(removed) = removed {
            removed.quit();
        }
        {
            let mut config = lock(&self.config);
            config.worlds.retain(|w| w.id != id);
            for account in &mut config.accounts {
                if account.active_world.as_deref() == Some(id) {
                    account.active_world = None;
                }
            }
            self.save(&config)?;
        }
        let mut warnings = Vec::new();
        if let Err(e) = std::fs::remove_dir_all(&wdir) {
            warnings.push(format!("Some files could not be removed ({e}). Remove the folder {} by hand.", wdir.display()));
        }
        let backups = backup_dir(&self.home, &world).0;
        crate::log::line(LOG, &format!("Deleted world {id} ({}).", world.name));
        self.wake();
        Ok(Reply::done(format!("Deleted {}. Its backups stay in {}.", world.name, backups.display())).warn(warnings))
    }

    pub(super) fn import_world(&self, source: &str, name: Option<&str>, version: &str) -> Result<Reply> {
        let file = Path::new(source);
        let is_archive = file.is_file() && file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mcworld") || e.eq_ignore_ascii_case("zip"));
        if !is_archive {
            return self.import_world_folder(source, name, version);
        }
        // A .mcworld is a zip of the world folder: unpack it aside, then import that folder.
        let unpacked = self.home.join("downloads").join(format!("{}.import", lock(&self.config).new_id()));
        let result = (|| {
            let mut archive = crate::zip::Zip::open(file)?;
            let top = if archive.find("level.dat").is_some() { String::new() } else { archive.common_folder() };
            archive.extract(&unpacked, &top)?;
            let fallback = file.file_stem().map(|n| n.to_string_lossy().into_owned());
            let name = name.map(String::from).or_else(|| std::fs::read_to_string(unpacked.join("levelname.txt")).ok().map(|n| n.trim().to_string()).filter(|n| !n.is_empty())).or(fallback);
            self.import_world_folder(&unpacked.to_string_lossy(), name.as_deref(), version)
        })();
        let _ = std::fs::remove_dir_all(&unpacked);
        result
    }

    fn import_world_folder(&self, source: &str, name: Option<&str>, version: &str) -> Result<Reply> {
        let source = Path::new(source);
        if !source.join("level.dat").is_file() || !source.join("db").is_dir() {
            return Err(Error::Invalid("Choose a world folder: it has level.dat and a db folder.".into()));
        }
        let named = name.map(String::from).or_else(|| std::fs::read_to_string(source.join("levelname.txt")).ok().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
        let named = named.unwrap_or_else(|| source.file_name().map_or_else(|| "World".into(), |n| n.to_string_lossy().into_owned()));
        let name = check_world_name(&named)?;
        let building = lock(&self.building);
        let world = self.draft(&name, version);
        let cores = (self.probes.cores)();
        self.build_world(&world, |staging| {
            let level = level_name(&name, &world.id);
            let mut props = new_world_properties(&name, &level, world.port, world.port_v6, cores);
            super::setup::apply_setup(&self.home, &mut props);
            props.save(&staging.join("server.properties"))?;
            copy_dir(source, &staging.join("worlds").join(level))
        })?;
        drop(building);
        let mut warnings = vec!["A single-player world loses the host's inventory on a server (Bedrock bug BDS-5121).".to_string()];
        if visitor_by_default(&world_dir(&self.home, &world.id).join("worlds").join(level_name(&name, &world.id)).join("level.dat")) {
            warnings.push(VISITOR_WARNING.into());
        }
        crate::log::line(LOG, &format!("Imported the world folder {} as {} ({}).", source.display(), world.name, world.id));
        Ok(self.made(format!("Imported {} as world {}.", world.name, world.id), &world).warn(warnings))
    }

    pub(super) fn sample_now(&self, now: Instant) {
        let running: Vec<(String, u32)> = lock(&self.worlds).iter().filter_map(|r| r.pid().map(|pid| (r.id().to_string(), pid))).collect();
        let cores = (self.probes.cores)();
        let mut metrics = lock(&self.metrics);
        for (id, pid) in running {
            if let Ok(usage) = crate::win::proc::usage(pid) {
                metrics.entry(id).or_default().add(pid, now, usage, cores);
            }
        }
    }

    pub(super) fn metrics_of(&self, id: &str) -> Reply {
        let metrics = lock(&self.metrics);
        let (memory, cpu) = metrics.get(id).map_or((Vec::new(), Vec::new()), |m| {
            (m.memory_mb.iter().map(n).collect(), m.cpu.iter().map(|v| n(format!("{v:.1}"))).collect())
        });
        Reply::done("Metrics").with(obj(vec![("every", n(METRICS_EVERY.as_secs())), ("memory_mb", Json::Arr(memory)), ("cpu", Json::Arr(cpu))]))
    }

    pub(super) fn backups_of(&self, id: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let (dir, warning) = backup_dir(&self.home, &world);
        let backups = list(&dir).into_iter().map(|b| obj(vec![("name", s(&b.name)), ("bytes", n(b.bytes))])).collect();
        let settings = obj(vec![
            ("enabled", Json::Bool(world.backup.enabled)),
            ("hour", n(world.backup.hour)),
            ("minute", n(world.backup.minute)),
            ("keep", n(world.backup.keep)),
            ("dir", world.backup.dir.as_ref().map_or(Json::Null, |d| s(d.to_string_lossy()))),
        ]);
        let data = obj(vec![("dir", s(dir.to_string_lossy())), ("backups", Json::Arr(backups)), ("warning", warning.map_or(Json::Null, s)), ("settings", settings)]);
        Ok(Reply::done("Backups").with(data))
    }

    pub(super) fn restore(&self, id: &str, runner: &WorldRunner, name: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let backup = backup_dir(&self.home, &world).0.join(name);
        if !is_backup_name(name) || !backup.is_dir() {
            return Err(Error::Invalid(format!("There is no backup {name}.")));
        }
        let _busy = self.begin_long(id, "restoring")?;
        let was_busy = is_busy(&runner.state());
        if was_busy {
            runner.send(Input::Stop);
            let end = Instant::now() + STOP_WAIT;
            while !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
                if Instant::now() > end {
                    return Err(Error::Invalid("The world did not stop. Nothing was restored.".into()));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let wdir = world_dir(&self.home, id);
        let (_, level) = level(&wdir)?;
        let restored = restore_into(&backup, &wdir, &level, || {
            if wdir.join("worlds").join(&level).is_dir() { self.fresh_backup(id, runner).map(drop) } else { Ok(()) }
        });
        // It is another world now, which the backup from before a change of mods does not hold.
        lock(&self.mods_backup).remove(id);
        if was_busy {
            runner.send(Input::Start);
        }
        restored?;
        let shown = format!("{} {}:{}", &name[..10], &name[11..13], &name[13..15]);
        crate::log::line(LOG, &format!("Restored world {id} to the backup {name}."));
        Ok(Reply::done(format!("Restored {} to {shown}.", world.name)))
    }

    pub(super) fn set_backup(&self, id: &str, runner: &WorldRunner, enabled: bool, (hour, minute): (u8, u8), keep: u32, dir: Option<String>) -> Result<Reply> {
        if hour > 23 {
            return Err(Error::Invalid("Use an hour from 0 to 23.".into()));
        }
        if minute > 59 {
            return Err(Error::Invalid("Use a minute from 0 to 59.".into()));
        }
        if !(1..=100).contains(&keep) {
            return Err(Error::Invalid("Keep 1 to 100 backups.".into()));
        }
        let dir = dir.map(PathBuf::from);
        if dir.as_ref().is_some_and(|d| !d.is_absolute()) {
            return Err(Error::Invalid("Choose a whole folder path, like D:\\Backups.".into()));
        }
        let world = self.change_world(id, |w| {
            w.backup.enabled = enabled;
            (w.backup.hour, w.backup.minute, w.backup.keep) = (hour, minute, keep);
            w.backup.dir = dir;
        })?;
        runner.update(world);
        Ok(Reply::done("The backup settings are saved."))
    }

    /// Marks the world busy with `what` (like "restoring"), or says what it is busy with.
    pub(super) fn begin_long(&self, id: &str, what: &str) -> Result<LongGuard<'_>> {
        let mut long = lock(&self.long);
        if let Some(doing) = long.get(id) {
            let name = lock(&self.config).worlds.iter().find(|w| w.id == id).map_or_else(|| id.to_string(), |w| w.name.clone());
            return Err(Error::Invalid(format!("{name} is busy {doing}. Wait for it to finish.")));
        }
        long.insert(id.to_string(), what.to_string());
        Ok(LongGuard { inner: self, id: id.to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bench, plenty, world};
    use super::*;
    use crate::net::fake::FakeHttp;

    fn log_lines(reply: &str) -> Vec<String> {
        let reply = Reply::parse(reply.lines().next().unwrap()).unwrap();
        match reply.data.get("lines") {
            Some(Json::Arr(lines)) => lines.iter().filter_map(Json::str).map(String::from).collect(),
            other => panic!("no lines: {other:?}"),
        }
    }

    #[test]
    fn requests_are_refused_while_the_engine_stops() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        assert!(b.engine.handle(Request::Shutdown).ok);
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Start });
        assert!(!reply.ok);
        assert_eq!(reply.message, "The engine is stopping.");
        assert!(b.engine.handle(Request::Status).ok, "status still answers");
        b.engine.shutdown();
    }

    #[test]
    fn commands_that_fight_the_engine_are_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let command = |text: &str| b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Command(text.into()) });
        assert_eq!(command("stop").message, "Use the Stop button.");
        assert_eq!(command("  STOP ").message, "Use the Stop button.");
        for text in ["save hold", "Save  Resume", "save query"] {
            let reply = command(text);
            assert!(!reply.ok);
            assert_eq!(reply.message, "One Click 24 manages saving. Use Back up now.", "{text}");
        }
        assert!(command("say hi").ok);
        assert_eq!(b.state("a1"), "running");
        b.engine.shutdown();
    }

    #[test]
    fn a_busy_world_refuses_a_second_long_job() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false), world("b2", 19134, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let first = b.engine.inner.begin_long("a1", "restoring").unwrap();
        let second = b.engine.inner.begin_long("a1", "cloning");
        assert_eq!(second.err().map(|e| e.to_string()), Some("World a1 is busy restoring. Wait for it to finish.".to_string()));
        assert!(b.engine.inner.begin_long("b2", "cloning").is_ok(), "another world is free");
        drop(first);
        assert!(b.engine.inner.begin_long("a1", "cloning").is_ok());
        b.engine.shutdown();
    }

    #[test]
    fn log_for_one_world_has_only_its_lines() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        let logs = b.home().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let mut text = String::new();
        for i in 0..700 {
            text.push_str(&format!("2026-12-15 10:00:00 [BDS a1] line {i}\n2026-12-15 10:00:00 [BDS b2] other {i}\n"));
        }
        std::fs::write(logs.join("oc24-2026-12-15.log"), text).unwrap();
        let mut out = Vec::new();
        b.engine.answer(&Request::Log { follow: false, world: Some("a1".into()) }.to_line(), &mut out);
        let lines = log_lines(&String::from_utf8(out).unwrap());
        assert_eq!(lines.len(), 500);
        assert!(lines.iter().all(|l| l.contains("[BDS a1]")));
        assert!(lines[0].ends_with("line 200") && lines[499].ends_with("line 699"));
        let mut all = Vec::new();
        b.engine.answer(&Request::Log { follow: false, world: None }.to_line(), &mut all);
        assert_eq!(log_lines(&String::from_utf8(all).unwrap()).len(), 200, "the whole log keeps its last 200");
        b.engine.shutdown();
    }

    #[test]
    fn log_reads_only_the_end_of_a_big_file() {
        let dir = crate::auth::fake::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("big.log");
        let line = format!("{}\n", "x".repeat(99));
        let mut text = line.repeat(50_000);
        text.push_str("last line\n");
        std::fs::write(&path, text).unwrap();
        let tail = read_tail(&path, 1 << 20);
        assert!(tail.len() <= 1 << 20);
        assert!(tail.starts_with('x') && tail.ends_with("last line\n"), "starts at a whole line");
        assert_eq!(read_tail(&dir.0.join("missing.log"), 1 << 20), "");
    }

    #[test]
    fn new_and_imported_worlds_check_their_names() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        let made = b.engine.handle(Request::NewWorld { name: "a/b".into(), version: "1.26.70.3".into() });
        assert!(!made.ok && made.message.contains("\"/\""), "{}", made.message);
        let imported = b.engine.handle(Request::Import { source: b.home().join("nowhere").to_string_lossy().into_owned(), name: Some("CON".into()), tunnel: None });
        assert!(!imported.ok && imported.message.contains("Windows keeps"), "{}", imported.message);
        let made = b.engine.handle(Request::NewWorld { name: "  عالم  ".into(), version: "1.26.70.3".into() });
        assert!(made.ok, "{}", made.message);
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].name, "عالم");
        b.engine.shutdown();
    }

    fn act(b: &super::super::tests::Bench, id: &str, action: WorldAction) -> Reply {
        b.engine.handle(Request::World { id: id.into(), action })
    }

    #[test]
    fn rename_moves_the_level_folder() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let reply = act(&b, "a1", WorldAction::Rename(" عالم ".into()));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.message, "Renamed to عالم.");
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].name, "عالم");
        let wdir = b.home().join("worlds/a1");
        let props = crate::server::properties::Properties::load(&wdir.join("server.properties")).unwrap();
        assert_eq!(props.get("level-name"), Some("world-a1"), "BDS is not proven to open a non-English folder");
        assert_eq!(std::fs::read(wdir.join("worlds/world-a1/level.dat")).unwrap(), b"abcdef");
        assert!(!wdir.join("worlds/L").exists());
        let back = act(&b, "a1", WorldAction::Rename("Castle".into()));
        assert!(back.ok, "{}", back.message);
        assert_eq!(std::fs::read(wdir.join("worlds/Castle/level.dat")).unwrap(), b"abcdef");
        b.engine.shutdown();
    }

    #[test]
    fn rename_refuses_a_running_world() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", WorldAction::Rename("New".into()));
        assert!(!reply.ok);
        assert_eq!(reply.message, "Stop the world first.");
        b.engine.shutdown();
    }

    #[test]
    fn rename_refuses_a_bad_name_or_a_taken_folder() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        assert!(act(&b, "a1", WorldAction::Rename("a/b".into())).message.contains("\"/\""));
        std::fs::create_dir_all(b.home().join("worlds/a1/worlds/Taken")).unwrap();
        let reply = act(&b, "a1", WorldAction::Rename("Taken".into()));
        assert_eq!(reply.message, "A world folder named Taken already exists.");
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].name, "World a1", "nothing changed");
        b.engine.shutdown();
    }

    #[test]
    fn picture_is_written_as_a_small_jpeg() {
        let _com = crate::win::com::init();
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let png = b.home().join("pick.png");
        crate::win::wic::save(&png, 600, 300, &vec![0xFF20_8040; 600 * 300], crate::win::wic::Format::Png).unwrap();
        let reply = act(&b, "a1", WorldAction::SetPicture(png.to_string_lossy().into_owned()));
        assert!(reply.ok, "{}", reply.message);
        let icon = b.home().join("worlds/a1/worlds/L/world_icon.jpeg");
        let wic = crate::win::wic::Wic::new().unwrap();
        let size = crate::win::wic::size(&wic.load(&icon).unwrap()).unwrap();
        assert_eq!(size, (256, 128));
        b.engine.shutdown();
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let text = b.home().join("notes.txt");
        std::fs::write(&text, "hello").unwrap();
        let reply = act(&b, "a1", WorldAction::SetPicture(text.to_string_lossy().into_owned()));
        assert!(!reply.ok);
        assert_eq!(reply.message, "That file is not a picture Windows can read.");
        assert!(!b.home().join("worlds/a1/worlds/L/world_icon.jpeg").exists());
        b.engine.shutdown();
    }

    #[test]
    fn versions_lists_installed_versions() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        for v in ["1.26.70.3", "1.26.100.1"] {
            crate::server::layout::tests::fake_version(&b.home().join("versions").join(v));
        }
        std::fs::create_dir_all(b.home().join("versions/1.27.0.1")).unwrap();
        let reply = b.engine.handle(Request::Versions);
        let versions: Vec<&str> = match reply.data.get("versions") {
            Some(Json::Arr(v)) => v.iter().filter_map(Json::str).collect(),
            other => panic!("{other:?}"),
        };
        assert_eq!(versions, ["1.26.100.1", "1.26.70.3"], "newest first, by number");
        b.engine.shutdown();
    }

    fn backups_of(b: &super::super::tests::Bench, id: &str) -> Vec<String> {
        let dir = b.home().join("backups").join(id);
        let mut names: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        names.sort();
        names
    }

    fn new_id(reply: &Reply) -> String {
        reply.data.get("id").and_then(Json::str).unwrap_or_else(|| panic!("no id: {}", reply.message)).to_string()
    }

    #[test]
    fn clone_copies_the_world_with_new_ports() {
        let mut source = world("a1", 19132, false);
        source.account = Some("c3".into());
        let config = Config { worlds: vec![source], accounts: vec![super::super::tests::account("c3", Some("a1"))], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        let reply = act(&b, "a1", WorldAction::Clone("World a1 copy".into()));
        assert!(reply.ok, "{}", reply.message);
        let id = new_id(&reply);
        let saved = Config::load(&b.home()).unwrap();
        let copy = saved.worlds.iter().find(|w| w.id == id).unwrap();
        assert_eq!((copy.name.as_str(), copy.port, copy.account.as_deref(), copy.run), ("World a1 copy", 19134, Some("c3"), false));
        assert_eq!(saved.accounts[0].active_world.as_deref(), Some("a1"), "the copy is not shown to friends");
        let wdir = b.home().join("worlds").join(&id);
        assert_eq!(std::fs::read(wdir.join("worlds/World a1 copy/db/000005.ldb")).unwrap(), b"0123456789");
        let props = Properties::load(&wdir.join("server.properties")).unwrap();
        assert_eq!((props.get("level-name"), props.get("server-port"), props.get("server-portv6")), (Some("World a1 copy"), Some("19134"), Some("19135")));
        assert_eq!(b.state(&id), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn clone_of_a_running_world_uses_a_running_backup() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", WorldAction::Clone("Copy".into()));
        assert!(reply.ok, "{}", reply.message);
        let commands = std::fs::read_to_string(b.home().join("worlds/a1/commands.txt")).unwrap();
        assert!(commands.contains("save hold"), "{commands}");
        assert_eq!(b.state("a1"), "running");
        let copy = b.home().join("worlds").join(new_id(&reply)).join("worlds/Copy/level.dat");
        assert_eq!(std::fs::read(copy).unwrap(), b"abc", "the length the server listed");
        b.engine.shutdown();
    }

    #[test]
    fn delete_backs_up_then_removes() {
        let mut gone = world("a1", 19132, false);
        gone.account = Some("c3".into());
        let config = Config { worlds: vec![gone, world("b2", 19134, false)], accounts: vec![super::super::tests::account("c3", Some("a1"))], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let reply = act(&b, "a1", WorldAction::Delete);
        assert!(reply.ok, "{}", reply.message);
        let backups = b.home().join("backups").join("a1");
        assert_eq!(reply.message, format!("Deleted World a1. Its backups stay in {}.", backups.display()));
        assert_eq!(backups_of(&b, "a1").len(), 1);
        assert!(!b.home().join("worlds/a1").exists());
        let saved = Config::load(&b.home()).unwrap();
        assert_eq!(saved.worlds.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["b2"]);
        assert_eq!(saved.accounts[0].active_world, None);
        let status = b.engine.handle(Request::Status);
        let Some(Json::Arr(worlds)) = status.data.get("worlds") else { panic!() };
        assert_eq!(worlds.len(), 1);
        assert!(!act(&b, "a1", WorldAction::Start).ok, "no runner is left");
        b.engine.shutdown();
    }

    #[test]
    fn delete_refuses_a_running_world() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        assert_eq!(act(&b, "a1", WorldAction::Delete).message, "Stop the world first.");
        assert!(b.home().join("worlds/a1").exists());
        b.engine.shutdown();
    }

    #[test]
    fn delete_refuses_when_it_cannot_back_up() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let wdir = b.home().join("worlds/a1");
        std::fs::remove_file(wdir.join("server.properties")).unwrap();
        let reply = act(&b, "a1", WorldAction::Delete);
        assert!(!reply.ok);
        assert_eq!(reply.message, "The world's server.properties cannot be read, so it cannot be backed up. Nothing was deleted.");
        assert_eq!(std::fs::read(wdir.join("worlds/L/level.dat")).unwrap(), b"abcdef");
        b.engine.shutdown();
    }

    fn world_folder(b: &super::super::tests::Bench) -> std::path::PathBuf {
        let source = b.home().join("picked/My World");
        std::fs::create_dir_all(source.join("db")).unwrap();
        std::fs::write(source.join("level.dat"), "level").unwrap();
        std::fs::write(source.join("db/000005.ldb"), "data").unwrap();
        std::fs::write(source.join("levelname.txt"), "Sky Island").unwrap();
        source
    }

    #[test]
    fn import_world_copies_the_folder() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        let source = world_folder(&b);
        let reply = b.engine.handle(Request::ImportWorld { source: source.to_string_lossy().into_owned(), name: None, version: "1.26.70.3".into() });
        assert!(reply.ok, "{}", reply.message);
        let wdir = b.home().join("worlds").join(new_id(&reply));
        assert_eq!(std::fs::read(wdir.join("worlds/Sky Island/db/000005.ldb")).unwrap(), b"data");
        assert_eq!(Properties::load(&wdir.join("server.properties")).unwrap().get("level-name"), Some("Sky Island"));
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].name, "Sky Island", "the name in levelname.txt");
        assert!(reply.warnings.iter().any(|w| w.contains("BDS-5121")), "{:?}", reply.warnings);
        assert!(source.join("level.dat").exists(), "the picked folder is left alone");
        b.engine.shutdown();
    }

    #[test]
    fn a_folder_without_level_dat_is_refused() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        let source = world_folder(&b);
        std::fs::remove_file(source.join("level.dat")).unwrap();
        let reply = b.engine.handle(Request::ImportWorld { source: source.to_string_lossy().into_owned(), name: Some("X".into()), version: "1.26.70.3".into() });
        assert!(!reply.ok);
        assert_eq!(reply.message, "Choose a world folder: it has level.dat and a db folder.");
        assert!(Config::load(&b.home()).unwrap().worlds.is_empty());
        b.engine.shutdown();
    }

    #[test]
    fn a_world_busy_with_a_long_job_does_not_start() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let busy = b.engine.inner.begin_long("a1", "deleting").unwrap();
        for action in [WorldAction::Start, WorldAction::StartAlone, WorldAction::Restart] {
            assert_eq!(act(&b, "a1", action).message, "World a1 is busy deleting. Wait for it to finish.");
        }
        drop(busy);
        assert!(act(&b, "a1", WorldAction::Start).ok);
        b.engine.shutdown();
    }

    fn old_backup(b: &super::super::tests::Bench, id: &str, name: &str) {
        let backup = b.home().join("backups").join(id).join(name);
        std::fs::create_dir_all(backup.join("worlds/L/db")).unwrap();
        std::fs::write(backup.join("worlds/L/level.dat"), "old").unwrap();
        std::fs::write(backup.join("worlds/L/db/000005.ldb"), "old data").unwrap();
        std::fs::write(backup.join("server.properties"), "level-name=L\n").unwrap();
    }

    #[test]
    fn backups_tells_the_list_and_the_settings() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        old_backup(&b, "a1", "2026-12-14_0400");
        let reply = act(&b, "a1", WorldAction::Backups);
        assert!(reply.ok, "{}", reply.message);
        let dir = b.home().join("backups").join("a1");
        assert_eq!(reply.data.get("dir").and_then(Json::str), Some(dir.to_string_lossy().as_ref()));
        assert_eq!(reply.data.path(&["backups", "0", "name"]).and_then(Json::str), Some("2026-12-14_0400"));
        assert_eq!(reply.data.path(&["backups", "0", "bytes"]).and_then(Json::i64), Some(3 + 8 + 13));
        assert_eq!(reply.data.path(&["settings", "hour"]).and_then(Json::i64), Some(4));
        assert_eq!(reply.data.path(&["settings", "keep"]).and_then(Json::i64), Some(7));
        assert_eq!(reply.data.path(&["settings", "enabled"]).and_then(Json::bool), Some(true));
        assert_eq!(reply.data.path(&["settings", "dir"]), Some(&Json::Null));
        b.engine.shutdown();
    }

    #[test]
    fn restore_backs_up_first_and_restarts() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        old_backup(&b, "a1", "2000-01-01_0400");
        let reply = act(&b, "a1", WorldAction::Restore("2000-01-01_0400".into()));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.message, "Restored World a1 to 2000-01-01 04:00.");
        let level = b.home().join("worlds/a1/worlds/L");
        assert_eq!(std::fs::read(level.join("level.dat")).unwrap(), b"old");
        assert_eq!(std::fs::read(level.join("db/000005.ldb")).unwrap(), b"old data");
        let backups = backups_of(&b, "a1");
        assert!(backups.len() >= 2 && backups.last().unwrap().as_str() > "2000-01-01_0400", "the world as it was is kept: {backups:?}");
        b.wait_state("a1", "running", 10);
        b.engine.shutdown();
    }

    #[test]
    fn restore_of_a_stopped_world_leaves_it_stopped() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        old_backup(&b, "a1", "2000-01-01_0400");
        assert!(act(&b, "a1", WorldAction::Restore("2000-01-01_0400".into())).ok);
        assert_eq!(b.state("a1"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn restore_of_a_missing_backup_is_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        for name in ["2000-01-01_0400", "..", "../b2/2000-01-01_0400"] {
            let reply = act(&b, "a1", WorldAction::Restore(name.into()));
            assert!(!reply.ok);
            assert_eq!(reply.message, format!("There is no backup {name}."));
        }
        assert_eq!(std::fs::read(b.home().join("worlds/a1/worlds/L/level.dat")).unwrap(), b"abcdef");
        b.engine.shutdown();
    }

    #[test]
    fn set_backup_checks_its_values() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let set = |enabled, hour, minute, keep, dir: Option<&str>| act(&b, "a1", WorldAction::SetBackup { enabled, hour, minute, keep, dir: dir.map(String::from) });
        assert_eq!(set(true, 24, 0, 7, None).message, "Use an hour from 0 to 23.");
        assert_eq!(set(true, 4, 60, 7, None).message, "Use a minute from 0 to 59.");
        assert_eq!(set(true, 4, 0, 0, None).message, "Keep 1 to 100 backups.");
        assert_eq!(set(true, 4, 0, 101, None).message, "Keep 1 to 100 backups.");
        assert_eq!(set(true, 4, 0, 7, Some("backups")).message, "Choose a whole folder path, like D:\\Backups.");
        let reply = set(false, 5, 30, 10, Some(r"D:\Backups"));
        assert!(reply.ok, "{}", reply.message);
        let saved = Config::load(&b.home()).unwrap().worlds[0].backup.clone();
        assert_eq!((saved.enabled, saved.hour, saved.minute, saved.keep, saved.dir), (false, 5, 30, 10, Some(std::path::PathBuf::from(r"D:\Backups"))));
        b.engine.shutdown();
    }

    fn numbers(reply: &Reply, key: &str) -> Vec<f64> {
        match reply.data.get(key) {
            Some(Json::Arr(v)) => v.iter().map(|n| if let Json::Num(text) = n { text.parse().unwrap() } else { panic!("{n:?}") }).collect(),
            other => panic!("{key}: {other:?}"),
        }
    }

    #[test]
    fn metrics_collect_while_running() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let start = Instant::now();
        for step in 0..3 {
            b.engine.inner.sample_now(start + Duration::from_secs(10 * step));
        }
        let reply = act(&b, "a1", WorldAction::Metrics);
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.data.get("every").and_then(Json::i64), Some(10));
        let (memory, cpu) = (numbers(&reply, "memory_mb"), numbers(&reply, "cpu"));
        assert_eq!((memory.len(), cpu.len()), (3, 2), "the first sample after a start has no cpu value");
        assert!(memory.iter().all(|m| *m >= 1.0));
        assert!(cpu.iter().all(|c| (0.0..=100.0).contains(c)));
        let stopped = act(&b, "b2", WorldAction::Metrics);
        assert_eq!((numbers(&stopped, "memory_mb").len(), numbers(&stopped, "cpu").len()), (0, 0));
        b.engine.shutdown();
    }

    #[test]
    fn metrics_keep_one_hour() {
        let mut m = Metrics::default();
        let start = Instant::now();
        for step in 0..400u64 {
            m.add(7, start + Duration::from_secs(10 * step), crate::win::proc::Usage { memory_bytes: 50 << 20, cpu_100ns: step * 10_000_000 }, 4);
        }
        assert_eq!((m.memory_mb.len(), m.cpu.len()), (360, 360));
        assert_eq!(m.memory_mb.back(), Some(&50));
        assert!((m.cpu.back().unwrap() - 2.5).abs() < 0.01, "1 s of cpu in 10 s on 4 cores is 2.5 %: {:?}", m.cpu.back());
        m.add(8, start + Duration::from_secs(5000), crate::win::proc::Usage { memory_bytes: 60 << 20, cpu_100ns: 5 }, 4);
        assert_eq!((m.memory_mb.len(), m.cpu.len()), (1, 0), "a new server starts a new hour");
    }

    /// A writer the test can read while another thread writes.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_quiet_log_follow_sends_empty_lines() {
        let b = Arc::new(bench(Config::default(), &[], plenty, FakeHttp::default()));
        let out = Shared::default();
        let (engine, mut writer) = (b.clone(), out.clone());
        let follow = std::thread::spawn(move || engine.engine.answer(&Request::Log { follow: true, world: Some("zz".into()) }.to_line(), &mut writer));
        std::thread::sleep(KEEP_ALIVE + Duration::from_millis(1500));
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(text.lines().skip(1).any(str::is_empty), "{text:?}");
        b.engine.handle(Request::Shutdown);
        follow.join().unwrap();
        b.engine.shutdown();
    }
}
