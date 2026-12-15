//! Server versions from the internet, a world's version, and `.mcworld` export.

use super::*;
use crate::server::layout::{SHARED, link_world, version_dir};
use crate::server::versions::{install, number, online, valid};

/// One download at a time: two would fight over the same files.
static INSTALLING: Mutex<()> = Mutex::new(());

/// Shared files a world may have made its own (the Settings tab writes them): kept on a version change.
const WORLD_EDITS: [&str; 2] = ["profanity_filter.wlist", "packetlimitconfig.json"];

impl Inner {
    pub(super) fn online_versions(&self) -> Result<Reply> {
        let (newest, all) = online(&*self.http)?;
        let installed: Vec<Json> = worlds::installed_versions(&self.home).iter().map(s).collect();
        Ok(Reply::done("Versions").with(obj(vec![("newest", s(&newest)), ("versions", Json::Arr(all.iter().map(s).collect())), ("installed", Json::Arr(installed))])))
    }

    pub(super) fn install_version(&self, version: &str) -> Result<Reply> {
        if !valid(version) {
            return Err(Error::Invalid(format!("{version} is not a version number.")));
        }
        if version_dir(&self.home, version).join("bedrock_server.exe").is_file() {
            return Ok(Reply::done(format!("Server {version} is already here.")));
        }
        let _one = INSTALLING.try_lock().map_err(|_| Error::Invalid("Another version is downloading. Wait for it to finish.".into()))?;
        crate::log::line(LOG, &format!("Downloading server {version} from minecraft.net."));
        let http = crate::win::http::WinHttp::new()?;
        let tenth = std::sync::atomic::AtomicU64::new(0);
        let progress = |got: u64, total: Option<u64>| {
            if let Some(total) = total.filter(|t| *t > 0) {
                let now = got * 10 / total;
                if now > tenth.swap(now, std::sync::atomic::Ordering::Relaxed) {
                    crate::log::line(LOG, &format!("Server {version}: {}0 % downloaded.", now));
                }
            }
        };
        install(&http, &self.home, version, &progress)?;
        crate::log::line(LOG, &format!("Installed server {version}."));
        Ok(Reply::done(format!("Server {version} is installed.")))
    }

    pub(super) fn set_version(&self, id: &str, runner: &WorldRunner, version: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        if world.version == version {
            return Ok(Reply::done(format!("{} already uses {version}.", world.name)));
        }
        if number(version) < number(&world.version) {
            return Err(Error::Invalid(format!("{} cannot go back to an older version. Restore a backup made with {version} instead.", world.name)));
        }
        let vdir = version_dir(&self.home, version);
        if !vdir.join("bedrock_server.exe").is_file() {
            return Err(Error::Invalid(format!("Server {version} is not installed. Download it first.")));
        }
        let stop_first = || Error::Invalid(format!("Stop {} first.", world.name));
        if self.is_outside(id) {
            return Err(stop_first());
        }
        let _busy = self.begin_long(id, "changing the version")?;
        if !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
            return Err(stop_first());
        }
        // The new version upgrades the world when it starts; the backup keeps the way back.
        self.fresh_backup(id, runner)?;
        let wdir = world_dir(&self.home, id);
        // Only Mojang's own files go: packs the owner added to these folders stay.
        let old = version_dir(&self.home, &world.version);
        for name in SHARED.iter().filter(|n| !WORLD_EDITS.contains(n)) {
            for from in [&old, &vdir] {
                remove_matching(&from.join(name), &wdir.join(name))?;
            }
        }
        link_world(&vdir, &wdir)?;
        self.change_world(id, |w| w.version = version.to_string())?;
        crate::log::line(LOG, &format!("{} ({id}) now uses server {version}.", world.name));
        Ok(Reply::done(format!("{} now uses server {version}. It was backed up first.", world.name)))
    }

    pub(super) fn export(&self, id: &str, runner: &WorldRunner, path: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let target = std::path::PathBuf::from(path);
        let target = if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("mcworld")) { target } else { target.with_extension("mcworld") };
        let _busy = self.begin_long(id, "exporting")?;
        let backup = self.fresh_backup(id, runner)?;
        let worlds = backup.join("worlds");
        let level = crate::server::layout::read_dir(&worlds)?.into_iter().find(|e| e.path().is_dir()).ok_or_else(|| Error::Invalid("The backup has no world in it.".into()))?;
        let files = crate::zip::files_under(&level.path(), "")?;
        let part = target.with_extension("mcworld.part");
        crate::zip::write(&part, &files)?;
        std::fs::rename(&part, &target).map_err(|e| Error::io("saving the .mcworld file", &e))?;
        crate::log::line(LOG, &format!("Exported {} ({id}) to {}.", world.name, target.display()));
        Ok(Reply::done(format!("Exported {} to {}.", world.name, target.display())))
    }
}

/// Removes from `world` every file that `version` also has at the same place, then any folder
/// left empty.
fn remove_matching(version: &Path, world: &Path) -> Result<()> {
    if version.is_file() {
        if world.is_file() {
            std::fs::remove_file(world).map_err(|e| Error::io("removing the old version's files", &e))?;
        }
        return Ok(());
    }
    if !version.is_dir() || !world.is_dir() {
        return Ok(());
    }
    for entry in crate::server::layout::read_dir(version)? {
        remove_matching(&entry.path(), &world.join(entry.file_name()))?;
    }
    if std::fs::read_dir(world).is_ok_and(|mut d| d.next().is_none()) {
        let _ = std::fs::remove_dir(world);
    }
    Ok(())
}
