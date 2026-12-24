//! What was read inside the files of the packs, kept in `cache\packs.json`.
//!
//! Windows' virus scanner goes through a file again when it is opened after an update of its
//! rules, about twice a day, and takes a second or more for a big one. Measured 2026-12-24: 46
//! seconds to open the Mods page once, for the 35 block files of one mod. So a file is opened
//! once, and again only after it changed, which its folder's list tells.

use crate::error::{Error, Result};
use crate::json::Json;
use crate::server::layout::read_dir;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most notes kept, about four for each pack. The ones that were not asked for longest go.
const MOST: usize = 800;

/// One file, as the list of its folder tells it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Listed {
    /// Its path from the folder that was asked for, with `/`.
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// When it was last written, as Windows counts.
    pub time: u64,
}

impl Listed {
    pub fn new(name: String, entry: &std::fs::DirEntry) -> Result<Listed> {
        let about = entry.metadata().map_err(|e| Error::io("reading a folder", &e))?;
        Ok(Listed { name, path: entry.path(), size: about.len(), time: about.last_write_time() })
    }
}

/// Every file under `folder`, by name. No file is opened.
pub fn listed(folder: &Path) -> Result<Vec<Listed>> {
    let mut found = Vec::new();
    let mut open = vec![(folder.to_path_buf(), String::new())];
    while let Some((dir, above)) = open.pop() {
        for entry in read_dir(&dir)? {
            let name = format!("{above}{}", entry.file_name().to_string_lossy());
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open.push((entry.path(), format!("{name}/")));
            } else {
                found.push(Listed::new(name, &entry)?);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Changes with the name, the size or the time of any of these files.
pub fn mark(files: &[Listed]) -> String {
    // FNV-1a: it only has to tell the states of the same files apart.
    let mut mark: u64 = 0xcbf2_9ce4_8422_2325;
    for file in files {
        for byte in file.name.bytes().chain([0]).chain(file.size.to_le_bytes()).chain(file.time.to_le_bytes()) {
            mark = (mark ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{mark:016x}")
}

struct Notes {
    file: Option<PathBuf>,
    /// `(what was asked about which files, the answer)`, the ones asked for last at the end.
    all: Vec<(String, Json)>,
    changed: bool,
}

static NOTES: Mutex<Notes> = Mutex::new(Notes { file: None, all: Vec::new(), changed: false });

fn notes() -> MutexGuard<'static, Notes> {
    NOTES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Goes on with the notes in `file`, and keeps the new ones there.
pub fn keep_in(file: PathBuf) {
    let saved = std::fs::read_to_string(&file).ok().and_then(|text| Json::parse(&text).ok());
    let all = if let Some(Json::Obj(all)) = saved { all } else { Vec::new() };
    *notes() = Notes { file: Some(file), all, changed: false };
}

/// Writes the notes down when there are new ones.
pub fn save() {
    // One at a time: requests come from several pages at once, and all write the same file.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let (file, text) = {
        let mut notes = notes();
        let Some(file) = notes.file.clone().filter(|_| notes.changed) else { return };
        notes.changed = false;
        (file, Json::Obj(notes.all.clone()).to_string())
    };
    if let Err(e) = crate::app::config::write_atomic(&file, text.as_bytes()) {
        crate::log::line("MANAGER", &format!("What is inside the packs could not be noted: {e}"));
    }
}

/// The answer to `what` about these files of `pack`: from the notes while the files stay the
/// same, else from `read`, which also tells whether it could read all of them.
pub fn recall(what: &str, pack: &str, files: &[Listed], read: impl FnOnce() -> (Json, bool)) -> Json {
    let key = format!("{what} {pack} {}", mark(files));
    {
        let mut notes = notes();
        if let Some(at) = notes.all.iter().position(|(known, _)| *known == key) {
            let note = notes.all.remove(at);
            notes.all.push(note.clone());
            return note.1;
        }
    }
    let (answer, whole) = read();
    if whole {
        let mut notes = notes();
        notes.all.retain(|(known, _)| *known != key);
        notes.all.push((key, answer.clone()));
        let extra = notes.all.len().saturating_sub(MOST);
        notes.all.drain(..extra);
        notes.changed = true;
    }
    answer
}
