//! The saved login: one file, encrypted for this Windows user.

use crate::codec::{b64, unb64};
use crate::error::{Error, Result};
use crate::json::{Json, obj, s};
use crate::win::protect::{protect, unprotect};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

const FILE: &str = "login.dat";

#[derive(Clone)]
pub struct SavedLogin {
    pub device_id: String,
    pub device_key: Vec<u8>,
    pub refresh_token: String,
}

impl SavedLogin {
    /// `None` when nobody has signed in yet.
    pub fn load(dir: &Path) -> Result<Option<SavedLogin>> {
        let sealed = match fs::read(dir.join(FILE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io("reading the saved login", &e)),
        };
        let plain = String::from_utf8(unprotect(&sealed)?).map_err(|_| Error::Protocol("the saved login is damaged".into()))?;
        let json = Json::parse(&plain)?;
        Ok(Some(SavedLogin {
            device_id: json.need_str(&["device_id"])?.to_string(),
            device_key: unb64(json.need_str(&["device_key"])?)?,
            refresh_token: json.need_str(&["refresh_token"])?.to_string(),
        }))
    }

    /// Writes a new file and then swaps it in, so a power cut never leaves half a login.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let plain = obj(vec![
            ("device_id", s(&self.device_id)),
            ("device_key", s(b64(&self.device_key))),
            ("refresh_token", s(&self.refresh_token)),
        ]);
        let sealed = protect(plain.to_string().as_bytes())?;
        let temporary = dir.join("login.tmp");
        let write = || {
            fs::create_dir_all(dir)?;
            let mut file = fs::File::create(&temporary)?;
            file.write_all(&sealed)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, dir.join(FILE))
        };
        write().map_err(|e| Error::io("saving the login", &e))
    }
}
