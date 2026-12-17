//! The mods of a world: each install is one card, checked and test-loaded before the world gets it,
//! and undone as one.
//!
//! An install goes through five gates: what the file is (`server::content`), whether every part
//! it needs is there, a backup, a test run of a copy of the world with the mod on a hidden server,
//! and only then the change to the world. The record of each install lives in the level folder
//! (`oc24_mods.json`), so it travels with the world's backups.

use super::*;
use crate::server::content::{self, Plan};
use crate::server::packs::{self as packs_fs, Kind, Pack, WorldPack, world_packs};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const RECORDS: &str = "oc24_mods.json";
/// How long a test server may take to load before the test gives up.
const LOAD_LIMIT: Duration = Duration::from_secs(240);
/// How long the test server runs after it loaded, so scripts get to run.
const SETTLE: Duration = Duration::from_secs(15);
const STOP_LIMIT: Duration = Duration::from_secs(30);
const NO_WINDOW: u32 = 0x0800_0000;

/// Where a mod comes from.
pub(super) enum Source<'a> {
    /// A downloaded or picked file: a .mcpack, .mcaddon, .mcworld or .zip.
    File(&'a Path),
    /// Pack folders of the library: a pack and the packs that come with it.
    Library(Vec<PathBuf>),
}

/// One install, as recorded in the world.
#[derive(Clone, Debug, PartialEq)]
struct Record {
    id: String,
    title: String,
    kind: String,
    /// `(kind, uuid, version)` of each pack it added.
    packs: Vec<(String, String, String)>,
    beta: bool,
}

impl Record {
    fn to_json(&self) -> Json {
        let packs = self.packs.iter().map(|(k, u, v)| obj(vec![("kind", s(k)), ("uuid", s(u)), ("version", s(v))])).collect();
        obj(vec![("id", s(&self.id)), ("title", s(&self.title)), ("kind", s(&self.kind)), ("packs", Json::Arr(packs)), ("beta", Json::Bool(self.beta))])
    }

    fn from_json(json: &Json) -> Option<Record> {
        let text = |key: &str| json.get(key).and_then(Json::str).map(String::from);
        let packs = match json.get("packs") {
            Some(Json::Arr(items)) => items.iter().filter_map(|p| Some((p.get("kind")?.str()?.to_string(), p.get("uuid")?.str()?.to_string(), p.get("version")?.str()?.to_string()))).collect(),
            _ => Vec::new(),
        };
        Some(Record { id: text("id")?, title: text("title")?, kind: text("kind").unwrap_or_else(|| "mod".into()), packs, beta: json.get("beta").and_then(Json::bool).unwrap_or(false) })
    }

    fn holds(&self, pack: &Pack) -> bool {
        self.packs.iter().any(|(k, u, _)| *k == pack.kind.word() && *u == pack.uuid)
    }
}

fn read_records(level: &Path) -> Vec<Record> {
    match std::fs::read_to_string(level.join(RECORDS)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(items)) => items.iter().filter_map(Record::from_json).collect(),
        _ => Vec::new(),
    }
}

fn write_records(level: &Path, records: &[Record]) -> Result<()> {
    crate::app::config::write_atomic(&level.join(RECORDS), Json::Arr(records.iter().map(Record::to_json).collect()).to_string().as_bytes())
}

/// The packs that came before this system and have no record: each behavior pack with the
/// resource packs that belong to it, then each resource pack left on its own.
fn loose_groups(packs: &[WorldPack], records: &[Record]) -> Vec<(String, Vec<Pack>)> {
    let free: Vec<&Pack> = packs.iter().map(|p| &p.pack).filter(|p| !records.iter().any(|r| r.holds(p))).collect();
    let mut taken: Vec<String> = Vec::new();
    let mut groups = Vec::new();
    for bp in free.iter().filter(|p| p.kind == Kind::Behavior) {
        let base = packs_fs::base_name(&bp.name);
        let mut group = vec![(*bp).clone()];
        let open: Vec<&Pack> = free.iter().copied().filter(|p| p.kind == Kind::Resource && !taken.contains(&p.uuid)).collect();
        for rp in open {
            let needed = bp.needs.iter().any(|(u, _)| *u == rp.uuid);
            let same = !base.is_empty() && packs_fs::base_name(&rp.name) == base && rp.version == bp.version;
            if needed || same {
                taken.push(rp.uuid.clone());
                group.push((*rp).clone());
            }
        }
        groups.push((content::title_of(&group), group));
    }
    for rp in free.iter().filter(|p| p.kind == Kind::Resource && !taken.contains(&p.uuid)) {
        groups.push((content::title_of(std::slice::from_ref(*rp)), vec![(*rp).clone()]));
    }
    groups
}

fn kind_word(packs: &[Pack]) -> &'static str {
    if packs.iter().any(|p| p.kind == Kind::Behavior) {
        "mod"
    } else if packs.iter().all(|p| p.shader) {
        "vibrant"
    } else {
        "texture"
    }
}

/// A free UDP port, for the test server.
fn free_port() -> Result<u16> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| Error::io("finding a free port", &e))?;
    socket.local_addr().map(|a| a.port()).map_err(|e| Error::io("finding a free port", &e))
}

/// `[2026-12-16 17:21:58:868 ERROR] [Scripting] x` as `[Scripting] x`, so runs compare.
fn without_stamp(line: &str) -> String {
    match line.find("] ") {
        Some(at) if line.starts_with('[') => line[at + 2..].trim().to_string(),
        _ => line.trim().to_string(),
    }
}

/// The error lines of a test run that are about content, not about the test itself.
fn content_errors(lines: &[String]) -> Vec<String> {
    const NOISE: [&str; 6] = ["allow list", "allowlist", "previous save", "permissions.json", "no ca certificates", "telemetry"];
    let mut errors: Vec<String> = lines
        .iter()
        .filter(|l| l.contains(" ERROR]") || (l.contains("[Scripting]") && (l.contains("Error") || l.contains("Exception"))))
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            !NOISE.iter().any(|n| lower.contains(n))
        })
        .map(|l| without_stamp(l))
        .collect();
    errors.dedup();
    errors
}

/// Runs the server in `dir` until it loaded and settled, then stops it. Every output line.
fn run_test_server(dir: &Path) -> Result<Vec<String>> {
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(dir.join("bedrock_server.exe"))
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| Error::io("starting the test server", &e))?;
    let stdout = child.stdout.take().ok_or_else(|| Error::Protocol("the test server has no output".into()))?;
    let (lines_tx, lines_rx) = channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = Vec::new();
    let collect_until = |deadline: Instant, stop_at_start: bool, lines: &mut Vec<String>| -> Option<bool> {
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            match lines_rx.recv_timeout(wait) {
                Ok(line) => {
                    let started = line.contains("Server started.");
                    lines.push(line);
                    if started && stop_at_start {
                        return Some(true);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Some(false),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    };
    let loaded = collect_until(Instant::now() + LOAD_LIMIT, true, &mut lines);
    let result = match loaded {
        Some(true) => {
            collect_until(Instant::now() + SETTLE, false, &mut lines);
            Ok(())
        }
        Some(false) => Err(Error::Invalid("The test copy of the world did not finish loading in 4 minutes.".into())),
        None => Err(Error::Invalid("The test copy of the world closed while it was loading.".into())),
    };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(b"stop\n");
        let _ = stdin.flush();
    }
    let end = Instant::now() + STOP_LIMIT;
    while child.try_wait().ok().flatten().is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            break;
        }
        collect_until(Instant::now() + Duration::from_millis(200), false, &mut lines);
    }
    let _ = child.wait();
    match result {
        Ok(()) => Ok(lines),
        Err(e) => {
            let found = content_errors(&lines);
            match found.first() {
                Some(first) => Err(Error::Invalid(format!("{e} Minecraft said: {first}"))),
                None => Err(e),
            }
        }
    }
}

fn remove_dir_retrying(dir: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl Inner {
    /// The world's cards.
    pub(super) fn mods_of(&self, id: &str) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let packs = world_packs(&level);
        let records = read_records(&level);
        let beta_on = self.level_dat_path(id).ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| crate::server::nbt::read_level_dat(&b).ok()).is_some_and(|d| crate::server::nbt::beta_apis(&d));
        let card = |id: String, title: String, kind: String, members: Vec<&WorldPack>, beta: bool| {
            let on = !members.is_empty() && members.iter().all(|p| p.on);
            let mut notes = Vec::new();
            if beta {
                notes.push("Uses beta scripts: a server update may break it.".to_string());
            }
            if members.is_empty() {
                notes.push("Its files are missing from the world. Undo it and add it again.".to_string());
            }
            let parts: Vec<Json> = members.iter().map(|p| s(format!("{} {}", p.pack.name, p.pack.version_text()))).collect();
            obj(vec![("id", s(id)), ("title", s(title)), ("kind", s(kind)), ("on", Json::Bool(on)), ("parts", Json::Arr(parts)), ("notes", Json::Arr(notes.into_iter().map(s).collect()))])
        };
        let mut cards = Vec::new();
        for record in &records {
            let members: Vec<&WorldPack> = packs.iter().filter(|p| record.holds(&p.pack)).collect();
            cards.push(card(record.id.clone(), record.title.clone(), record.kind.clone(), members, record.beta));
        }
        for (title, group) in loose_groups(&packs, &records) {
            let members: Vec<&WorldPack> = packs.iter().filter(|p| group.iter().any(|g| g.uuid == p.pack.uuid && g.kind == p.pack.kind)).collect();
            let beta = group.iter().any(|p| p.beta);
            cards.push(card(format!("pack:{}", group[0].uuid), title, kind_word(&group).to_string(), members, beta));
        }
        let problems = packs_fs::problems(&packs, beta_on);
        Ok(Reply::done("Mods").with(obj(vec![("mods", Json::Arr(cards)), ("problems", Json::Arr(problems.iter().map(s).collect()))])))
    }

    /// The packs of one card: a recorded install, or a `pack:<uuid>` group from before.
    fn card_packs(&self, level: &Path, card: &str) -> Result<(Option<Record>, Vec<Pack>)> {
        let packs = world_packs(level);
        let records = read_records(level);
        if let Some(uuid) = card.strip_prefix("pack:") {
            let group = loose_groups(&packs, &records).into_iter().find(|(_, g)| g[0].uuid == uuid).map(|(_, g)| g);
            return group.map(|g| (None, g)).ok_or_else(|| Error::Invalid("That mod is not in the world any more.".into()));
        }
        let record = records.into_iter().find(|r| r.id == card).ok_or_else(|| Error::Invalid("That mod is not in the world any more.".into()))?;
        let members = packs.into_iter().map(|p| p.pack).filter(|p| record.holds(p)).collect();
        Ok((Some(record), members))
    }

    /// Restarts an empty running world so it loads the change; says when the change applies.
    fn load_change(&self, runner: &WorldRunner) -> &'static str {
        match runner.state() {
            WorldState::Running { players } if players.is_empty() => {
                runner.send(Input::Restart);
                "The world is restarting to load it."
            }
            WorldState::Running { .. } | WorldState::Starting => "It applies the next time the world restarts (someone is playing now).",
            _ => "It applies when the world starts.",
        }
    }

    pub(super) fn set_mod(&self, id: &str, runner: &WorldRunner, card: &str, on: bool) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let (_, members) = self.card_packs(&level, card)?;
        for pack in &members {
            packs_fs::set_on(&level, pack, on)?;
        }
        let title = content::title_of(&members);
        crate::log::line(LOG, &format!("Mod {title} in world {id}: now {}.", if on { "on" } else { "off" }));
        Ok(Reply::done(format!("{title} is {}. {}", if on { "on" } else { "off" }, self.load_change(runner))))
    }

    pub(super) fn undo_mod(&self, id: &str, runner: &WorldRunner, card: &str) -> Result<Reply> {
        let _busy = self.begin_long(id, "undoing a mod")?;
        let level = self.level_dir(id)?;
        let (record, members) = self.card_packs(&level, card)?;
        self.fresh_backup(id, runner)?;
        for pack in &members {
            packs_fs::remove_from_world(&level, pack)?;
        }
        if let Some(record) = &record {
            let mut records = read_records(&level);
            records.retain(|r| r.id != record.id);
            write_records(&level, &records)?;
        }
        if !world_packs(&level).iter().any(|p| p.on && p.pack.kind == Kind::Resource) {
            self.set_settings(id, runner, &[("texturepack-required".to_string(), "false".to_string())])?;
        }
        let title = record.map_or_else(|| content::title_of(&members), |r| r.title);
        crate::log::line(LOG, &format!("Undid mod {title} in world {id}."));
        Ok(Reply::done(format!("{title} is taken out of the world. The world was backed up first. {}", self.load_change(runner))))
    }

    /// Adds the mod, texture pack or map in `path` to world `id`, through every gate.
    pub(super) fn install_mod(&self, id: &str, runner: &WorldRunner, source: Source, title: Option<&str>) -> Result<Reply> {
        let world = self.world_config(id)?;
        if let WorldState::Running { players } = runner.state()
            && !players.is_empty()
        {
            return Err(Error::Invalid(format!("{} is playing in {} now. Add mods when the world is empty, so nobody is disconnected.", players.join(", "), world.name)));
        }
        let _busy = self.begin_long(id, "adding a mod")?;
        let scratch = self.home.join("downloads").join(format!("mod-{}", lock(&self.config).new_id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).map_err(|e| Error::io("creating the downloads folder", &e))?;
        let result = self.install_from(id, runner, &world, &source, title, &scratch);
        remove_dir_retrying(&scratch);
        if let Err(e) = &result {
            crate::log::line(LOG, &format!("A mod was not added to world {id}: {e}"));
        }
        result
    }

    fn install_from(&self, id: &str, runner: &WorldRunner, world: &WorldConfig, source: &Source, title: Option<&str>, scratch: &Path) -> Result<Reply> {
        // Gate 1: what it is.
        let server = content::server_version(&world.version);
        let found = match source {
            Source::File(path) => {
                let found = content::inspect(path, scratch, server)?;
                if found.world.is_some() {
                    let mut reply = self.import_world(&path.to_string_lossy(), title, &world.version)?;
                    reply.message = format!("This is a whole world (a map), so it became a new world. {}", reply.message);
                    return Ok(reply);
                }
                found
            }
            Source::Library(dirs) => content::Inspection { packs: dirs.iter().map(|d| content::classify(d, server)).collect(), world: None },
        };
        // Gate 2: every part it needs.
        let level = self.level_dir(id)?;
        let in_world: Vec<String> = world_packs(&level).iter().map(|p| p.pack.uuid.clone()).collect();
        let plan = content::plan(&found.packs, &in_world)?;
        let name = title.map_or_else(|| content::title_of(&plan.packs), String::from);
        // Gate 3: a backup, with the world's packs.
        let backup = self.fresh_backup(id, runner)?;
        let (_, level_name) = worlds::level(&world_dir(&self.home, id))?;
        // Gate 4: a test run of a copy of the world with the mod.
        let errors = self.dry_run(id, world, &backup.join("worlds").join(&level_name), &plan)?;
        if !errors.is_empty() {
            for error in &errors {
                crate::log::line(LOG, &format!("Test of {name}: {error}"));
            }
            return Err(Error::Invalid(format!(
                "{name} was not added. A test copy of the world loaded it and Minecraft reported {} error(s), so it would not work right. The first: {}",
                errors.len(),
                errors[0]
            )));
        }
        // Gate 5: the change itself, on a stopped world.
        let was_running = is_busy(&runner.state());
        if was_running {
            self.stop_and_wait(runner)?;
        }
        let applied = self.apply_plan(id, runner, &level, &plan, &name);
        if was_running {
            runner.send(Input::Start);
        }
        applied?;
        // A file's packs also go to the library, sorted into its pages by what they are.
        if let Source::File(path) = source
            && let Err(e) = packs_fs::add(&self.home, path)
        {
            crate::log::line(LOG, &format!("{name} is in the world but not in the library: {e}"));
        }
        let mut words = format!("{name} is in {}. It passed the test run. The world was backed up first.", world.name);
        if plan.beta {
            words.push_str(" It uses beta scripts, so Beta APIs is on; a server update may break it.");
        }
        if !plan.skipped.is_empty() {
            words.push_str(&format!(" Left out: {}", plan.skipped.join(" ")));
        }
        if was_running {
            words.push_str(" The world restarted with it.");
        }
        Ok(Reply::done(words))
    }

    fn stop_and_wait(&self, runner: &WorldRunner) -> Result<()> {
        runner.send(Input::Stop);
        let end = Instant::now() + worlds::STOP_WAIT;
        while !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
            if Instant::now() > end {
                return Err(Error::Invalid("The world did not stop. Nothing was changed.".into()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn apply_plan(&self, id: &str, runner: &WorldRunner, level: &Path, plan: &Plan, name: &str) -> Result<()> {
        std::fs::create_dir_all(level).map_err(|e| Error::io("creating the world folder", &e))?;
        for pack in &plan.packs {
            packs_fs::put_in_world(level, pack)?;
        }
        if plan.beta {
            let path = self.level_dat_path(id)?;
            let bytes = std::fs::read(&path).map_err(|e| Error::io("reading level.dat", &e))?;
            let mut dat = crate::server::nbt::read_level_dat(&bytes)?;
            if !crate::server::nbt::beta_apis(&dat) {
                crate::server::nbt::set_beta_apis(&mut dat);
                crate::app::config::write_atomic(&path, &crate::server::nbt::write_level_dat(&dat))?;
            }
        }
        let wdir = world_dir(&self.home, id);
        allow_modules(&wdir, &plan.modules)?;
        if plan.textures {
            // Consoles skip optional resource packs too easily: the player must download them.
            self.set_settings(id, runner, &[("texturepack-required".to_string(), "true".to_string())])?;
        }
        let mut records = read_records(level);
        let uuids: Vec<&str> = plan.packs.iter().map(|p| p.uuid.as_str()).collect();
        // A reinstall or an update replaces the card of the same packs.
        records.retain(|r| !r.packs.iter().any(|(_, u, _)| uuids.contains(&u.as_str())));
        records.push(Record {
            id: format!("m{}", lock(&self.config).new_id()),
            title: name.to_string(),
            kind: plan.kind.to_string(),
            packs: plan.packs.iter().map(|p| (p.kind.word().to_string(), p.uuid.clone(), p.version_text())).collect(),
            beta: plan.beta,
        });
        write_records(level, &records)?;
        let parts: Vec<String> = plan.packs.iter().map(|p| format!("{} {}", p.name, p.version_text())).collect();
        crate::log::line(LOG, &format!("Added mod {name} to world {id}: {}.", parts.join(", ")));
        Ok(())
    }

    /// Loads a copy of the level in `source` with the plan's packs on a hidden server, and gives
    /// the errors Minecraft reports for them. Errors the world has without the mod do not count.
    fn dry_run(&self, id: &str, world: &WorldConfig, source: &Path, plan: &Plan) -> Result<Vec<String>> {
        let dir = self.home.join("dryrun");
        remove_dir_retrying(&dir);
        let result = (|| {
            link_world(&version_dir(&self.home, &world.version), &dir)?;
            let wdir = world_dir(&self.home, id);
            if wdir.join("config").is_dir() {
                crate::server::backup::copy_dir(&wdir.join("config"), &dir.join("config"))?;
            }
            allow_modules(&dir, &plan.modules)?;
            let mut props = crate::server::properties::Properties::load(&wdir.join("server.properties"))?;
            props.set("level-name", "test");
            props.set("server-port", &free_port()?.to_string());
            props.set("server-portv6", &free_port()?.to_string());
            props.set("content-log-console-output-enabled", "true");
            props.set("content-log-file-enabled", "false");
            props.set("enable-lan-visibility", "false");
            props.remove("server-udp-ports");
            props.remove("server-public-ip");
            props.save(&dir.join("server.properties"))?;
            let level = dir.join("worlds").join("test");
            if source.is_dir() {
                crate::server::backup::copy_dir(source, &level)?;
            }
            std::fs::create_dir_all(&level).map_err(|e| Error::io("creating the test world", &e))?;
            if plan.beta && level.join("level.dat").is_file() {
                let bytes = std::fs::read(level.join("level.dat")).map_err(|e| Error::io("reading level.dat", &e))?;
                let mut dat = crate::server::nbt::read_level_dat(&bytes)?;
                crate::server::nbt::set_beta_apis(&mut dat);
                std::fs::write(level.join("level.dat"), crate::server::nbt::write_level_dat(&dat)).map_err(|e| Error::io("writing level.dat", &e))?;
            }
            for pack in &plan.packs {
                packs_fs::put_in_world(&level, pack)?;
            }
            crate::log::line(LOG, &format!("Testing a mod for world {id} on a hidden copy of it."));
            let with_mod = content_errors(&run_test_server(&dir)?);
            if with_mod.is_empty() {
                return Ok(Vec::new());
            }
            // Errors the world had before do not count against the mod.
            for pack in &plan.packs {
                packs_fs::set_on(&level, pack, false)?;
            }
            let before = content_errors(&run_test_server(&dir)?);
            Ok(with_mod.into_iter().filter(|e| !before.contains(e)).collect())
        })();
        remove_dir_retrying(&dir);
        result
    }
}

/// Lets the server load the script modules a mod uses.
fn allow_modules(world_dir: &Path, wanted: &[String]) -> Result<()> {
    let wanted: Vec<&String> = wanted.iter().filter(|m| m.starts_with("@minecraft/")).collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let modules = crate::server::extras::read_modules(world_dir)?;
    let mut allowed: Vec<String> = modules.iter().filter(|(_, on)| *on).map(|(name, _)| name.clone()).collect();
    let before = allowed.len();
    for module in wanted {
        if !allowed.contains(module) {
            allowed.push(module.clone());
        }
    }
    if allowed.len() == before {
        return Ok(());
    }
    crate::server::extras::write_modules(world_dir, &allowed)
}
