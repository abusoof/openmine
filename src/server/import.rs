//! Bringing an existing Bedrock server folder in. The source is only ever read.

use crate::app::config::{Config, WorldConfig};
use crate::error::{Error, Result};
use crate::server::layout::{SHARED, exe_version, link_world, read_dir, version_dir, world_dir};
use crate::server::properties::Properties;
use std::path::{Path, PathBuf};

const EXE: &str = "bedrock_server.exe";
/// Files and folders of a world that never go into a version folder.
const OWN: [&str; 4] = ["worlds", "server.properties", "allowlist.json", "permissions.json"];

#[derive(Debug)]
pub struct ImportReport {
    pub world: WorldConfig,
    pub warnings: Vec<String>,
}

pub fn import(home: &Path, config: &mut Config, source: &Path, name: Option<&str>, tunnel: Option<&str>) -> Result<ImportReport> {
    import_with(home, config, source, name, tunnel, &is_running)
}

/// Whether a running `bedrock_server.exe` is this file.
pub fn is_running(exe: &Path) -> Result<bool> {
    let wanted = std::path::absolute(exe).unwrap_or_else(|_| exe.to_path_buf());
    Ok(crate::win::proc::running_exe_paths(EXE)?.iter().any(|(_, path)| path.as_os_str().eq_ignore_ascii_case(wanted.as_os_str())))
}

/// Leftovers that belong to neither the version nor the world: backups, logs, and a bot's
/// `cache/`, which holds Xbox sign-in tokens and must never be copied.
pub(crate) fn is_junk(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["world_backups", "backups", "logs", "cache", "packet-statistics.txt"].contains(&lower.as_str()) || lower.contains(".bak") || lower.ends_with(".log")
}

pub(crate) fn is_own(name: &str) -> bool {
    OWN.iter().any(|own| name.eq_ignore_ascii_case(own))
}

fn is_shared(name: &str) -> bool {
    SHARED.iter().any(|shared| name.eq_ignore_ascii_case(shared))
}

fn import_with(
    home: &Path,
    config: &mut Config,
    source: &Path,
    name: Option<&str>,
    tunnel: Option<&str>,
    running: &dyn Fn(&Path) -> Result<bool>,
) -> Result<ImportReport> {
    let source = std::path::absolute(source).map_err(|e| Error::io("reading the server folder", &e))?;
    let exe = source.join(EXE);
    if !exe.is_file() {
        return Err(Error::Invalid(format!("{} has no {EXE}. Choose the folder of a Bedrock Dedicated Server.", source.display())));
    }
    if running(&exe)? {
        return Err(Error::Invalid(format!("Stop the server in {} first, so the world is copied whole.", source.display())));
    }
    let version = exe_version(&exe)?;
    let vdir = version_dir(home, &version);
    if !vdir.exists() {
        copy_into(&source, &vdir, &|name| !is_own(name) && !is_junk(name))?;
    }
    let id = config.new_id();
    let wdir = world_dir(home, &id);
    let staging = temporary(&wdir);
    let build = || -> Result<()> {
        let _ = std::fs::remove_dir_all(&staging);
        link_world(&vdir, &staging)?;
        copy_tree(&source, &staging, &|name| !is_shared(name) && !is_junk(name), true)?;
        own_packs(&source, &vdir, &staging)?;
        std::fs::rename(&staging, &wdir).map_err(|e| Error::io("naming the world folder", &e))
    };
    if let Err(e) = build() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let props = Properties::load(&wdir.join("server.properties")).unwrap_or_else(|_| Properties::parse(""));
    let port = |key: &str, default: u16| props.get(key).and_then(|p| p.parse().ok()).unwrap_or(default);
    let level = props.get("level-name").unwrap_or("Bedrock level").to_string();
    let world = WorldConfig {
        id,
        name: name.map_or_else(|| level.clone(), String::from),
        version,
        port: port("server-port", 19132),
        port_v6: port("server-portv6", 19133),
        tunnel: tunnel.map(String::from),
        ..WorldConfig::default()
    };
    let mut warnings = Vec::new();
    if let Some(other) = config.worlds.iter().find(|w| [w.port, w.port_v6].iter().any(|p| *p == world.port || *p == world.port_v6)) {
        warnings.push(format!("{} uses port {} too. Only one of them can run at a time until you change a port.", other.name, world.port));
    }
    if visitor_by_default(&wdir.join("worlds").join(&level).join("level.dat")) {
        warnings.push(VISITOR_WARNING.into());
    }
    config.worlds.push(world.clone());
    if let Err(e) = config.save(home) {
        config.worlds.pop();
        let _ = std::fs::remove_dir_all(&wdir);
        return Err(e);
    }
    Ok(ImportReport { world, warnings })
}

fn temporary(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Copies the chosen top-level entries of `from` into a new folder `to`, through `to.tmp`.
fn copy_into(from: &Path, to: &Path, keep: &dyn Fn(&str) -> bool) -> Result<()> {
    let staging = temporary(to);
    let _ = std::fs::remove_dir_all(&staging);
    let result = copy_tree(from, &staging, keep, false).and_then(|()| std::fs::rename(&staging, to).map_err(|e| Error::io("naming the version folder", &e)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// Copies the top-level entries of `from` that `keep` accepts, with everything under them.
fn copy_tree(from: &Path, to: &Path, keep: &dyn Fn(&str) -> bool, replace: bool) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io("creating a folder", &e))?;
    for entry in read_dir(from)? {
        let name = entry.file_name();
        if keep(&name.to_string_lossy()) {
            copy_all(&entry.path(), &to.join(&name), replace)?;
        }
    }
    Ok(())
}

/// Packs are shared with the version only when they are the same. An add-on, or a pack this
/// server changed, is the world's own: it is copied in place of the links.
fn own_packs(source: &Path, version: &Path, world: &Path) -> Result<()> {
    for packs in ["behavior_packs", "resource_packs"] {
        let from = source.join(packs);
        if !from.is_dir() {
            continue;
        }
        for entry in read_dir(&from)? {
            let name = entry.file_name();
            if same_tree(&entry.path(), &version.join(packs).join(&name)) {
                continue;
            }
            let to = world.join(packs).join(&name);
            // Removing the links leaves the version's files as they are.
            let removed = if to.is_dir() { std::fs::remove_dir_all(&to) } else { std::fs::remove_file(&to) };
            if let Err(e) = removed
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(Error::io("replacing a shared pack", &e));
            }
            copy_all(&entry.path(), &to, false)?;
        }
    }
    Ok(())
}

/// Same names, sizes and contents. Equal size and time count as equal without reading.
fn same_tree(a: &Path, b: &Path) -> bool {
    if a.is_dir() {
        let names = |dir: &Path| -> Option<Vec<std::ffi::OsString>> {
            let mut names: Vec<_> = read_dir(dir).ok()?.iter().map(|e| e.file_name()).collect();
            names.sort();
            Some(names)
        };
        return b.is_dir() && matches!((names(a), names(b)), (Some(x), Some(y)) if x == y && x.iter().all(|n| same_tree(&a.join(n), &b.join(n))));
    }
    let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    if !y.is_file() || x.len() != y.len() {
        return false;
    }
    if x.modified().ok().is_some_and(|t| y.modified().ok() == Some(t)) {
        return true;
    }
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

fn copy_all(from: &Path, to: &Path, replace: bool) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| Error::io("creating a folder", &e))?;
        for entry in read_dir(from)? {
            copy_all(&entry.path(), &to.join(entry.file_name()), replace)?;
        }
        return Ok(());
    }
    if replace && to.exists() {
        // A hard link to a version file must not be written through: drop the name first.
        std::fs::remove_file(to).map_err(|e| Error::io("replacing a file", &e))?;
    }
    std::fs::copy(from, to).map(drop).map_err(|e| Error::io("copying a file", &e))
}

/// `level.dat` is little-endian NBT after an 8-byte header. An int tag (3) named
/// `playerPermissionsLevel` with value 0 makes new players Visitors.
pub(crate) const VISITOR_WARNING: &str = "This world makes new players Visitors, who cannot break blocks. Give every player a role in permissions.json (Operator or Member).";

/// The world's `playerPermissionsLevel` is 0 (Visitor). An unreadable file says nothing.
pub(crate) fn visitor_by_default(level_dat: &Path) -> bool {
    let Ok(bytes) = std::fs::read(level_dat) else { return false };
    crate::server::nbt::read_level_dat(&bytes).is_ok_and(|dat| crate::server::nbt::default_role(&dat) == Some(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::fake::TempDir;
    use crate::server::layout::tests::fake_version;
    use std::fs;

    /// A server folder like the owner's: Mojang's files, one world, settings and some leftovers.
    fn fake_server(dir: &Path, level: &str, port: u16, permission: Option<i32>) {
        fake_version(dir);
        fs::write(dir.join("server.properties"), format!("# hi\r\nlevel-name={level}\r\nserver-port={port}\r\nserver-portv6={}\r\ntransport=raknet\r\n", port + 1)).unwrap();
        fs::write(dir.join("permissions.json"), r#"[{"permission":"operator","xuid":"2533274800000001"}]"#).unwrap();
        fs::write(dir.join("server.properties.bak"), "old").unwrap();
        fs::create_dir_all(dir.join("world_backups/x")).unwrap();
        let world = dir.join("worlds").join(level);
        fs::create_dir_all(world.join("db")).unwrap();
        fs::write(world.join("db/000005.ldb"), "chunks").unwrap();
        let mut level_dat = vec![10, 0, 0, 0, 0, 0, 0, 0, 10, 0, 0];
        if let Some(value) = permission {
            level_dat.extend([3, 22, 0]);
            level_dat.extend(b"playerPermissionsLevel");
            level_dat.extend(value.to_le_bytes());
        }
        level_dat.push(0);
        let length = (level_dat.len() - 8) as u32;
        level_dat[4..8].copy_from_slice(&length.to_le_bytes());
        fs::write(world.join("level.dat"), level_dat).unwrap();
    }

    #[test]
    fn visitor_by_default_reads_the_tag() {
        use crate::server::nbt::{LevelDat, Tag, write_level_dat};
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join("level.dat");
        let write = |root: Vec<(String, Tag)>| fs::write(&file, write_level_dat(&LevelDat { version: 10, name: String::new(), root })).unwrap();
        write(vec![("playerPermissionsLevel".into(), Tag::Int(0))]);
        assert!(visitor_by_default(&file));
        write(vec![("playerPermissionsLevel".into(), Tag::Int(1))]);
        assert!(!visitor_by_default(&file));
        let mut look_alike = vec![3u8, 22, 0];
        look_alike.extend(b"playerPermissionsLevel");
        look_alike.extend([0, 0, 0, 0]);
        write(vec![("note".into(), Tag::ByteArray(look_alike.iter().map(|b| *b as i8).collect())), ("playerPermissionsLevel".into(), Tag::Int(1))]);
        assert!(!visitor_by_default(&file), "the bytes of a tag inside another tag are not the tag");
        write(vec![("inner".into(), Tag::Compound(vec![("playerPermissionsLevel".into(), Tag::Int(0))]))]);
        assert!(!visitor_by_default(&file), "only the top-level tag counts");
        fs::write(&file, [1, 2, 3]).unwrap();
        assert!(!visitor_by_default(&file));
    }

    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
        let mut all = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                all.extend(snapshot(&path));
            } else {
                all.push((path.clone(), fs::read(&path).unwrap(), fs::metadata(&path).unwrap().modified().unwrap()));
            }
        }
        all.sort();
        all
    }

    fn not_running(_: &Path) -> Result<bool> {
        Ok(false)
    }

    #[test]
    fn imports_from_a_path_with_spaces_and_arabic() {
        let dir = TempDir::new();
        let (home, source) = (dir.0.join("home"), dir.0.join("mine server").join("خادم"));
        fake_server(&source, "Mountainvalley", 19132, Some(2));
        let mut config = Config::default();
        let report = import_with(&home, &mut config, &source, None, Some("ab-example.tun.ply.gg:40123"), &not_running).unwrap();
        let world = &report.world;
        assert_eq!((world.name.as_str(), world.version.as_str(), world.port, world.port_v6), ("Mountainvalley", "1.26.70.3", 19132, 19133));
        assert_eq!(world.tunnel.as_deref(), Some("ab-example.tun.ply.gg:40123"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let wdir = home.join("worlds").join(&world.id);
        assert_eq!(fs::read(wdir.join("server.properties")).unwrap(), fs::read(source.join("server.properties")).unwrap());
        assert_eq!(fs::read(wdir.join("permissions.json")).unwrap(), fs::read(source.join("permissions.json")).unwrap());
        assert_eq!(fs::read_to_string(wdir.join("worlds/Mountainvalley/db/000005.ldb")).unwrap(), "chunks");
        assert_eq!(crate::win::fs::link_count(&wdir.join("bedrock_server.exe")).unwrap(), 2);
        let version = home.join("versions/1.26.70.3");
        assert!(version.join("bedrock_server.exe").exists());
        for private in ["worlds", "server.properties", "permissions.json", "world_backups", "server.properties.bak"] {
            assert!(!version.join(private).exists(), "{private} must not be in the version folder");
        }
        assert!(!wdir.join("world_backups").exists() && !wdir.join("server.properties.bak").exists());
        assert_eq!(Config::load(&home).unwrap().worlds, vec![world.clone()]);
    }

    #[test]
    fn source_is_never_written() {
        let dir = TempDir::new();
        let source = dir.0.join("src");
        fake_server(&source, "W", 19132, None);
        let before = snapshot(&source);
        import_with(&dir.0.join("home"), &mut Config::default(), &source, Some("Mine"), None, &not_running).unwrap();
        assert_eq!(snapshot(&source), before);
    }

    #[test]
    fn second_import_of_the_same_version_reuses_the_version_folder() {
        let dir = TempDir::new();
        let (home, a, b) = (dir.0.join("home"), dir.0.join("a"), dir.0.join("b"));
        fake_server(&a, "A", 19132, None);
        fake_server(&b, "B", 19140, None);
        let mut config = Config::default();
        import_with(&home, &mut config, &a, None, None, &not_running).unwrap();
        let marker = home.join("versions/1.26.70.3/marker");
        fs::write(&marker, "first").unwrap();
        let second = import_with(&home, &mut config, &b, None, None, &not_running).unwrap();
        assert_eq!(fs::read_to_string(marker).unwrap(), "first");
        assert_eq!(second.world.name, "B");
        assert_eq!(config.worlds.len(), 2);
        assert_ne!(config.worlds[0].id, config.worlds[1].id);
    }

    #[test]
    fn a_second_server_keeps_its_own_packs() {
        let dir = TempDir::new();
        let (home, a, b) = (dir.0.join("home"), dir.0.join("a"), dir.0.join("b"));
        fake_server(&a, "A", 19132, None);
        fake_server(&b, "B", 19140, None);
        fs::create_dir_all(b.join("behavior_packs/MyAddon")).unwrap();
        fs::write(b.join("behavior_packs/MyAddon/manifest.json"), "addon").unwrap();
        fs::write(b.join("behavior_packs/vanilla/manifest.json"), "changed by B").unwrap();
        let mut config = Config::default();
        import_with(&home, &mut config, &a, None, None, &not_running).unwrap();
        let second = import_with(&home, &mut config, &b, None, None, &not_running).unwrap();
        let wdir = home.join("worlds").join(&second.world.id);
        assert_eq!(fs::read_to_string(wdir.join("behavior_packs/MyAddon/manifest.json")).unwrap(), "addon", "B's add-on is in B's world");
        assert_eq!(fs::read_to_string(wdir.join("behavior_packs/vanilla/manifest.json")).unwrap(), "changed by B");
        let version = home.join("versions/1.26.70.3");
        assert_eq!(fs::read_to_string(version.join("behavior_packs/vanilla/manifest.json")).unwrap(), "{}", "the version folder is not changed");
        assert!(!version.join("behavior_packs/MyAddon").exists());
        let first = home.join("worlds").join(&config.worlds[0].id);
        assert_eq!(crate::win::fs::link_count(&first.join("behavior_packs/vanilla/manifest.json")).unwrap(), 2, "identical packs stay shared");
    }

    #[test]
    fn failed_copy_leaves_no_half_world() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new();
        let (home, source) = (dir.0.join("home"), dir.0.join("src"));
        fake_server(&source, "W", 19132, None);
        let _locked = fs::OpenOptions::new().read(true).share_mode(0).open(source.join("worlds/W/level.dat")).unwrap();
        let mut config = Config::default();
        assert!(import_with(&home, &mut config, &source, None, None, &not_running).is_err());
        let worlds: Vec<_> = fs::read_dir(home.join("worlds")).map(|d| d.collect()).unwrap_or_default();
        assert!(worlds.is_empty(), "{worlds:?}");
        assert!(config.worlds.is_empty());
        assert!(!home.join("config.json").exists());
    }

    #[test]
    fn running_source_is_refused() {
        let dir = TempDir::new();
        let source = dir.0.join("src");
        fake_server(&source, "W", 19132, None);
        let running = |exe: &Path| Ok(exe.ends_with("bedrock_server.exe"));
        let error = import_with(&dir.0.join("home"), &mut Config::default(), &source, None, None, &running).unwrap_err();
        assert!(error.to_string().contains("Stop the server"), "{error}");
        assert!(!dir.0.join("home").exists());
    }

    #[test]
    fn reports_visitor_default_permission() {
        let dir = TempDir::new();
        let source = dir.0.join("src");
        fake_server(&source, "W", 19132, Some(0));
        let report = import_with(&dir.0.join("home"), &mut Config::default(), &source, None, None, &not_running).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains("Visitor") && w.contains("permissions.json")), "{:?}", report.warnings);
    }

    #[test]
    fn port_clash_is_a_warning() {
        let dir = TempDir::new();
        let (home, a, b) = (dir.0.join("home"), dir.0.join("a"), dir.0.join("b"));
        fake_server(&a, "A", 19132, None);
        fake_server(&b, "B", 19132, None);
        let mut config = Config::default();
        import_with(&home, &mut config, &a, None, None, &not_running).unwrap();
        let report = import_with(&home, &mut config, &b, None, None, &not_running).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains("19132")), "{:?}", report.warnings);
    }

    #[test]
    fn a_running_program_is_seen_and_a_copy_is_not() {
        let me = std::env::current_exe().unwrap();
        assert!(crate::win::proc::running_exe_paths(&me.file_name().unwrap().to_string_lossy()).unwrap().iter().any(|(_, p)| p == &me));
        assert!(!is_running(&std::env::temp_dir().join("nowhere").join(EXE)).unwrap());
    }

    #[test]
    fn a_folder_without_a_server_is_refused() {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        assert!(import_with(&dir.0.join("home"), &mut Config::default(), &dir.0, None, None, &not_running).is_err());
    }
}
