//! Bedrock Dedicated Server versions from the internet: which exist, and installing one into
//! `versions/<version>`. Files come only from minecraft.net, as Mojang publishes them.

use crate::error::{Error, Result};
use crate::json::Json;
use crate::net::{Http, Request};
use crate::server::layout::{exe_version, version_dir};
use std::path::Path;

/// Mojang's list of current download links.
pub const LINKS_URL: &str = "https://net-secondary.web.minecraft-services.net/api/v1.0/download/links";
/// The community list of every released version (Bedrock-OSS/BDS-Versions).
pub const ALL_URL: &str = "https://raw.githubusercontent.com/Bedrock-OSS/BDS-Versions/main/versions.json";
const FILES: &str = "https://www.minecraft.net/bedrockdedicatedserver/bin-win/";
/// A BDS zip is about 100 MB; anything far bigger is not one.
const MAX_DOWNLOAD: u64 = 600 * 1024 * 1024;

/// Whether `version` looks like `1.26.70.3`.
pub fn valid(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (3..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

pub fn number(version: &str) -> Vec<u32> {
    version.split('.').map(|part| part.parse::<u32>().unwrap_or(0)).collect()
}

/// The zip of `version` on minecraft.net.
pub fn file_url(version: &str) -> String {
    format!("{FILES}bedrock-server-{version}.zip")
}

/// Only minecraft.net is downloaded from, over https.
pub fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', ':']).next().unwrap_or("");
    host == "minecraft.net" || host.ends_with(".minecraft.net")
}

/// The newest version, then the released ones newest first. The newest comes from Mojang; if the
/// community list cannot be read, only that one is given.
pub fn online(http: &dyn Http) -> Result<(String, Vec<String>)> {
    let mut request = Request::new("GET", LINKS_URL);
    request.timeout_ms = 20_000;
    let links = http.send(&request)?.ok()?.json()?;
    let items = match links.get("result").and_then(|r| r.get("links")) {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    let url = items
        .iter()
        .find(|i| i.get("downloadType").and_then(Json::str) == Some("serverBedrockWindows"))
        .and_then(|i| i.get("downloadUrl").and_then(Json::str))
        .ok_or_else(|| Error::Protocol("Mojang's download list has no Windows server".into()))?;
    let newest = url
        .rsplit('/')
        .next()
        .and_then(|f| f.strip_prefix("bedrock-server-"))
        .and_then(|f| f.strip_suffix(".zip"))
        .filter(|v| valid(v))
        .ok_or_else(|| Error::Protocol("Mojang's download link has no version number".into()))?
        .to_string();
    let mut all = vec![newest.clone()];
    let mut request = Request::new("GET", ALL_URL);
    request.timeout_ms = 20_000;
    if let Ok(list) = http.send(&request).and_then(|r| r.ok()).and_then(|r| r.json())
        && let Some(Json::Arr(versions)) = list.get("windows").and_then(|w| w.get("versions"))
    {
        all.extend(versions.iter().filter_map(Json::str).filter(|v| valid(v)).map(String::from));
    }
    all.sort_by_key(|v| std::cmp::Reverse(number(v)));
    all.dedup();
    Ok((newest, all))
}

/// Downloads and unpacks `version` into `versions/<version>`. A version already there is kept.
pub fn install(http: &crate::win::http::WinHttp, home: &Path, version: &str, progress: &dyn Fn(u64, Option<u64>)) -> Result<()> {
    if !valid(version) {
        return Err(Error::Invalid(format!("{version} is not a version number.")));
    }
    let target = version_dir(home, version);
    if target.join("bedrock_server.exe").is_file() {
        return Ok(());
    }
    let downloads = home.join("downloads");
    std::fs::create_dir_all(&downloads).map_err(|e| Error::io("creating the downloads folder", &e))?;
    let zip = downloads.join(format!("bedrock-server-{version}.zip"));
    let part = downloads.join(format!("bedrock-server-{version}.zip.part"));
    if !zip.is_file() {
        http.download_file(&file_url(version), &part, MAX_DOWNLOAD, &allowed, progress).map_err(|e| match e {
            Error::Http { status: 404, .. } => Error::Invalid(format!("minecraft.net has no server {version} for Windows.")),
            other => other,
        })?;
        std::fs::rename(&part, &zip).map_err(|e| Error::io("keeping the download", &e))?;
    }
    let staging = home.join("versions").join(format!("{version}.tmp"));
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked = (|| {
        let mut archive = crate::zip::Zip::open(&zip)?;
        let top = archive.common_folder();
        archive.extract(&staging, &top)?;
        // The world's own files come from each world, never from a version.
        for entry in crate::server::layout::read_dir(&staging)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if crate::server::import::is_own(&name) || crate::server::import::is_junk(&name) {
                let path = entry.path();
                let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            }
        }
        let found = exe_version(&staging.join("bedrock_server.exe"))?;
        if found != version {
            return Err(Error::Invalid(format!("The download holds server {found}, not {version}.")));
        }
        std::fs::rename(&staging, &target).map_err(|e| Error::io("moving the new version into place", &e))
    })();
    if unpacked.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
        // A damaged download is fetched again next time.
        let _ = std::fs::remove_file(&zip);
    } else {
        let _ = std::fs::remove_file(&zip);
    }
    unpacked
}
