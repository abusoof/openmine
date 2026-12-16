//! Updates from the project's GitHub Releases: check, then download and verify. The window puts
//! the update in place (`app::install::apply_update`).

use super::*;
use crate::app::install::update_dir;

/// `owner/name` of the GitHub repository the releases come from. Empty until the app is
/// published; then the check says so instead of asking anyone.
pub const REPO: &str = "abusoof/openmine";
/// The release file that holds `oc24.exe` and `oc24cli.exe`, and its SHA-256 next to it.
const ASSET: &str = "oc24-windows-x64.zip";

fn number(v: &str) -> Vec<u32> {
    v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Downloads only from GitHub, over https.
fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', ':']).next().unwrap_or("");
    host == "github.com" || host.ends_with(".githubusercontent.com")
}

struct Release {
    tag: String,
    notes: String,
    zip: String,
    sum: Option<String>,
}

fn latest(http: &dyn Http) -> Result<Release> {
    if REPO.is_empty() {
        return Err(Error::Invalid("Updates start once One Click 24 is published on GitHub.".into()));
    }
    let mut request = crate::net::Request::new("GET", format!("https://api.github.com/repos/{REPO}/releases/latest"));
    request.timeout_ms = 20_000;
    request.headers.push(("Accept".into(), "application/vnd.github+json".into()));
    let json = http.send(&request)?.ok()?.json()?;
    let tag = json.get("tag_name").and_then(Json::str).ok_or_else(|| Error::Protocol("the release has no version".into()))?.to_string();
    let notes: String = json.get("body").and_then(Json::str).unwrap_or_default().chars().take(600).collect();
    let assets = match json.get("assets") {
        Some(Json::Arr(a)) => a.clone(),
        _ => Vec::new(),
    };
    let url = |name: &str| assets.iter().find(|a| a.get("name").and_then(Json::str) == Some(name)).and_then(|a| a.get("browser_download_url").and_then(Json::str)).map(String::from);
    let zip = url(ASSET).ok_or_else(|| Error::Protocol(format!("the release has no {ASSET}")))?;
    Ok(Release { tag, notes, zip, sum: url(&format!("{ASSET}.sha256")) })
}

impl Inner {
    pub(super) fn check_update(&self) -> Result<Reply> {
        let release = latest(&*self.http)?;
        let current = env!("CARGO_PKG_VERSION");
        let newer = number(&release.tag) > number(current);
        let words = if newer { format!("Version {} is out (you have {current}).", release.tag.trim_start_matches('v')) } else { format!("You have the newest version ({current}).") };
        Ok(Reply::done(words).with(obj(vec![("newer", Json::Bool(newer)), ("version", s(release.tag.trim_start_matches('v'))), ("notes", s(&release.notes))])))
    }

    pub(super) fn download_update(&self) -> Result<Reply> {
        let release = latest(&*self.http)?;
        if number(&release.tag) <= number(env!("CARGO_PKG_VERSION")) {
            return Ok(Reply::done("You have the newest version."));
        }
        let sum_url = release.sum.ok_or_else(|| Error::Protocol("the release has no checksum, so it is not installed".into()))?;
        let downloads = self.home.join("downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| Error::io("creating the downloads folder", &e))?;
        let zip = downloads.join(ASSET);
        let http = crate::win::http::WinHttp::new()?;
        // GitHub answers a release file with a redirect, so the checksum is downloaded like the zip.
        let sum_file = downloads.join(format!("{ASSET}.sha256"));
        http.download_file(&sum_url, &sum_file, 4096, &allowed, &|_, _| {})?;
        let sum_text = std::fs::read_to_string(&sum_file).map_err(|e| Error::io("reading the checksum", &e))?;
        let _ = std::fs::remove_file(&sum_file);
        let want = sum_text.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
        http.download_file(&release.zip, &zip, 200 * 1024 * 1024, &allowed, &|_, _| {})?;
        let bytes = std::fs::read(&zip).map_err(|e| Error::io("reading the update", &e))?;
        let got: String = crate::win::crypto::sha256(&bytes)?.iter().map(|b| format!("{b:02x}")).collect();
        if got != want {
            let _ = std::fs::remove_file(&zip);
            return Err(Error::Invalid("The update did not match its checksum, so it was thrown away.".into()));
        }
        let ready = update_dir(&self.home);
        let _ = std::fs::remove_dir_all(&ready);
        let mut archive = crate::zip::Zip::open(&zip)?;
        let top = if archive.find("oc24.exe").is_some() { String::new() } else { archive.common_folder() };
        archive.extract(&ready, &top)?;
        let _ = std::fs::remove_file(&zip);
        if !ready.join("oc24.exe").is_file() {
            return Err(Error::Invalid("The update has no oc24.exe in it.".into()));
        }
        crate::log::line(LOG, &format!("Downloaded update {}.", release.tag));
        Ok(Reply::done(format!("Version {} is ready. Restart the app to finish; the worlds stop for about a minute.", release.tag.trim_start_matches('v'))))
    }
}
