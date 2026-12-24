//! The Browse page: searches Bedrock add-ons, maps and texture packs on CurseForge through its
//! official API, and installs what the person picks. A map becomes a new world; packs go into
//! the library. The person's own API key is kept encrypted for this Windows user.

use super::worlds::installed_versions;
use super::*;
use crate::win::http::WinHttp;
use std::path::PathBuf;
use std::sync::OnceLock;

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

/// CurseForge's numbers for the sections of the browser. 0 where it has no such section.
#[derive(Clone, Copy, Debug, Default)]
struct Shelves {
    mods: u64,
    maps: u64,
    textures: u64,
    /// The category of texture packs that are shaders.
    shaders: u64,
    /// The category of add-ons that are texture packs all the same.
    painted_mods: u64,
}

/// Asked once: they never change while the engine runs.
static SHELVES: OnceLock<Shelves> = OnceLock::new();

impl Shelves {
    fn of(found: &[Json]) -> Shelves {
        let words = |c: &Json| text(c, "name").to_ascii_lowercase().replace(['-', ' '], "");
        let class = |word: &str| found.iter().find(|c| c.get("isClass").and_then(Json::bool) == Some(true) && words(c).contains(word)).map_or(0, |c| number(c, "id"));
        let (mods, textures) = (class("addon"), class("texture"));
        let category = |class: u64, word: &str| found.iter().find(|c| class != 0 && number(c, "classId") == class && number(c, "id") != class && words(c).contains(word)).map_or(0, |c| number(c, "id"));
        Shelves { mods, maps: class("map"), textures, shaders: category(textures, "shader"), painted_mods: category(mods, "texture") }
    }

    /// Whether the maker files the project as a shader. Many add that category to any pack, so
    /// it counts as the main one, or together with a name that says so.
    fn is_shader(&self, item: &Json) -> bool {
        const WORDS: [&str; 6] = ["shader", "visual", "vibrant", "lighting", "bright", "night vision"];
        let name = text(item, "name").to_lowercase();
        let too = matches!(item.get("categories"), Some(Json::Arr(list)) if list.iter().any(|c| number(c, "id") == self.shaders));
        self.shaders != 0 && (number(item, "primaryCategoryId") == self.shaders || (too && WORDS.iter().any(|w| name.contains(w))))
    }

    /// Whether the maker offers the project as a texture pack, wherever it is filed.
    fn is_texture(&self, item: &Json) -> bool {
        number(item, "classId") == self.textures || (self.painted_mods != 0 && number(item, "primaryCategoryId") == self.painted_mods)
    }
}

/// CurseForge's sort numbers for the page's sort names. Popular is the default.
fn sort_field(sort: &str) -> u8 {
    match sort {
        "downloads" => 6,
        "newest" => 11,
        "updated" => 3,
        _ => 2,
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

    fn shelves(&self, key: &str) -> Result<Shelves> {
        if let Some(known) = SHELVES.get() {
            return Ok(*known);
        }
        let found = Shelves::of(&items(&self.store_get(key, &format!("/categories?gameId={GAME}"))?));
        if found.mods == 0 || found.textures == 0 {
            return Err(Error::Protocol("CurseForge has no sections for Bedrock".into()));
        }
        Ok(*SHELVES.get_or_init(|| found))
    }

    /// One page of one section: `mod`, `texture`, `shader` or `map`. What a download really is
    /// shows only once it is here, so these are the makers' own words.
    pub(super) fn store_search(&self, section: &str, query: &str, page: u32, sort: &str) -> Result<Reply> {
        let Some(key) = self.store_key() else {
            return Ok(Reply::done("No key yet.").with(obj(vec![("configured", Json::Bool(false))])));
        };
        let shelves = self.shelves(&key)?;
        let (class, category) = match section {
            "map" => (shelves.maps, 0),
            "texture" => (shelves.textures, 0),
            "shader" => (shelves.textures, shelves.shaders),
            _ => (shelves.mods, 0),
        };
        let index = page.min(400) * PAGE_SIZE;
        let mut path = format!("/mods/search?gameId={GAME}&classId={class}&searchFilter={}&sortField={}&sortOrder=desc&pageSize={PAGE_SIZE}&index={index}", encode(query.trim()), sort_field(sort));
        if category != 0 {
            path.push_str(&format!("&categoryId={category}"));
        }
        let mut found = items(&self.store_get(&key, &path)?);
        let more = found.len() == PAGE_SIZE as usize;
        // Each project stands in one section.
        if class == shelves.textures {
            found.retain(|item| shelves.is_shader(item) == (section == "shader"));
        }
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
                    ("author", s(item.get("authors").and_then(|a| a.at(0)).map(|a| text(a, "name")).unwrap_or_default())),
                    ("updated", s(text(item, "dateModified").chars().take(10).collect::<String>())),
                    ("icon", icon.map_or(Json::Null, s)),
                    ("tag", s(if class == shelves.mods && shelves.is_texture(item) { "texture" } else { "" })),
                ])
            })
            .collect();
        Ok(Reply::done("Results").with(obj(vec![("configured", Json::Bool(true)), ("items", Json::Arr(rows)), ("more", Json::Bool(more))])))
    }

    pub(super) fn store_install(&self, kind: &str, id: &str, world: &str) -> Result<Reply> {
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
        if kind != "maps" && world.is_empty() {
            return Err(Error::Invalid("Choose the world to add it to.".into()));
        }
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
                let runner = self.runner(world)?;
                let texture = self.shelves(&key)?.is_texture(&project);
                return self.install_mod(world, &runner, super::mods::Source::File { path: &file, texture }, Some(&title));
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
