//! The Browse page: searches Bedrock add-ons, maps and texture packs on CurseForge through its
//! official API, and installs what the person picks. A map becomes a new world; packs go into
//! the library. The person's own API key is kept encrypted for this Windows user.

use super::worlds::installed_versions;
use super::*;
use crate::win::http::WinHttp;
use std::path::PathBuf;

const API: &str = "https://api.curseforge.com/v1";
/// CurseForge's id for Minecraft Bedrock.
const GAME: u64 = 78022;
const PAGE_SIZE: u32 = 20;
const MAX_FILE: u64 = 700 * 1024 * 1024;
const MAX_ICON: u64 = 3 * 1024 * 1024;

fn key_file(home: &Path) -> PathBuf {
    home.join("curseforge.key")
}

/// Files and pictures come only from CurseForge's own servers, over https.
fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.contains(['@', ':']) && host.ends_with(".forgecdn.net")
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether a CurseForge class (its top-level category) is the kind the page asks for.
fn is_kind(kind: &str, class: &str) -> bool {
    let class = class.to_ascii_lowercase().replace(['-', ' '], "");
    match kind {
        "maps" => class.contains("map") || class.contains("world"),
        "addons" => class.contains("addon"),
        "textures" => class.contains("texture") || class.contains("resource"),
        _ => false,
    }
}

fn number(json: &Json, key: &str) -> u64 {
    json.get(key).map(|v| v.to_string()).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn text(json: &Json, key: &str) -> String {
    json.get(key).and_then(Json::str).unwrap_or_default().to_string()
}

fn items(json: &Json) -> Vec<Json> {
    match json.get("data") {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn icon(home: &Path, item: &Json) -> Option<String> {
    let url = item.get("logo")?.get("thumbnailUrl")?.str()?.to_string();
    let ext = url.rsplit('.').next()?.to_ascii_lowercase();
    if !["png", "jpg", "jpeg", "gif"].contains(&ext.as_str()) || !allowed(&url) {
        return None;
    }
    let dir = home.join("cache").join("store");
    let file = dir.join(format!("{}.{ext}", number(item, "id")));
    if !file.is_file() {
        std::fs::create_dir_all(&dir).ok()?;
        let part = file.with_extension("part");
        WinHttp::new().ok()?.download_file(&url, &part, MAX_ICON, &allowed, &|_, _| {}).ok()?;
        std::fs::rename(&part, &file).ok()?;
    }
    Some(file.to_string_lossy().into_owned())
}

/// A name a world may have, made from a CurseForge title.
fn world_title(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let name: String = plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(28).collect();
    let name = name.trim().to_string();
    if crate::server::names::check_world_name(&name).is_ok() { name } else { "Downloaded world".into() }
}

impl Inner {
    fn store_key(&self) -> Option<String> {
        let sealed = std::fs::read(key_file(&self.home)).ok()?;
        String::from_utf8(crate::win::protect::unprotect(&sealed).ok()?).ok()
    }

    fn store_get(&self, key: &str, path: &str) -> Result<Json> {
        let mut request = crate::net::Request::new("GET", format!("{API}{path}")).header("x-api-key", key).header("Accept", "application/json");
        request.timeout_ms = 20_000;
        let response = self.http.send(&request)?;
        match response.status {
            200..=299 => Json::parse(&String::from_utf8_lossy(&response.body)).map_err(|_| Error::Protocol("CurseForge answered something unreadable".into())),
            401 | 403 => Err(Error::Invalid("CurseForge did not accept the key. Check it, or paste it again.".into())),
            429 => Err(Error::Invalid("CurseForge says too many requests. Try again in a minute.".into())),
            status => Err(Error::Invalid(format!("CurseForge answered with error {status}. Try again later."))),
        }
    }

    pub(super) fn store_set_key(&self, key: Option<&str>) -> Result<Reply> {
        let file = key_file(&self.home);
        let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
            if file.exists() {
                std::fs::remove_file(&file).map_err(|e| Error::io("removing the key", &e))?;
            }
            return Ok(Reply::done("The key is removed."));
        };
        if !key.is_ascii() || key.chars().any(|c| c.is_control() || c == ' ') {
            return Err(Error::Invalid("That does not look like a CurseForge key. Copy it again.".into()));
        }
        // Asked first, so a wrong key is never saved.
        self.store_get(key, &format!("/games/{GAME}"))?;
        std::fs::write(&file, crate::win::protect::protect(key.as_bytes())?).map_err(|e| Error::io("saving the key", &e))?;
        Ok(Reply::done("The key works and is saved."))
    }

    pub(super) fn store_search(&self, kind: &str, query: &str, page: u32) -> Result<Reply> {
        let Some(key) = self.store_key() else {
            return Ok(Reply::done("No key yet.").with(obj(vec![("configured", Json::Bool(false))])));
        };
        let classes = self.store_get(&key, &format!("/categories?gameId={GAME}&classesOnly=true"))?;
        let class = items(&classes).iter().find(|c| is_kind(kind, &text(c, "name"))).map(|c| number(c, "id")).ok_or_else(|| Error::Protocol(format!("CurseForge has no section for {kind}")))?;
        let index = page.min(400) * PAGE_SIZE;
        let found = self.store_get(&key, &format!("/mods/search?gameId={GAME}&classId={class}&searchFilter={}&sortField=2&sortOrder=desc&pageSize={PAGE_SIZE}&index={index}", encode(query.trim())))?;
        let found = items(&found);
        let home = &self.home;
        let icons: Vec<Option<String>> = std::thread::scope(|scope| {
            let jobs: Vec<_> = found.iter().map(|item| scope.spawn(move || icon(home, item))).collect();
            jobs.into_iter().map(|job| job.join().unwrap_or(None)).collect()
        });
        let rows = found
            .iter()
            .zip(icons)
            .map(|(item, icon)| {
                obj(vec![
                    ("id", s(number(item, "id").to_string())),
                    ("name", s(text(item, "name"))),
                    ("summary", s(text(item, "summary"))),
                    ("downloads", s(number(item, "downloadCount").to_string())),
                    ("icon", icon.map_or(Json::Null, s)),
                ])
            })
            .collect();
        Ok(Reply::done("Results").with(obj(vec![("configured", Json::Bool(true)), ("items", Json::Arr(rows))])))
    }

    pub(super) fn store_install(&self, kind: &str, id: &str) -> Result<Reply> {
        let key = self.store_key().ok_or_else(|| Error::Invalid("Add your CurseForge key first.".into()))?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Invalid("That is not a CurseForge project.".into()));
        }
        let project = self.store_get(&key, &format!("/mods/{id}"))?;
        let project = project.get("data").cloned().unwrap_or(Json::Null);
        let title = text(&project, "name");
        let page = project.get("links").map(|l| text(l, "websiteUrl")).filter(|u| u.starts_with("https://www.curseforge.com/"));
        let files = self.store_get(&key, &format!("/mods/{id}/files?pageSize=30"))?;
        let mut files = items(&files);
        files.sort_by_key(|f| std::cmp::Reverse(text(f, "fileDate")));
        let Some((url, file_name)) = files.iter().find_map(|f| Some((f.get("downloadUrl")?.str()?.to_string(), text(f, "fileName")))) else {
            let reply = Reply::done(format!("The maker of {title} only allows downloading it from their page. It opens in your browser: download the file, then add it here."));
            return Ok(match page {
                Some(page) => reply.with(obj(vec![("open", s(page))])),
                None => reply,
            });
        };
        let version = installed_versions(&self.home).into_iter().next();
        if kind == "maps" && version.is_none() {
            return Err(Error::Invalid("Download a server version first (Settings > Server versions).".into()));
        }
        let scratch = self.home.join("downloads").join(format!("store-{}", lock(&self.config).new_id()));
        std::fs::create_dir_all(&scratch).map_err(|e| Error::io("creating the downloads folder", &e))?;
        let result = (|| {
            let file = scratch.join("download.zip");
            crate::log::line(LOG, &format!("Downloading {file_name} from CurseForge."));
            WinHttp::new()?.download_file(&url.replace(' ', "%20"), &file, MAX_FILE, &allowed, &|_, _| {})?;
            if kind != "maps" {
                let added = crate::server::packs::add(&self.home, &file)?;
                let names: Vec<String> = added.iter().map(|p| p.name.clone()).collect();
                return Ok(Reply::done(format!("{} is in your library. Open Mods or Resource Packs and press Add to world.", names.join(", "))));
            }
            let mut archive = crate::zip::Zip::open(&file)?;
            let has_level = archive.entries.iter().any(|e| e.name == "level.dat" || e.name == format!("{}level.dat", archive.common_folder()));
            let mut world = file.clone();
            if !has_level {
                let inner = archive.entries.iter().find(|e| {
                    let name = e.name.to_ascii_lowercase();
                    name.ends_with(".mcworld") || name.ends_with(".mctemplate")
                });
                let inner = inner.cloned().ok_or_else(|| Error::Invalid(format!("{title} has no Bedrock world inside.")))?;
                world = scratch.join("inner.zip");
                let data = archive.read(&inner)?;
                std::fs::write(&world, data).map_err(|e| Error::io("unpacking the world", &e))?;
            }
            drop(archive);
            self.import_world(&world.to_string_lossy(), Some(&world_title(&title)), version.as_deref().unwrap_or_default())
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        result
    }
}
