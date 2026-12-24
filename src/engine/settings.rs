//! A world's `server.properties`, with types: reading, checking and writing it.

use super::*;

use crate::server::nbt::{LevelDat, Rule, default_role, game_rules, read_level_dat, set_default_role, set_rule, write_level_dat};
use crate::server::properties::Properties;

const ROLES: [&str; 3] = ["visitor", "member", "operator"];
const WAIT: &str = "Wait until it has started or stopped.";
/// Settings named `experiment:<key>` are Minecraft experiments in level.dat, not in server.properties.
const EXPERIMENT: &str = "experiment:";
/// The experiments the world settings offer: level.dat key, label and note.
const EXPERIMENTS: [(&str, &str, &str); 1] = [(
    "offhand_parity",
    "Any item in the left hand",
    "Minecraft's Off-hand Parity experiment: hold, place and use any block or item in the left hand, as in Java.",
)];
use crate::server::settings::{Kind, check_value, known, section_of, settings_of};

fn kind_json(kind: Kind) -> Vec<(&'static str, Json)> {
    let bound = |min: i64, max: i64| {
        let mut fields = Vec::new();
        if min != i64::MIN {
            fields.push(("min", n(min)));
        }
        if max != i64::MAX {
            fields.push(("max", n(max)));
        }
        fields
    };
    let mut fields = vec![(
        "kind",
        s(match kind {
            Kind::Bool => "bool",
            Kind::Choice(_) => "choice",
            Kind::Int { .. } => "int",
            Kind::Number { .. } => "number",
            Kind::Text { .. } => "text",
            Kind::Port => "port",
            Kind::Limit => "limit",
            Kind::Ratio => "ratio",
        }),
    )];
    match kind {
        Kind::Choice(choices) => fields.push(("choices", Json::Arr(choices.iter().map(|c| s(*c)).collect()))),
        Kind::Int { min, max } => fields.extend(bound(min, max)),
        Kind::Number { min, max } => {
            fields.push(("min", n(min)));
            if max != f64::MAX {
                fields.push(("max", n(max)));
            }
        }
        Kind::Port => fields.extend(bound(1, 65535)),
        _ => {}
    }
    fields
}

impl Inner {
    pub(super) fn pending_of(&self, id: &str) -> Vec<String> {
        lock(&self.pending).get(id).cloned().unwrap_or_default()
    }

    fn properties_of(&self, id: &str) -> Result<(PathBuf, Properties)> {
        self.world_config(id)?;
        let file = world_dir(&self.home, id).join("server.properties");
        let props = Properties::load(&file)?;
        Ok((file, props))
    }

    pub(super) fn settings(&self, id: &str) -> Result<Reply> {
        let (_, props) = self.properties_of(id)?;
        let mut settings: Vec<Json> = settings_of(&props)
            .iter()
            .map(|setting| {
                let mut fields = vec![("key", s(&setting.key)), ("value", s(&setting.value)), ("section", s(section_of(setting).word()))];
                match setting.known {
                    Some(k) => {
                        fields.push(("label", s(k.label)));
                        fields.extend(kind_json(k.kind));
                        fields.push(("live", Json::Bool(k.live)));
                        if let Some(by) = k.managed {
                            fields.push(("managed", s(by)));
                        }
                    }
                    None => {
                        fields.extend([("label", s(&setting.key)), ("kind", s("text")), ("live", Json::Bool(false))]);
                    }
                }
                obj(fields)
            })
            .collect();
        // A world that never started has no level.dat yet: its experiments read as off.
        let level = self.level_dir(id).ok();
        let dat = self.read_level(id).ok().map(|(_, dat)| dat);
        for (key, label, note) in EXPERIMENTS {
            let waiting = level.as_deref().and_then(|l| crate::server::packs::experiment_waiting(l, key));
            let on = waiting.unwrap_or_else(|| dat.as_ref().is_some_and(|d| crate::server::nbt::experiment(d, key)));
            settings.push(obj(vec![
                ("key", s(format!("{EXPERIMENT}{key}"))),
                ("value", s(on.to_string())),
                ("section", s("game")),
                ("label", s(label)),
                ("note", s(note)),
                ("kind", s("bool")),
                ("live", Json::Bool(false)),
            ]));
        }
        let pending = self.pending_of(id).iter().map(s).collect();
        Ok(Reply::done("Settings").with(obj(vec![("settings", Json::Arr(settings)), ("pending", Json::Arr(pending))])))
    }

    /// Turns a Minecraft experiment on or off in level.dat, after a backup. A running server
    /// writes its own level.dat as it stops, so then the change waits for its next start.
    /// Whether it waits.
    pub(super) fn set_experiment(&self, id: &str, runner: &WorldRunner, key: &str, on: bool) -> Result<bool> {
        let level = self.level_dir(id)?;
        let (_, dat) = self.read_level(id).map_err(|_| Error::Invalid("Start the world once first: it has no level.dat yet.".into()))?;
        let now = crate::server::packs::experiment_waiting(&level, key).unwrap_or_else(|| crate::server::nbt::experiment(&dat, key));
        if now == on {
            return Ok(false);
        }
        self.fresh_backup(id, runner)?;
        crate::server::packs::experiment_at_start(&level, key, on)?;
        if is_stopped(&runner.state()) {
            crate::server::packs::finish_at_start(&level)?;
            return Ok(false);
        }
        crate::log::line(LOG, &format!("Experiment {key} of world {id} turns {} at its next start.", if on { "on" } else { "off" }));
        Ok(true)
    }

    /// The world, other than `id`, that uses this port.
    fn port_owner(&self, id: &str, port: u16) -> Option<String> {
        let config = lock(&self.config);
        config.worlds.iter().find(|w| w.id != id && (w.port == port || w.port_v6 == port)).map(|w| w.name.clone())
    }

    pub(super) fn set_settings(&self, id: &str, runner: &WorldRunner, changes: &[(String, String)]) -> Result<Reply> {
        if changes.is_empty() {
            return Err(Error::Invalid("Nothing to save.".into()));
        }
        let (experiments, changes): (Vec<_>, Vec<_>) = changes.iter().cloned().partition(|(k, _): &(String, String)| k.starts_with(EXPERIMENT));
        let mut waiting = Vec::new();
        for (key, value) in &experiments {
            let name = &key[EXPERIMENT.len()..];
            let Some((_, label, _)) = EXPERIMENTS.iter().find(|(k, _, _)| *k == name) else {
                return Err(Error::Invalid(format!("{name} is not an experiment this app can change.")));
            };
            if self.set_experiment(id, runner, name, value.trim() == "true")? {
                waiting.push((*label).to_string());
            }
        }
        if changes.is_empty() {
            return Ok(self.saved_until_restart(id, waiting));
        }
        let refuse = |why: String| Error::Invalid(format!("{} Nothing was saved.", why.trim_end_matches(" Nothing was saved.")));
        let mut checked = Vec::new();
        for (key, value) in &changes {
            if key.is_empty() || key.contains(['=', '#', '\r', '\n', ' ']) {
                return Err(refuse(format!("\"{key}\" is not a setting name.")));
            }
            let value = check_value(key, value).map_err(|e| refuse(e.to_string()))?;
            if matches!(key.as_str(), "server-port" | "server-portv6") {
                let port: u16 = value.parse().unwrap_or(0);
                if let Some(owner) = self.port_owner(id, port) {
                    return Err(refuse(format!("Port {port} is used by {owner}. Choose another.")));
                }
            }
            checked.push((key.clone(), value));
        }
        let (file, mut props) = self.properties_of(id)?;
        let changed: Vec<(String, String)> = checked.into_iter().filter(|(k, v)| props.get(k) != Some(v.as_str())).collect();
        for (key, value) in &changed {
            props.set(key, value);
        }
        if !changed.is_empty() {
            props.save(&file)?;
        }
        let port = |key: &str| changed.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.parse::<u16>().ok());
        if port("server-port").is_some() || port("server-portv6").is_some() {
            let world = self.change_world(id, |w| {
                w.port = port("server-port").unwrap_or(w.port);
                w.port_v6 = port("server-portv6").unwrap_or(w.port_v6);
            })?;
            runner.update(world);
        }
        let running = matches!(runner.state(), WorldState::Running { .. });
        for (key, value) in &changed {
            let live = known(key).is_some_and(|k| k.live);
            if live && running && runner.send_command(&format!("changesetting {key} {value}")).is_ok() {
                continue;
            }
            if is_active(&runner.state()) {
                waiting.push(key.clone());
            }
        }
        Ok(self.saved_until_restart(id, waiting))
    }

    /// "Saved.", or, when `waiting` is not empty, notes those keys for the world's next start.
    pub(super) fn saved_until_restart(&self, id: &str, waiting: Vec<String>) -> Reply {
        if waiting.is_empty() {
            return Reply::done("Saved.");
        }
        let mut pending = lock(&self.pending);
        let list = pending.entry(id.to_string()).or_default();
        for key in waiting {
            if !list.contains(&key) {
                list.push(key);
            }
        }
        Reply::done(format!("Saved. Restart the world to apply: {}.", list.join(", ")))
    }

    pub(super) fn extras(&self, id: &str) -> Result<Reply> {
        use crate::server::extras::{read_limits, read_modules, read_words};
        self.world_config(id)?;
        let wdir = world_dir(&self.home, id);
        let limits = read_limits(&wdir)?.map_or(Json::Null, |limits| {
            Json::Arr(limits.iter().map(|l| obj(vec![("name", s(&l.name)), ("drain", s(&l.drain)), ("bucket", n(l.bucket))])).collect())
        });
        let words = Json::Arr(read_words(&wdir)?.iter().map(s).collect());
        let modules = Json::Arr(read_modules(&wdir)?.iter().map(|(name, on)| obj(vec![("name", s(name)), ("on", Json::Bool(*on))])).collect());
        Ok(Reply::done("Extras").with(obj(vec![("limits", limits), ("words", words), ("modules", modules)])))
    }

    /// Writes one of the extra files; a running world reads it at its next start.
    pub(super) fn set_extra(&self, id: &str, runner: &WorldRunner, what: &str, write: impl FnOnce(&Path) -> Result<()>) -> Result<Reply> {
        self.world_config(id)?;
        write(&world_dir(&self.home, id))?;
        let waiting = if is_active(&runner.state()) { vec![what.to_string()] } else { Vec::new() };
        Ok(self.saved_until_restart(id, waiting))
    }
}

impl Inner {
    pub(super) fn level_dat_path(&self, id: &str) -> Result<PathBuf> {
        self.world_config(id)?;
        let wdir = world_dir(&self.home, id);
        let (_, level) = super::worlds::level(&wdir)?;
        Ok(wdir.join("worlds").join(level).join("level.dat"))
    }

    pub(super) fn read_level(&self, id: &str) -> Result<(PathBuf, LevelDat)> {
        let path = self.level_dat_path(id)?;
        let bytes = std::fs::read(&path).map_err(|e| Error::io("reading level.dat", &e))?;
        Ok((path, read_level_dat(&bytes)?))
    }

    pub(super) fn is_outside(&self, id: &str) -> bool {
        lock(&self.outside).contains_key(id)
    }

    pub(super) fn game_rules(&self, id: &str) -> Result<Reply> {
        let (_, dat) = self.read_level(id)?;
        let mut rules = game_rules(&dat);
        for (name, value) in lock(&self.noted_rules).get(id).into_iter().flatten() {
            if let Some((_, rule)) = rules.iter_mut().find(|(n, _)| n == name) {
                *rule = *value;
            }
        }
        let rules = rules
            .iter()
            .map(|(name, rule)| {
                let (kind, value) = match rule {
                    Rule::Bool(on) => ("bool", Json::Bool(*on)),
                    Rule::Int(number) => ("int", n(number)),
                };
                obj(vec![("name", s(name)), ("kind", s(kind)), ("value", value)])
            })
            .collect();
        let role = default_role(&dat).and_then(|level| usize::try_from(level).ok()).and_then(|level| ROLES.get(level)).map_or(Json::Null, |r| s(*r));
        Ok(Reply::done("Game rules").with(obj(vec![("rules", Json::Arr(rules)), ("default_role", role)])))
    }

    /// Backs the stopped world up, then writes its changed level.dat. A failed backup changes nothing.
    pub(super) fn change_level_dat(&self, id: &str, runner: &WorldRunner, change: impl FnOnce(&mut LevelDat) -> Result<()>) -> Result<()> {
        let (path, mut dat) = self.read_level(id)?;
        change(&mut dat)?;
        self.fresh_backup(id, runner)?;
        crate::app::config::write_atomic(&path, &write_level_dat(&dat))
    }

    pub(super) fn set_game_rule(&self, id: &str, runner: &WorldRunner, name: &str, value: &str) -> Result<Reply> {
        let (_, dat) = self.read_level(id)?;
        let Some((_, current)) = game_rules(&dat).into_iter().find(|(n, _)| n == name) else {
            return Err(Error::Invalid(format!("This world has no rule {name}.")));
        };
        let value = value.trim();
        let rule = match current {
            Rule::Bool(_) => match value.to_ascii_lowercase().as_str() {
                "true" => Rule::Bool(true),
                "false" => Rule::Bool(false),
                _ => return Err(Error::Invalid(format!("{name} must be true or false."))),
            },
            Rule::Int(_) => Rule::Int(value.parse().map_err(|_| Error::Invalid(format!("{name} must be a whole number.")))?),
        };
        if self.is_outside(id) {
            return Err(Error::Invalid(WAIT.into()));
        }
        // The guard first: a Start is refused from here on, so it cannot slip in after the check.
        let _busy = self.begin_long(id, "changing a game rule")?;
        match runner.state() {
            WorldState::Running { .. } => {
                let text = match rule {
                    Rule::Bool(on) => on.to_string(),
                    Rule::Int(number) => number.to_string(),
                };
                runner.send_command(&format!("gamerule {name} {text}"))?;
                let mut noted = lock(&self.noted_rules);
                let list = noted.entry(id.to_string()).or_default();
                list.retain(|(n, _)| n != name);
                list.push((name.to_string(), rule));
                Ok(Reply::done(format!("Changed {name}. It is saved with the world.")))
            }
            WorldState::Stopped | WorldState::Failed(_) => {
                self.change_level_dat(id, runner, |dat| set_rule(dat, name, rule))?;
                Ok(Reply::done(format!("Changed {name}.")))
            }
            _ => Err(Error::Invalid(WAIT.into())),
        }
    }

    pub(super) fn set_default_role(&self, id: &str, runner: &WorldRunner, role: &str) -> Result<Reply> {
        let level = ROLES.iter().position(|r| r.eq_ignore_ascii_case(role.trim())).ok_or_else(|| Error::Invalid("The role must be visitor, member or operator.".into()))?;
        let stop_first = || Error::Invalid("Stop the world first. The world saves this in its own file.".into());
        if self.is_outside(id) {
            return Err(stop_first());
        }
        let _busy = self.begin_long(id, "changing the role of new players")?;
        if !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
            return Err(stop_first());
        }
        self.change_level_dat(id, runner, |dat| {
            set_default_role(dat, level as i32);
            Ok(())
        })?;
        Ok(Reply::done(format!("New players are now {}s.", ROLES[level])))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bench, plenty, world};
    use super::*;
    use crate::net::fake::FakeHttp;
    use crate::server::properties::Properties;

    fn act(b: &super::super::tests::Bench, id: &str, action: WorldAction) -> Reply {
        b.engine.handle(Request::World { id: id.into(), action })
    }

    fn set(pairs: &[(&str, &str)]) -> WorldAction {
        WorldAction::SetSettings(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    fn props(b: &super::super::tests::Bench, id: &str) -> Properties {
        Properties::load(&b.home().join("worlds").join(id).join("server.properties")).unwrap()
    }

    fn setting<'a>(reply: &'a Reply, key: &str) -> &'a Json {
        let Some(Json::Arr(all)) = reply.data.get("settings") else { panic!("{:?}", reply.data) };
        all.iter().find(|s| s.get("key").and_then(Json::str) == Some(key)).unwrap_or_else(|| panic!("no {key}"))
    }

    fn pending(b: &super::super::tests::Bench, id: &str) -> Vec<String> {
        let status = b.engine.handle(Request::Status);
        let Some(Json::Arr(worlds)) = status.data.get("worlds") else { panic!() };
        let world = worlds.iter().find(|w| w.get("id").and_then(Json::str) == Some(id)).unwrap();
        match world.get("pending") {
            Some(Json::Arr(keys)) => keys.iter().filter_map(Json::str).map(String::from).collect(),
            other => panic!("no pending: {other:?}"),
        }
    }

    /// Waits until the fake server has noted this command.
    fn sent(b: &super::super::tests::Bench, id: &str, command: &str) {
        let file = b.home().join("worlds").join(id).join("commands.txt");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let commands = std::fs::read_to_string(&file).unwrap_or_default();
            if commands.lines().any(|l| l == command) {
                return;
            }
            assert!(std::time::Instant::now() < end, "{command} was not sent: {commands}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn level_dat(b: &super::super::tests::Bench, id: &str) -> std::path::PathBuf {
        b.home().join("worlds").join(id).join("worlds/L/level.dat")
    }

    /// A real level.dat: two rules and a Visitor default.
    fn write_level_dat(b: &super::super::tests::Bench, id: &str) -> Vec<u8> {
        use crate::server::nbt::{LevelDat, Tag};
        let root = vec![("keepinventory".into(), Tag::Byte(0)), ("randomtickspeed".into(), Tag::Int(1)), ("playerPermissionsLevel".into(), Tag::Int(0))];
        let bytes = crate::server::nbt::write_level_dat(&LevelDat { version: 10, name: String::new(), root });
        std::fs::write(level_dat(b, id), &bytes).unwrap();
        bytes
    }

    fn rule(reply: &Reply, name: &str) -> String {
        let Some(Json::Arr(rules)) = reply.data.get("rules") else { panic!("{:?}", reply.data) };
        let found = rules.iter().find(|r| r.get("name").and_then(Json::str) == Some(name)).unwrap();
        match found.get("value") {
            Some(Json::Bool(on)) => on.to_string(),
            Some(Json::Num(number)) => number.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn set_rule(name: &str, value: &str) -> WorldAction {
        WorldAction::SetGameRule { name: name.into(), value: value.into() }
    }

    #[test]
    fn rules_follow_the_world_state() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, true)], several_worlds: true, ..Config::default() }, &[("b2", "never_starts")], plenty, FakeHttp::default());
        let before = write_level_dat(&b, "a1");
        write_level_dat(&b, "b2");
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", WorldAction::GameRules);
        assert!(reply.ok, "{}", reply.message);
        assert_eq!((rule(&reply, "keepinventory").as_str(), rule(&reply, "randomtickspeed").as_str()), ("false", "1"));
        assert_eq!(reply.data.get("default_role").and_then(Json::str), Some("visitor"));
        let reply = act(&b, "a1", set_rule("keepinventory", "true"));
        assert_eq!(reply.message, "Changed keepinventory. It is saved with the world.");
        sent(&b, "a1", "gamerule keepinventory true");
        assert_eq!(std::fs::read(level_dat(&b, "a1")).unwrap(), before, "a running world's file is the server's");
        assert_eq!(rule(&act(&b, "a1", WorldAction::GameRules), "keepinventory"), "true", "the engine notes it");
        assert_eq!(act(&b, "a1", set_rule("randomtickspeed", "fast")).message, "randomtickspeed must be a whole number.");
        assert_eq!(act(&b, "a1", set_rule("nosuchrule", "true")).message, "This world has no rule nosuchrule.");
        assert_eq!(act(&b, "b2", set_rule("keepinventory", "true")).message, "Wait until it has started or stopped.");
        b.engine.shutdown();
    }

    #[test]
    fn a_stopped_world_is_backed_up_before_level_dat_changes() {
        // No daily backup: its catch-up run would be the backup counted here.
        let mut w = world("a1", 19132, false);
        w.backup.enabled = false;
        let b = bench(Config { worlds: vec![w], ..Config::default() }, &[], plenty, FakeHttp::default());
        let before = write_level_dat(&b, "a1");
        let reply = act(&b, "a1", set_rule("randomtickspeed", "3"));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(rule(&act(&b, "a1", WorldAction::GameRules), "randomtickspeed"), "3");
        let backups: Vec<_> = std::fs::read_dir(b.home().join("backups/a1")).unwrap().flatten().collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(backups[0].path().join("worlds/L/level.dat")).unwrap(), before, "the old level.dat is in the backup");
        b.engine.shutdown();
    }

    #[test]
    fn a_failed_backup_changes_nothing() {
        // No daily backup: its catch-up run would make the backup folder this test blocks.
        let mut w = world("a1", 19132, false);
        w.backup.enabled = false;
        let b = bench(Config { worlds: vec![w], ..Config::default() }, &[], plenty, FakeHttp::default());
        let before = write_level_dat(&b, "a1");
        std::fs::create_dir_all(b.home().join("backups")).unwrap();
        std::fs::write(b.home().join("backups/a1"), "a file where the backups go").unwrap();
        assert!(!act(&b, "a1", set_rule("keepinventory", "true")).ok);
        assert!(!act(&b, "a1", WorldAction::SetDefaultRole("member".into())).ok);
        assert_eq!(std::fs::read(level_dat(&b, "a1")).unwrap(), before);
        b.engine.shutdown();
    }

    #[test]
    fn default_role_needs_a_stopped_world() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        write_level_dat(&b, "a1");
        b.wait_state("a1", "running", 10);
        assert_eq!(act(&b, "a1", WorldAction::SetDefaultRole("member".into())).message, "Stop the world first. The world saves this in its own file.");
        assert!(act(&b, "a1", WorldAction::Stop).ok);
        b.wait_state("a1", "stopped", 10);
        assert_eq!(act(&b, "a1", WorldAction::SetDefaultRole("boss".into())).message, "The role must be visitor, member or operator.");
        assert!(act(&b, "a1", WorldAction::SetDefaultRole("Member".into())).ok);
        assert_eq!(act(&b, "a1", WorldAction::GameRules).data.get("default_role").and_then(Json::str), Some("member"));
        assert!(!crate::server::import::visitor_by_default(&level_dat(&b, "a1")), "no Visitor warning any more");
        b.engine.shutdown();
    }

    #[test]
    fn extras_are_listed_and_wait_for_a_restart() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", WorldAction::Extras);
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.data.get("limits"), Some(&Json::Null), "this world has no packetlimitconfig.json");
        let reply = act(&b, "a1", WorldAction::SetWords(vec![" bad ".into(), "worse".into()]));
        assert_eq!(reply.message, "Saved. Restart the world to apply: profanity_filter.wlist.");
        assert!(act(&b, "a1", WorldAction::SetModules(vec!["@minecraft/server".into()])).ok);
        assert_eq!(pending(&b, "a1"), ["profanity_filter.wlist", "script modules"]);
        let reply = act(&b, "a1", WorldAction::Extras);
        let Some(Json::Arr(words)) = reply.data.get("words") else { panic!() };
        assert_eq!(words, &[Json::Str("bad".into()), Json::Str("worse".into())]);
        let Some(Json::Arr(modules)) = reply.data.get("modules") else { panic!() };
        let server = modules.iter().find(|m| m.get("name").and_then(Json::str) == Some("@minecraft/server")).unwrap();
        assert_eq!(server.get("on"), Some(&Json::Bool(true)));
        assert_eq!(act(&b, "a1", WorldAction::SetLimits(vec![("1".into(), 1)])).message, "The limits do not match the file. Open the tab again.");
        b.engine.shutdown();
    }

    #[test]
    fn settings_are_listed_with_kinds() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let reply = act(&b, "a1", WorldAction::Settings);
        assert!(reply.ok, "{}", reply.message);
        let level = setting(&reply, "level-name");
        assert_eq!(level.get("value").and_then(Json::str), Some("L"));
        assert_eq!(level.get("managed").and_then(Json::str), Some("changes when the world is renamed."));
        let view = setting(&reply, "view-distance");
        assert_eq!((view.get("kind").and_then(Json::str), view.get("min").and_then(Json::i64), view.get("max").and_then(Json::i64)), (Some("int"), Some(5), Some(96)));
        assert_eq!(view.get("section").and_then(Json::str), Some("performance"));
        let difficulty = setting(&reply, "difficulty");
        assert_eq!(difficulty.get("live"), Some(&Json::Bool(true)));
        let Some(Json::Arr(choices)) = difficulty.get("choices") else { panic!() };
        assert_eq!(choices.len(), 4);
        assert_eq!(setting(&reply, "max-players").get("max"), None, "no upper bound is sent");
        b.engine.shutdown();
    }

    #[test]
    fn a_bad_value_saves_nothing() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let before = std::fs::read(b.home().join("worlds/a1/server.properties")).unwrap();
        let reply = act(&b, "a1", set(&[("view-distance", "12"), ("difficulty", "Hard!")]));
        assert!(!reply.ok);
        assert_eq!(reply.message, "difficulty must be one of: peaceful, easy, normal, hard. Nothing was saved.");
        assert_eq!(std::fs::read(b.home().join("worlds/a1/server.properties")).unwrap(), before);
        let reply = act(&b, "a1", set(&[("view-distance", "12"), ("difficulty", "HARD")]));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!((props(&b, "a1").get("view-distance"), props(&b, "a1").get("difficulty")), (Some("12"), Some("hard")));
        assert!(pending(&b, "a1").is_empty(), "a stopped world takes it at its next start");
        b.engine.shutdown();
    }

    #[test]
    fn cheats_change_live_with_changesetting() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", set(&[("allow-cheats", "true")]));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(props(&b, "a1").get("allow-cheats"), Some("true"));
        sent(&b, "a1", "changesetting allow-cheats true");
        assert!(pending(&b, "a1").is_empty());
        b.engine.shutdown();
    }

    #[test]
    fn other_changes_wait_for_a_restart() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", set(&[("view-distance", "12")]));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.message, "Saved. Restart the world to apply: view-distance.");
        assert_eq!(pending(&b, "a1"), ["view-distance"]);
        assert!(act(&b, "a1", WorldAction::Restart).ok);
        let end = std::time::Instant::now() + Duration::from_secs(15);
        while !pending(&b, "a1").is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(pending(&b, "a1").is_empty(), "a start applies them");
        b.engine.shutdown();
    }

    #[test]
    fn a_port_in_use_is_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false), world("b2", 19134, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let reply = act(&b, "a1", set(&[("server-port", "19135")]));
        assert_eq!(reply.message, "Port 19135 is used by World b2. Choose another. Nothing was saved.");
        let reply = act(&b, "a1", set(&[("server-port", "19140")]));
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].port, 19140);
        assert_eq!(props(&b, "a1").get("server-port"), Some("19140"));
        b.engine.shutdown();
    }

    #[test]
    fn managed_keys_are_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        assert_eq!(act(&b, "a1", set(&[("server-public-ip", "1.2.3.4")])).message, "server-public-ip is set by the tunnel. Nothing was saved.");
        assert_eq!(act(&b, "a1", set(&[])).message, "Nothing to save.");
        b.engine.shutdown();
    }
}
