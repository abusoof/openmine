//! Where a version's files and a world's files live, and how a world shares a version's files.

use crate::error::{Error, Result};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Mojang's files that no world writes: one copy on disk, a hard link in each world.
pub const SHARED: [&str; 9] = [
    "bedrock_server.exe",
    "behavior_packs",
    "resource_packs",
    "definitions",
    "data",
    "bedrock_server_how_to.html",
    "release-notes.txt",
    "profanity_filter.wlist",
    "packetlimitconfig.json",
];

const SIGNATURE: [u8; 8] = [0xBD, 0x04, 0xEF, 0xFE, 0x00, 0x00, 0x01, 0x00];
const PART: usize = 1 << 20;

/// The file version of a Windows program, from its VS_FIXEDFILEINFO, e.g. `1.26.70.3`.
pub fn exe_version(exe: &Path) -> Result<String> {
    let mut file = std::fs::File::open(exe).map_err(|e| Error::io("opening bedrock_server.exe", &e))?;
    // Each read keeps the last 15 bytes of the one before, so a header across two parts is found.
    let mut window = Vec::with_capacity(PART + 16);
    let mut part = vec![0u8; PART];
    loop {
        let read = file.read(&mut part).map_err(|e| Error::io("reading bedrock_server.exe", &e))?;
        if read == 0 {
            return Err(Error::Invalid(format!("{} has no version number. Is it bedrock_server.exe?", exe.display())));
        }
        window.extend_from_slice(&part[..read]);
        if let Some(at) = window.windows(16).position(|w| w[..8] == SIGNATURE) {
            let word = |i: usize| u32::from_le_bytes(window[at + i..at + i + 4].try_into().expect("4 bytes"));
            let (high, low) = (word(8), word(12));
            return Ok(format!("{}.{}.{}.{}", high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF));
        }
        let keep = window.len().saturating_sub(15);
        window.drain(..keep);
    }
}

pub fn version_dir(home: &Path, version: &str) -> PathBuf {
    home.join("versions").join(version)
}

pub fn world_dir(home: &Path, id: &str) -> PathBuf {
    home.join("worlds").join(id)
}

/// Fills a world folder from a version folder: hard links for `SHARED`, copies for the rest.
/// Files the world already has stay as they are.
pub fn link_world(version: &Path, world: &Path) -> Result<()> {
    std::fs::create_dir_all(world).map_err(|e| Error::io("creating the world folder", &e))?;
    for entry in read_dir(version)? {
        let name = entry.file_name();
        let shared = SHARED.iter().any(|s| name.eq_ignore_ascii_case(s));
        place(&entry.path(), &world.join(&name), shared)?;
    }
    Ok(())
}

pub(crate) fn read_dir(dir: &Path) -> Result<Vec<std::fs::DirEntry>> {
    let entries = std::fs::read_dir(dir).map_err(|e| Error::io("reading a folder", &e))?;
    entries.collect::<std::io::Result<Vec<_>>>().map_err(|e| Error::io("reading a folder", &e))
}

fn place(from: &Path, to: &Path, link: bool) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| Error::io("creating a folder", &e))?;
        for entry in read_dir(from)? {
            place(&entry.path(), &to.join(entry.file_name()), link)?;
        }
        return Ok(());
    }
    if to.exists() {
        return Ok(());
    }
    if link { hard_link_or_copy(from, to) } else { copy(from, to) }
}

/// A hard link where the disk allows one (NTFS, same volume), else a copy.
pub fn hard_link_or_copy(from: &Path, to: &Path) -> Result<()> {
    crate::win::fs::hard_link(from, to).or_else(|_| copy(from, to))
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to).map(drop).map_err(|e| Error::io("copying a file", &e))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::auth::fake::TempDir;
    use std::fs;

    /// A file that carries a version resource for `version` (four numbers).
    pub fn fake_exe(version: [u16; 4], at: usize) -> Vec<u8> {
        let mut bytes = vec![0x90u8; at + 64];
        let fixed = [
            0xFEEF_04BDu32,
            0x0001_0000,
            (u32::from(version[0]) << 16) | u32::from(version[1]),
            (u32::from(version[2]) << 16) | u32::from(version[3]),
        ];
        for (i, word) in fixed.iter().enumerate() {
            bytes[at + i * 4..at + i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }

    /// A small version folder, as Mojang ships it.
    pub fn fake_version(dir: &Path) {
        fs::create_dir_all(dir.join("behavior_packs/vanilla")).unwrap();
        fs::create_dir_all(dir.join("config/default")).unwrap();
        fs::write(dir.join("bedrock_server.exe"), fake_exe([1, 26, 70, 3], 100)).unwrap();
        fs::write(dir.join("behavior_packs/vanilla/manifest.json"), "{}").unwrap();
        fs::write(dir.join("config/default/permissions.json"), "{}").unwrap();
        fs::write(dir.join("allowlist.json"), "[]").unwrap();
        fs::write(dir.join("release-notes.txt"), "notes").unwrap();
    }

    #[test]
    fn reads_the_version_of_a_pe_file() {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        let exe = dir.0.join("bedrock_server.exe");
        // A wrong signature first, then the real one across the 1 MiB boundary.
        let mut bytes = fake_exe([1, 26, 70, 3], (1 << 20) - 6);
        bytes[10..14].copy_from_slice(&0xFEEF_04BDu32.to_le_bytes());
        fs::write(&exe, bytes).unwrap();
        assert_eq!(exe_version(&exe).unwrap(), "1.26.70.3");
    }

    /// Reads a real server's version: `OC24_EXE=<path to bedrock_server.exe>`. Only reads the file.
    #[test]
    #[ignore = "needs a real bedrock_server.exe"]
    fn reads_a_real_server_version() {
        let exe = std::env::var("OC24_EXE").expect("set OC24_EXE");
        println!("version {}", exe_version(Path::new(&exe)).unwrap());
    }

    #[test]
    fn file_without_version_is_an_error() {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        fs::write(dir.0.join("x.exe"), vec![0u8; 5000]).unwrap();
        assert!(exe_version(&dir.0.join("x.exe")).is_err());
        assert!(exe_version(&dir.0.join("missing.exe")).is_err());
    }

    #[test]
    fn shared_files_are_hard_links_and_the_rest_are_copies() {
        let dir = TempDir::new();
        let (version, world) = (dir.0.join("versions/1.26.70.3"), dir.0.join("worlds/a1"));
        fake_version(&version);
        link_world(&version, &world).unwrap();
        assert_eq!(crate::win::fs::link_count(&world.join("bedrock_server.exe")).unwrap(), 2);
        assert_eq!(crate::win::fs::link_count(&world.join("behavior_packs/vanilla/manifest.json")).unwrap(), 2);
        assert_eq!(crate::win::fs::link_count(&world.join("release-notes.txt")).unwrap(), 2);
        assert_eq!(crate::win::fs::link_count(&world.join("allowlist.json")).unwrap(), 1);
        assert_eq!(crate::win::fs::link_count(&world.join("config/default/permissions.json")).unwrap(), 1);
        fs::write(world.join("allowlist.json"), "[1]").unwrap();
        assert_eq!(fs::read_to_string(version.join("allowlist.json")).unwrap(), "[]");
        assert_eq!(version_dir(&dir.0, "1.26.70.3"), version);
        assert_eq!(world_dir(&dir.0, "a1"), world);
    }

    #[test]
    fn link_world_twice_is_harmless() {
        let dir = TempDir::new();
        let (version, world) = (dir.0.join("v"), dir.0.join("w"));
        fake_version(&version);
        link_world(&version, &world).unwrap();
        fs::write(world.join("allowlist.json"), "[1]").unwrap();
        link_world(&version, &world).unwrap();
        assert_eq!(fs::read_to_string(world.join("allowlist.json")).unwrap(), "[1]", "a world's own file is never replaced");
        assert_eq!(crate::win::fs::link_count(&world.join("bedrock_server.exe")).unwrap(), 2);
    }
}
