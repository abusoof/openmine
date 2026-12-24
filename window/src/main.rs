//! One Click 24. With no arguments it opens the window, drawn with Slint (see `ui`).
//! `oc24.exe --engine` is the engine: it runs the worlds and their bots, with a tray icon and no
//! console. `oc24.exe --admin <home> <job...>` is the short-lived elevated helper.

#![windows_subsystem = "windows"]

mod ui;

use oc24::app::{Role, check_home, home, parse_role};
use oc24::engine::helper::{job_from_args, perform};
use oc24::engine::{Engine, Request};
use oc24::error::Error;
use oc24::log::{Sink, set_sink};
use oc24::win::http::WinHttp;
use oc24::win::pipe::{Handler, PipeServer, pipe_name, wake};
use oc24::win::process::single_instance;
use oc24::win::tray;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

const FAILED: u8 = 1;
const REFUSED: u8 = 2;
/// The spec keeps the last 14 days of logs.
const LOG_DAYS: u32 = 14;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match parse_role(&args) {
        Role::Window => window(),
        Role::Engine => engine(),
        Role::Admin(args) => admin(&args),
        Role::Uninstall => match home().and_then(|h| oc24::app::install::uninstall(&h)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                tray::show_error(&format!("One Click 24 was not removed: {e}"));
                ExitCode::from(FAILED)
            }
        },
        Role::Unknown => {
            tray::show_error("oc24.exe does not know these arguments. Use oc24cli to control the engine.");
            ExitCode::from(REFUSED)
        }
    }
}

fn window() -> ExitCode {
    if let Ok(home) = home() {
        use oc24::app::install;
        install::clean_old(&home);
        install::refresh_entry(&home);
        if let Ok(exe) = std::env::current_exe()
            && install::should_offer(&home, &exe)
            && oc24::win::shell::ask("One Click 24", &format!("Install One Click 24 in {}?\n\nIt gets a Start menu and desktop shortcut and an entry in Settings > Apps to remove it. Choose No to run it from here.", install::app_dir(&home).display()))
        {
            match install::install(&home) {
                Ok(installed) => {
                    let _ = std::process::Command::new(installed).spawn();
                    return ExitCode::SUCCESS;
                }
                Err(e) => tray::show_error(&format!("One Click 24 was not installed: {e}. It runs from here.")),
            }
        }
    }
    match one_window() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tray::show_error(&format!("The One Click 24 window could not open: {e}"));
            ExitCode::from(FAILED)
        }
    }
}

/// Opens the window, or brings the open one to the front. Returns when the window closes; the
/// engine and its worlds keep running.
fn one_window() -> Result<(), String> {
    let Some(_one) = single_instance("oc24-window").map_err(|e| e.to_string())? else {
        oc24::win::focus::show_titled(ui::TITLE);
        return Ok(());
    };
    ui::run()
}

/// The elevated helper: checks the job, then runs it. Exit code 2 means refused, nothing run.
fn admin(args: &[String]) -> ExitCode {
    let Some((home, job)) = args.split_first() else { return ExitCode::from(REFUSED) };
    let Ok(home) = check_home(Path::new(home)) else { return ExitCode::from(REFUSED) };
    let Ok(job) = job_from_args(job, &home) else { return ExitCode::from(REFUSED) };
    match perform(&job) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(FAILED),
    }
}

fn engine() -> ExitCode {
    match run_engine() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            oc24::log::line("ENGINE", &format!("Could not start: {e}"));
            tray::show_error(&format!("One Click 24 could not start: {e}"));
            ExitCode::from(FAILED)
        }
    }
}

fn run_engine() -> Result<(), Error> {
    let Some(_guard) = single_instance("oc24-engine")? else { return Ok(()) };
    let home = home()?;
    let logs = home.join("logs");
    std::fs::create_dir_all(&logs).map_err(|e| Error::io("making the logs folder", &e))?;
    set_sink(Sink::Files { dir: logs.clone(), keep_days: LOG_DAYS });
    let net = Arc::new(WinHttp::new()?);
    let engine = Arc::new(Engine::start(home, net.clone(), net)?);

    let name = pipe_name()?;
    let server = PipeServer::bind(&name)?;
    let stop_serving = Arc::new(AtomicBool::new(false));
    let answering = engine.clone();
    let handler: Handler = Arc::new(move |line, out| answering.answer(&line, out));
    let serving = stop_serving.clone();
    std::thread::spawn(move || {
        if let Err(e) = server.serve(handler, serving) {
            oc24::log::line("ENGINE", &format!("The control pipe stopped: {e}"));
        }
    });

    // Every way out comes here once: a client's shutdown, the tray menu, or Windows ending.
    let stopped = Arc::new(Once::new());
    let stop_all = {
        let (engine, stopped) = (engine.clone(), stopped.clone());
        Arc::new(move || {
            stopped.call_once(|| {
                engine.shutdown();
                stop_serving.store(true, Ordering::SeqCst);
                wake(&name);
            });
        })
    };
    let watching = (engine.clone(), stop_all.clone());
    std::thread::spawn(move || {
        let (engine, stop_all) = watching;
        while !engine.wants_exit() {
            std::thread::sleep(Duration::from_millis(200));
        }
        stop_all();
        tray::close();
    });

    let on_end = stop_all.clone();
    let menu = engine.clone();
    tray::run(
        &tray::ENGINE_MENU,
        move |item| match item {
            0 => {
                if let Ok(exe) = std::env::current_exe() {
                    drop(std::process::Command::new(exe).spawn());
                }
            }
            1 => drop(std::process::Command::new("explorer").arg(&logs).spawn()),
            _ => drop(menu.handle(Request::Shutdown)),
        },
        move || on_end(),
    )?;
    stop_all();
    Ok(())
}
