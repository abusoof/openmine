//! Three BDS files of a world: `packetlimitconfig.json` (network limits), `profanity_filter.wlist`
//! (blocked words) and `config/default/permissions.json` (script modules). The first two are hard
//! links into the version folder, so each is written as a new file: temp, then rename.

use crate::codec::{b64, unb64};
use crate::error::{Error, Result};
use crate::json::{Json, n, s};
use std::path::Path;

pub const LIMITS_FILE: &str = "packetlimitconfig.json";
pub const WORDS_FILE: &str = "profanity_filter.wlist";
pub const MODULES_FILE: &str = "config/default/permissions.json";
pub const WORD_MAX: usize = 64;

/// The script modules the window lists, on or off.
pub const KNOWN_MODULES: [&str; 6] =
    ["@minecraft/server", "@minecraft/server-ui", "@minecraft/server-net", "@minecraft/server-admin", "@minecraft/server-gametest", "@minecraft/debug-utilities"];

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io("creating a folder", &e))?;
    }
    // write_atomic renames a new file over the old one: a hard link is replaced, not written through.
    crate::app::config::write_atomic(path, bytes)
}

/// The file as JSON; `None` when it does not exist.
fn read_json(path: &Path, file: &str) -> Result<Option<Json>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Json::parse(text.trim_start_matches('\u{feff}')).map(Some).map_err(|_| Error::Invalid(format!("{file} is damaged. Fix or delete it, then try again."))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Invalid(format!("{file} could not be read: {e}"))),
    }
}

fn field_mut<'a>(json: &'a mut Json, key: &str) -> Option<&'a mut Json> {
    match json {
        Json::Obj(fields) => fields.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// One limit group that has a drain rate and a bucket size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    /// "Group N", its place in the file.
    pub name: String,
    /// Packets per second, as the file writes it (it may be a fraction, like 0.0013).
    pub drain: String,
    pub bucket: u32,
}

fn params(group: &Json) -> Option<(String, u32)> {
    let params = group.get("algorithm")?.get("params")?;
    let drain = match params.get("drainRatePerSec")? {
        Json::Num(digits) => digits.clone(),
        _ => return None,
    };
    let bucket = params.get("maxBucketSize")?.i64().and_then(|b| u32::try_from(b).ok())?;
    Some((drain, bucket))
}

pub fn read_limits(world_dir: &Path) -> Result<Option<Vec<Limit>>> {
    let Some(json) = read_json(&world_dir.join(LIMITS_FILE), LIMITS_FILE)? else { return Ok(None) };
    let Some(Json::Arr(groups)) = json.get("limitGroups") else { return Ok(Some(Vec::new())) };
    let limits = groups.iter().enumerate().filter_map(|(i, g)| params(g).map(|(drain, bucket)| Limit { name: format!("Group {}", i + 1), drain, bucket })).collect();
    Ok(Some(limits))
}

/// New drain rates and bucket sizes for the groups `read_limits` lists, in its order.
pub fn write_limits(world_dir: &Path, limits: &[(String, u32)]) -> Result<()> {
    let path = world_dir.join(LIMITS_FILE);
    let mismatch = || Error::Invalid("The limits do not match the file. Open the tab again.".into());
    let mut json = read_json(&path, LIMITS_FILE)?.ok_or_else(mismatch)?;
    for (drain, bucket) in limits {
        if !drain.trim().parse::<f64>().is_ok_and(|d| d.is_finite() && d > 0.0) {
            return Err(Error::Invalid("A drain rate must be a number above 0.".into()));
        }
        if *bucket == 0 {
            return Err(Error::Invalid("A bucket size must be at least 1.".into()));
        }
    }
    let Some(Json::Arr(groups)) = field_mut(&mut json, "limitGroups") else { return Err(mismatch()) };
    let mut targets: Vec<&mut Json> = groups.iter_mut().filter(|g| params(g).is_some()).collect();
    if targets.len() != limits.len() {
        return Err(mismatch());
    }
    for (group, (drain, bucket)) in targets.iter_mut().zip(limits) {
        let params = field_mut(group, "algorithm").and_then(|a| field_mut(a, "params")).ok_or_else(mismatch)?;
        *field_mut(params, "drainRatePerSec").ok_or_else(mismatch)? = Json::Num(drain.trim().to_string());
        *field_mut(params, "maxBucketSize").ok_or_else(mismatch)? = n(bucket);
    }
    write_new(&path, json.to_string().as_bytes())
}

pub fn read_words(world_dir: &Path) -> Result<Vec<String>> {
    let raw = match std::fs::read(world_dir.join(WORDS_FILE)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::Invalid(format!("{WORDS_FILE} could not be read: {e}"))),
    };
    // BDS ships it as base64 of the text; a hand-written list is plain text.
    let decoded = std::str::from_utf8(&raw).ok().map(str::trim).filter(|t| !t.contains(char::is_whitespace)).and_then(|t| unb64(t).ok());
    let text = decoded.unwrap_or(raw);
    let text = text.strip_prefix(&BOM[..]).unwrap_or(&text);
    let text = String::from_utf8_lossy(text);
    Ok(text.lines().map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect())
}

/// Writes the list the way BDS ships it and returns it cleaned: trimmed, no empty ones, no repeats.
pub fn write_words(world_dir: &Path, words: &[String]) -> Result<Vec<String>> {
    let mut clean: Vec<String> = Vec::new();
    for word in words {
        let word = word.trim();
        if word.contains(['\r', '\n']) {
            return Err(Error::Invalid("Write one word at a time.".into()));
        }
        if word.chars().count() > WORD_MAX {
            return Err(Error::Invalid(format!("A word can have at most {WORD_MAX} characters.")));
        }
        if !word.is_empty() && !clean.iter().any(|w| w == word) {
            clean.push(word.to_string());
        }
    }
    let mut text = BOM.to_vec();
    text.extend(clean.join("\r\n").into_bytes());
    write_new(&world_dir.join(WORDS_FILE), b64(&text).as_bytes())?;
    Ok(clean)
}

/// The known modules, on or off, then any other module the file allows.
pub fn read_modules(world_dir: &Path) -> Result<Vec<(String, bool)>> {
    let json = read_json(&world_dir.join(MODULES_FILE), "config\\default\\permissions.json")?;
    let allowed: Vec<String> = match json.as_ref().and_then(|j| j.get("allowed_modules")) {
        Some(Json::Arr(names)) => names.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let mut modules: Vec<(String, bool)> = KNOWN_MODULES.iter().map(|m| ((*m).to_string(), allowed.iter().any(|a| a == m))).collect();
    modules.extend(allowed.iter().filter(|a| !KNOWN_MODULES.contains(&a.as_str())).map(|a| (a.clone(), true)));
    Ok(modules)
}

/// Makes `allowed` the allowed modules, keeping the rest of the file.
pub fn write_modules(world_dir: &Path, allowed: &[String]) -> Result<()> {
    for name in allowed {
        if name.trim().is_empty() || name.len() > 100 || name.chars().any(|c| c == '"' || c == '\\' || c.is_control() || c.is_whitespace()) {
            return Err(Error::Invalid(format!("\"{name}\" is not a script module name.")));
        }
    }
    let path = world_dir.join(MODULES_FILE);
    let mut json = read_json(&path, "config\\default\\permissions.json")?.unwrap_or(Json::Obj(Vec::new()));
    let list = Json::Arr(allowed.iter().map(|m| s(m.trim())).collect());
    match field_mut(&mut json, "allowed_modules") {
        Some(old) => *old = list,
        None => match &mut json {
            Json::Obj(fields) => fields.push(("allowed_modules".into(), list)),
            _ => return Err(Error::Invalid("config\\default\\permissions.json is damaged. Fix or delete it, then try again.".into())),
        },
    }
    write_new(&path, json.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::fake::TempDir;
    use std::fs;

    const LIMITS: &str = r#"{"limitGroups":[{"minecraftPacketIds":[193,4],"algorithm":{"name":"BucketPacketLimitAlgorithm","params":{"drainRatePerSec":0.0013,"maxBucketSize":1}}},{"minecraftPacketIds":[9],"algorithm":{"name":"Other","params":{"x":1}}},{"minecraftPacketIds":[356],"algorithm":{"name":"BucketPacketLimitAlgorithm","params":{"drainRatePerSec":1,"maxBucketSize":5}}}],"future":true}"#;

    /// The word list as BDS ships it: base64 of a UTF-8 BOM and words joined by CRLF.
    fn shipped_words(words: &[&str]) -> String {
        let mut text = vec![0xEF, 0xBB, 0xBF];
        text.extend(words.join("\r\n").into_bytes());
        b64(&text)
    }

    fn folder() -> TempDir {
        let dir = TempDir::new();
        fs::create_dir_all(dir.0.join("config/default")).unwrap();
        dir
    }

    #[test]
    fn a_shared_file_is_written_for_this_world_only() {
        let dir = TempDir::new();
        let version = dir.0.join("versions/1.26.70.3");
        crate::server::layout::tests::fake_version(&version);
        fs::write(version.join("packetlimitconfig.json"), LIMITS).unwrap();
        fs::write(version.join("profanity_filter.wlist"), shipped_words(&["one", "two"])).unwrap();
        let (a, b) = (dir.0.join("worlds/a1"), dir.0.join("worlds/b2"));
        crate::server::layout::link_world(&version, &a).unwrap();
        crate::server::layout::link_world(&version, &b).unwrap();
        write_words(&a, &["three".into()]).unwrap();
        write_limits(&a, &[("2".into(), 3), ("4".into(), 6)]).unwrap();
        assert_eq!(read_words(&a).unwrap(), ["three"]);
        for other in [&b, &version] {
            assert_eq!(read_words(other).unwrap(), ["one", "two"], "{}", other.display());
            assert_eq!(fs::read_to_string(other.join("packetlimitconfig.json")).unwrap(), LIMITS);
        }
    }

    #[test]
    fn limits_keep_the_rest_of_the_file() {
        let dir = folder();
        assert!(read_limits(&dir.0).unwrap().is_none(), "no file: no limits");
        fs::write(dir.0.join("packetlimitconfig.json"), LIMITS).unwrap();
        let limits = read_limits(&dir.0).unwrap().unwrap();
        assert_eq!(limits, [Limit { name: "Group 1".into(), drain: "0.0013".into(), bucket: 1 }, Limit { name: "Group 3".into(), drain: "1".into(), bucket: 5 }]);
        write_limits(&dir.0, &[("0.5".into(), 2), ("10".into(), 50)]).unwrap();
        let mut expected = Json::parse(LIMITS).unwrap();
        let Some(Json::Arr(groups)) = expected_groups(&mut expected) else { panic!() };
        set_params(&mut groups[0], "0.5", 2);
        set_params(&mut groups[2], "10", 50);
        assert_eq!(Json::parse(&fs::read_to_string(dir.0.join("packetlimitconfig.json")).unwrap()).unwrap(), expected);
        assert_eq!(write_limits(&dir.0, &[("1".into(), 1)]).unwrap_err().to_string(), "The limits do not match the file. Open the tab again.");
        assert_eq!(write_limits(&dir.0, &[("-1".into(), 1), ("1".into(), 1)]).unwrap_err().to_string(), "A drain rate must be a number above 0.");
        assert_eq!(write_limits(&dir.0, &[("1".into(), 0), ("1".into(), 1)]).unwrap_err().to_string(), "A bucket size must be at least 1.");
    }

    fn expected_groups(json: &mut Json) -> Option<&mut Json> {
        let Json::Obj(fields) = json else { return None };
        fields.iter_mut().find(|(k, _)| k == "limitGroups").map(|(_, v)| v)
    }

    fn set_params(group: &mut Json, drain: &str, bucket: u32) {
        let text = group.to_string().replacen(&params_of(group), &format!(r#""params":{{"drainRatePerSec":{drain},"maxBucketSize":{bucket}}}"#), 1);
        *group = Json::parse(&text).unwrap();
    }

    fn params_of(group: &Json) -> String {
        let params = group.get("algorithm").unwrap().get("params").unwrap();
        format!(r#""params":{params}"#)
    }

    #[test]
    fn words_are_cleaned() {
        let dir = folder();
        assert!(read_words(&dir.0).unwrap().is_empty());
        let written = write_words(&dir.0, &[" Bad ".into(), String::new(), "bad".into(), "Bad".into(), "  ".into(), "عيب".into()]).unwrap();
        assert_eq!(written, ["Bad", "bad", "عيب"], "trimmed, no empty ones, no exact repeats");
        let raw = fs::read_to_string(dir.0.join("profanity_filter.wlist")).unwrap();
        assert_eq!(raw, shipped_words(&["Bad", "bad", "عيب"]), "written the way BDS ships it");
        assert_eq!(read_words(&dir.0).unwrap(), written);
        assert_eq!(write_words(&dir.0, &["x".repeat(65)]).unwrap_err().to_string(), "A word can have at most 64 characters.");
        assert_eq!(write_words(&dir.0, &["a\nb".into()]).unwrap_err().to_string(), "Write one word at a time.");
        fs::write(dir.0.join("profanity_filter.wlist"), "plain\r\nwords\n").unwrap();
        assert_eq!(read_words(&dir.0).unwrap(), ["plain", "words"], "a plain list is read too");
    }

    #[test]
    fn modules_round_trip() {
        let dir = folder();
        fs::write(dir.0.join("config/default/permissions.json"), r#"{"allowed_modules":["@minecraft/common","@minecraft/server","@minecraft/server-ui"],"other":1}"#).unwrap();
        let modules = read_modules(&dir.0).unwrap();
        let on = |name: &str| modules.iter().find(|(m, _)| m == name).map(|(_, on)| *on);
        assert_eq!((on("@minecraft/server"), on("@minecraft/server-net"), on("@minecraft/common")), (Some(true), Some(false), Some(true)));
        assert_eq!(modules.len(), KNOWN_MODULES.len() + 1, "known ones, then the file's others");
        write_modules(&dir.0, &["@minecraft/server".into(), "@minecraft/server-net".into(), "@minecraft/common".into()]).unwrap();
        let json = Json::parse(&fs::read_to_string(dir.0.join("config/default/permissions.json")).unwrap()).unwrap();
        assert_eq!(json, Json::parse(r#"{"allowed_modules":["@minecraft/server","@minecraft/server-net","@minecraft/common"],"other":1}"#).unwrap());
        assert_eq!(write_modules(&dir.0, &["bad\"name".into()]).unwrap_err().to_string(), "\"bad\"name\" is not a script module name.");
        fs::remove_file(dir.0.join("config/default/permissions.json")).unwrap();
        assert!(read_modules(&dir.0).unwrap().iter().all(|(_, on)| !on));
    }
}
