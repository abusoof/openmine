//! The program's own files: where they live, and what is in them.

pub mod clock;
pub mod config;
pub mod install;

use crate::error::{Error, Result};
use std::path::{Component, Path, PathBuf};

/// What `oc24.exe` was started to be.
#[derive(Debug, PartialEq)]
pub enum Role {
    /// No arguments: the window.
    Window,
    /// `--engine`: the engine with its tray icon (autostart and the window start it so).
    Engine,
    /// `--admin <home> <job...>`: the short-lived elevated helper.
    Admin(Vec<String>),
    /// `--uninstall`: from Settings > Apps.
    Uninstall,
    Unknown,
}

pub fn parse_role(args: &[String]) -> Role {
    match args.first().map(String::as_str) {
        None => Role::Window,
        Some("--engine") if args.len() == 1 => Role::Engine,
        Some("--admin") => Role::Admin(args[1..].to_vec()),
        Some("--uninstall") if args.len() == 1 => Role::Uninstall,
        _ => Role::Unknown,
    }
}

pub fn default_home() -> PathBuf {
    PathBuf::from(r"C:\MinecraftServer")
}

/// `OC24_HOME` when it is set (for trials and tests), else the default. Always checked.
pub fn home() -> Result<PathBuf> {
    let chosen = std::env::var_os("OC24_HOME").map_or_else(default_home, PathBuf::from);
    check_home(&chosen)
}

/// An install dir must be absolute, outside OneDrive (it locks files and uploads them), and not a drive root.
pub fn check_home(path: &Path) -> Result<PathBuf> {
    check_home_with(path, &|name| std::env::var(name).ok())
}

fn check_home_with(path: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf> {
    let path = std::path::absolute(path).map_err(|e| Error::io("reading the install folder", &e))?;
    let lower = path.to_string_lossy().to_lowercase();
    let in_onedrive_var = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(|name| env(name))
        .filter(|root| !root.is_empty())
        .any(|root| {
            let root = root.trim_end_matches('\\').to_lowercase();
            lower == root || lower.starts_with(&format!("{root}\\"))
        });
    let in_onedrive_name = path.components().any(|c| c.as_os_str().to_string_lossy().to_lowercase().starts_with("onedrive"));
    if in_onedrive_var || in_onedrive_name {
        return Err(Error::Invalid(format!("{} is inside OneDrive, which locks the server's files. Choose a folder such as C:\\MinecraftServer.", path.display())));
    }
    if !path.components().any(|c| matches!(c, Component::Normal(_))) {
        return Err(Error::Invalid("Choose a folder, not a whole drive.".into()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oc24_roles() {
        let args = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        assert_eq!(parse_role(&args(&[])), Role::Window);
        assert_eq!(parse_role(&args(&["--engine"])), Role::Engine);
        assert_eq!(parse_role(&args(&["--admin", "C:\\x", "firewall"])), Role::Admin(args(&["C:\\x", "firewall"])));
        assert_eq!(parse_role(&args(&["x"])), Role::Unknown);
        assert_eq!(parse_role(&args(&["--engine", "x"])), Role::Unknown);
    }
    use std::path::Path;

    fn env(name: &str) -> Option<String> {
        (name == "OneDrive").then(|| r"C:\Users\me\OneDrive".to_string())
    }

    #[test]
    fn install_dir_rules() {
        for refused in [r"C:\Users\me\OneDrive\Desktop\x", r"c:\users\ME\onedrive\x", r"D:\OneDrive - Work\x", r"C:\", r"D:\"] {
            assert!(check_home_with(Path::new(refused), &env).is_err(), "{refused}");
        }
        let fine = check_home_with(Path::new(r"C:\Mine Server\خادم"), &env).unwrap();
        assert_eq!(fine, Path::new(r"C:\Mine Server\خادم"));
        let relative = check_home_with(Path::new("x"), &env).unwrap();
        assert!(relative.is_absolute() && relative.ends_with("x"));
        assert_eq!(default_home(), Path::new(r"C:\MinecraftServer"));
    }
}
