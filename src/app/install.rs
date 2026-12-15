//! Installing into `<home>\app`, uninstalling, and putting a downloaded update in place.
//! Uninstalling keeps the worlds, backups and accounts: only the app goes.

use crate::engine::Request;
use crate::error::{Error, Result};
use crate::win::shell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LINK: &str = "One Click 24.lnk";
const EXES: [&str; 2] = ["oc24.exe", "oc24cli.exe"];

pub fn app_dir(home: &Path) -> PathBuf {
    home.join("app")
}

/// Offer to install when the window runs from somewhere else than the app folder, except from a
/// build folder (`target\…`).
pub fn should_offer(home: &Path, exe: &Path) -> bool {
    let from_build = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    let here = exe.parent().is_some_and(|dir| dir.eq(&app_dir(home)));
    !from_build && !here
}

/// Copies a program over one that may be running: a running exe can be renamed, not overwritten.
fn put(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        let old = to.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(to, &old).map_err(|e| Error::io("moving the old program aside", &e))?;
    }
    std::fs::copy(from, to).map(drop).map_err(|e| Error::io("copying the program", &e))
}

/// Installs the running program (and `oc24cli.exe` beside it) and makes the shortcuts. Returns
/// the installed `oc24.exe`.
pub fn install(home: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| Error::io("finding this program", &e))?;
    let dir = app_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| Error::io("creating the app folder", &e))?;
    put(&exe, &dir.join("oc24.exe"))?;
    if let Some(cli) = exe.parent().map(|p| p.join("oc24cli.exe")).filter(|p| p.is_file()) {
        put(&cli, &dir.join("oc24cli.exe"))?;
    }
    let installed = dir.join("oc24.exe");
    links(&installed)?;
    shell::register_uninstall(&installed, env!("CARGO_PKG_VERSION"), &dir)?;
    crate::log::line("MANAGER", &format!("Installed One Click 24 {} in {}.", env!("CARGO_PKG_VERSION"), dir.display()));
    Ok(installed)
}

fn links(exe: &Path) -> Result<()> {
    shell::shortcut(&shell::start_menu()?.join(LINK), exe, "Run Minecraft Bedrock worlds for your Xbox friends")?;
    shell::shortcut(&shell::desktop()?.join(LINK), exe, "Run Minecraft Bedrock worlds for your Xbox friends")
}

/// Removes `*.old` programs left by an install or update.
pub fn clean_old(home: &Path) {
    for name in EXES {
        let _ = std::fs::remove_file(app_dir(home).join(name).with_extension("exe.old"));
    }
}

/// Asks the engine to stop everything, and waits up to `limit` for it to be gone.
pub fn stop_engine(limit: Duration) -> bool {
    let Ok(name) = crate::win::pipe::pipe_name() else { return true };
    let Ok(mut client) = crate::win::pipe::connect(&name) else { return true };
    if client.send_line(&Request::Shutdown.to_line()).is_err() {
        return false;
    }
    let _ = client.read_line();
    drop(client);
    let start = Instant::now();
    while start.elapsed() < limit {
        if crate::win::pipe::connect(&name).is_err() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// The whole uninstall, asked from Settings > Apps (`oc24.exe --uninstall`).
pub fn uninstall(home: &Path) -> Result<()> {
    let question = format!(
        "Remove One Click 24?\n\nThe worlds stop first. Your worlds, backups and Xbox accounts stay in {} so nothing is lost; delete that folder yourself if you no longer want them.",
        home.display()
    );
    if !shell::ask("Uninstall One Click 24", &question) {
        return Ok(());
    }
    if !stop_engine(Duration::from_secs(120)) {
        return Err(Error::Invalid("The engine did not stop. Close the worlds from the window, then try again.".into()));
    }
    for folder in [shell::start_menu(), shell::desktop()].into_iter().flatten() {
        let _ = std::fs::remove_file(folder.join(LINK));
    }
    shell::unregister_uninstall();
    let task = std::process::Command::new("schtasks").args(["/query", "/tn", "One Click 24"]).output().is_ok_and(|o| o.status.success());
    if task && let Ok(exe) = std::env::current_exe() {
        let _ = crate::engine::helper::run_elevated(&exe, &crate::engine::helper::AdminJob::Autostart { exe: exe.clone(), on: false }, home);
    }
    // The running program cannot delete its own folder: a short-lived cmd does it after we exit.
    let dir = app_dir(home);
    if dir.join("oc24.exe").is_file() && !dir.to_string_lossy().contains('"') {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = format!("ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
        let _ = std::process::Command::new("cmd").args(["/c", &script]).creation_flags(CREATE_NO_WINDOW).spawn();
    }
    shell::tell("One Click 24", &format!("One Click 24 is removed. Your worlds are still in {}.", home.display()));
    Ok(())
}

/// Where a downloaded update waits: `oc24.exe` and `oc24cli.exe`.
pub fn update_dir(home: &Path) -> PathBuf {
    home.join("downloads").join("update")
}

/// Puts the waiting update in place: stops the engine, swaps the programs, starts the new ones.
/// Call from the window, which exits afterwards.
pub fn apply_update(home: &Path) -> Result<()> {
    let ready = update_dir(home);
    if !ready.join("oc24.exe").is_file() {
        return Err(Error::Invalid("No update is downloaded.".into()));
    }
    if !stop_engine(Duration::from_secs(120)) {
        return Err(Error::Invalid("The engine did not stop, so the update waits. Try again in a minute.".into()));
    }
    let dir = app_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| Error::io("creating the app folder", &e))?;
    for name in EXES {
        let new = ready.join(name);
        if new.is_file() {
            put(&new, &dir.join(name))?;
        }
    }
    let _ = std::fs::remove_dir_all(&ready);
    let installed = dir.join("oc24.exe");
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    std::process::Command::new(&installed).arg("--engine").creation_flags(DETACHED_PROCESS).spawn().map_err(|e| Error::io("starting the new engine", &e))?;
    std::process::Command::new(&installed).spawn().map_err(|e| Error::io("starting the new window", &e))?;
    Ok(())
}

/// Keeps the Apps & features entry's version right after an update.
pub fn refresh_entry(home: &Path) {
    let installed = app_dir(home).join("oc24.exe");
    if std::env::current_exe().is_ok_and(|exe| exe == installed) {
        let _ = shell::register_uninstall(&installed, env!("CARGO_PKG_VERSION"), &app_dir(home));
    }
}
