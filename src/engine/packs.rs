//! The pack library and the packs of each world.

use super::*;
use crate::server::packs::{self as packs_fs, Kind, Pack, find, library, parse_version, put_in_world, world_packs};
use std::path::PathBuf;

fn kind_of(word: &str) -> Result<Kind> {
    Kind::parse(word).ok_or_else(|| Error::Invalid("The pack kind must be behavior or resource.".into()))
}

fn version_of(text: &str) -> Result<[u32; 3]> {
    parse_version(text).ok_or_else(|| Error::Invalid(format!("{text} is not a pack version.")))
}

fn defaults_path(home: &Path) -> PathBuf {
    home.join("library").join("defaults.json")
}

/// The packs new worlds get, as `<kind>:<uuid>_<version>`.
fn read_defaults(home: &Path) -> Vec<String> {
    match std::fs::read_to_string(defaults_path(home)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    }
}

fn default_key(pack: &Pack) -> String {
    format!("{}:{}", pack.kind.word(), pack.key())
}

impl Inner {
    pub(super) fn level_dir(&self, id: &str) -> Result<PathBuf> {
        self.world_config(id)?;
        let wdir = world_dir(&self.home, id);
        let (_, level) = worlds::level(&wdir)?;
        Ok(wdir.join("worlds").join(level))
    }

    pub(super) fn library(&self) -> Result<Reply> {
        let defaults = read_defaults(&self.home);
        // The ids first, in a statement of their own: `level_dir` locks the config again, and a
        // guard kept alive across it would lock the engine for good.
        let ids: Vec<String> = lock(&self.config).worlds.iter().map(|w| w.id.clone()).collect();
        let worlds: Vec<(String, Vec<packs_fs::WorldPack>)> = ids.into_iter().filter_map(|id| Some((id.clone(), world_packs(&self.level_dir(&id).ok()?)))).collect();
        let items = library(&self.home)
            .iter()
            .map(|pack| {
                let mut json = pack.to_json();
                let using: Vec<Json> = worlds.iter().filter(|(_, list)| list.iter().any(|p| p.pack.uuid == pack.uuid)).map(|(id, _)| s(id)).collect();
                if let Json::Obj(fields) = &mut json {
                    fields.push(("worlds".into(), Json::Arr(using)));
                    fields.push(("default".into(), Json::Bool(defaults.contains(&default_key(pack)))));
                    // Its page comes from what the pack really is, read from its files.
                    let (class, why) = match crate::server::content::classify(&pack.folder, None).class {
                        Ok(crate::server::content::Class::BehaviorData) => ("mod", String::new()),
                        Ok(crate::server::content::Class::BehaviorScript { beta: false }) => ("script", String::new()),
                        Ok(crate::server::content::Class::BehaviorScript { beta: true }) => ("script-beta", String::new()),
                        Ok(crate::server::content::Class::Resource(sort)) => (sort.word(), String::new()),
                        Err(refusal) => ("refused", refusal.words(&pack.name)),
                    };
                    fields.push(("class".into(), s(class)));
                    fields.push(("why".into(), s(why)));
                }
                json
            })
            .collect();
        Ok(Reply::done("Library").with(obj(vec![("packs", Json::Arr(items))])))
    }

    /// Adds a library pack and the packs that come with it to a world, through every check.
    pub(super) fn install_library(&self, id: &str, runner: &WorldRunner, kind: &str, uuid: &str, version: &str) -> Result<Reply> {
        let (kind, version) = (kind_of(kind)?, version_of(version)?);
        let all = library(&self.home);
        let pack = find(&all, uuid, Some(version)).filter(|p| p.kind == kind).ok_or_else(|| Error::Invalid("That pack is not in the library.".into()))?;
        let mut dirs = vec![pack.folder.clone()];
        dirs.extend(packs_fs::companions(&self.home, &all, &pack).into_iter().map(|p| p.folder));
        dirs.dedup();
        self.install_mod(id, runner, super::mods::Source::Library(dirs), None)
    }

    pub(super) fn library_add(&self, path: &str) -> Result<Reply> {
        let added = packs_fs::add(&self.home, Path::new(path))?;
        let names: Vec<String> = added.iter().map(|p| format!("{} {}", p.name, p.version_text())).collect();
        crate::log::line(LOG, &format!("Added to the library: {}.", names.join(", ")));
        Ok(Reply::done(format!("Added {}.", names.join(", "))))
    }

    pub(super) fn library_remove(&self, kind: &str, uuid: &str, version: &str) -> Result<Reply> {
        let (kind, version) = (kind_of(kind)?, version_of(version)?);
        let pack = find(&library(&self.home), uuid, Some(version)).filter(|p| p.kind == kind).ok_or_else(|| Error::Invalid("That pack is not in the library.".into()))?;
        std::fs::remove_dir_all(&pack.folder).map_err(|e| Error::io("removing the pack", &e))?;
        let mut defaults = read_defaults(&self.home);
        defaults.retain(|d| *d != default_key(&pack));
        self.write_defaults(&defaults)?;
        crate::log::line(LOG, &format!("Removed {} {} from the library.", pack.name, pack.version_text()));
        Ok(Reply::done(format!("Removed {} from the library. Worlds that have it keep their copy.", pack.name)))
    }

    pub(super) fn library_default(&self, kind: &str, uuid: &str, version: &str, on: bool) -> Result<Reply> {
        let (kind, version) = (kind_of(kind)?, version_of(version)?);
        let pack = find(&library(&self.home), uuid, Some(version)).filter(|p| p.kind == kind).ok_or_else(|| Error::Invalid("That pack is not in the library.".into()))?;
        let mut defaults = read_defaults(&self.home);
        defaults.retain(|d| *d != default_key(&pack));
        if on {
            defaults.push(default_key(&pack));
        }
        self.write_defaults(&defaults)?;
        Ok(Reply::done(if on { format!("New worlds get {}.", pack.name) } else { format!("New worlds no longer get {}.", pack.name) }))
    }

    fn write_defaults(&self, defaults: &[String]) -> Result<()> {
        std::fs::create_dir_all(self.home.join("library")).map_err(|e| Error::io("creating the library folder", &e))?;
        crate::app::config::write_atomic(&defaults_path(&self.home), Json::Arr(defaults.iter().map(s).collect()).to_string().as_bytes())
    }

    /// Puts the Default packs into a new world's level folder. A pack that fails is logged.
    pub(super) fn put_defaults(&self, level: &Path) {
        let defaults = read_defaults(&self.home);
        if defaults.is_empty() {
            return;
        }
        let packs = library(&self.home);
        for pack in packs.iter().filter(|p| defaults.contains(&default_key(p))) {
            if let Err(e) = std::fs::create_dir_all(level).map_err(|e| Error::io("creating the world folder", &e)).and_then(|_| put_in_world(level, pack)) {
                crate::log::line(LOG, &format!("Could not add {} to the new world: {e}", pack.name));
            }
        }
        if let Err(e) = super::mods::restack(level) {
            crate::log::line(LOG, &format!("Could not order the packs of the new world: {e}"));
        }
    }

    pub(super) fn packs_of(&self, id: &str) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let packs = world_packs(&level);
        let beta = packs_fs::beta_waiting(&level)
            || self.level_dat_path(id).ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| crate::server::nbt::read_level_dat(&b).ok()).is_some_and(|d| crate::server::nbt::beta_apis(&d));
        let problems = packs_fs::problems(&packs, beta);
        let items = packs
            .iter()
            .map(|p| {
                let mut json = p.pack.to_json();
                if let Json::Obj(fields) = &mut json {
                    fields.push(("on".into(), Json::Bool(p.on)));
                }
                json
            })
            .collect();
        Ok(Reply::done("Packs").with(obj(vec![("packs", Json::Arr(items)), ("problems", Json::Arr(problems.iter().map(s).collect())), ("beta_apis", Json::Bool(beta))])))
    }

    pub(super) fn add_pack(&self, id: &str, runner: &WorldRunner, kind: &str, uuid: &str, version: &str) -> Result<Reply> {
        let (kind, version) = (kind_of(kind)?, version_of(version)?);
        let all = library(&self.home);
        let pack = find(&all, uuid, Some(version)).filter(|p| p.kind == kind).ok_or_else(|| Error::Invalid("That pack is not in the library.".into()))?;
        let level = self.level_dir(id)?;
        std::fs::create_dir_all(&level).map_err(|e| Error::io("creating the world folder", &e))?;
        // A mod brings the packs it needs that the library has (an .mcaddon's resource pack).
        let mut todo = vec![pack.clone()];
        todo.extend(packs_fs::companions(&self.home, &all, &pack));
        let mut done: Vec<String> = Vec::new();
        let mut textures = false;
        while let Some(next) = todo.pop() {
            if done.contains(&next.uuid) {
                continue;
            }
            put_in_world(&level, &next)?;
            textures |= next.kind == Kind::Resource;
            done.push(next.uuid.clone());
            for (need, v) in &next.needs {
                if let Some(dep) = find(&all, need, Some(*v)).or_else(|| find(&all, need, None)) {
                    todo.push(dep);
                }
            }
        }
        if textures {
            // Consoles skip optional resource packs too easily: the player must download them.
            self.set_settings(id, runner, &[("texturepack-required".to_string(), "true".to_string())])?;
        }
        crate::log::line(LOG, &format!("Added {} {} to world {id}.", pack.name, pack.version_text()));
        self.pack_saved(id, runner, &format!("Added {}.", pack.name))
    }

    pub(super) fn change_pack(&self, id: &str, runner: &WorldRunner, kind: &str, uuid: &str, change: impl FnOnce(&Path, &Pack) -> Result<()>) -> Result<Reply> {
        let kind = kind_of(kind)?;
        let level = self.level_dir(id)?;
        let pack = world_packs(&level).into_iter().map(|p| p.pack).find(|p| p.kind == kind && p.uuid == uuid).ok_or_else(|| Error::Invalid("The world has no such pack.".into()))?;
        change(&level, &pack)?;
        let now = match world_packs(&level).into_iter().find(|p| p.pack.kind == kind && p.pack.uuid == uuid) {
            Some(p) if p.on => "on",
            Some(_) => "off",
            None => "removed",
        };
        crate::log::line(LOG, &format!("Pack {} in world {id}: now {now}.", pack.name));
        self.pack_saved(id, runner, "Saved.")
    }

    fn pack_saved(&self, id: &str, runner: &WorldRunner, words: &str) -> Result<Reply> {
        let mut reply = self.set_extra(id, runner, "packs", |_| Ok(()))?;
        reply.message = words.to_string();
        Ok(reply)
    }

    pub(super) fn beta_apis(&self, id: &str, runner: &WorldRunner) -> Result<Reply> {
        let stop_first = || Error::Invalid("Stop the world first. The world saves this in its own file.".into());
        if self.is_outside(id) {
            return Err(stop_first());
        }
        let _busy = self.begin_long(id, "turning on Beta APIs")?;
        if !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
            return Err(stop_first());
        }
        self.change_level_dat(id, runner, |dat| {
            crate::server::nbt::set_beta_apis(dat);
            Ok(())
        })?;
        Ok(Reply::done("Beta APIs are on. The world was backed up first."))
    }
}
