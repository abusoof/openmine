//! The window's interface: pure code that turns state and input into shapes and actions.
//! Every Windows call it needs lives in `win`.

pub mod theme;
pub mod draw;
pub mod geom;
pub mod ctx;
pub mod widgets;
pub mod edit;
pub mod icons;
pub mod link;
pub mod model;
pub mod app;
pub mod home;
pub mod world;
pub mod players;
pub mod settings;
pub mod accounts;
pub mod packs;
pub mod setup;
pub mod welcome;
pub mod chart;
pub mod browse;

use crate::error::Result;
use crate::ui::app::{AdminTask, App, Effect, Purpose};
use crate::ui::link::{Link, LogFollow};
use crate::win::pipe::pipe_name;
use crate::win::process::single_instance;
use crate::win::window::{WindowEvents, run_window, show_existing, wake_handle, window_number};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::os::windows::process::CommandExt;
use std::rc::Rc;

/// A picker's answer: what it was for, and the path, or `None` when cancelled.
type Picked = (Purpose, Option<PathBuf>);

/// An elevated helper's answer: what it was asked, and how it went.
type AdminDone = (AdminTask, std::result::Result<(), String>);

const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;

/// Runs one elevated helper job for the window.
fn admin(task: &AdminTask, home: &std::path::Path) -> Result<()> {
    use crate::engine::helper::{AdminJob, run_elevated};
    if *task == AdminTask::Update {
        // The new programs are started; this window ends so they take over.
        crate::app::install::apply_update(home)?;
        std::process::exit(0);
    }
    let oc24 = std::env::current_exe().map_err(|e| crate::error::Error::Invalid(format!("This program's own path is unknown: {e}")))?;
    let job = match task {
        AdminTask::Firewall(id) => AdminJob::FirewallAllow { exe: crate::server::layout::world_dir(home, id).join("bedrock_server.exe"), name: id.clone() },
        AdminTask::Autostart(on) => AdminJob::Autostart { exe: oc24.clone(), on: *on },
        AdminTask::Update => unreachable!("handled above"),
    };
    run_elevated(&oc24, &job, home)
}

/// Opens the window, or brings the open one to the front. Returns when the window closes; the
/// engine and its worlds keep running.
pub fn run() -> Result<()> {
    let Some(_one) = single_instance("oc24-window")? else {
        show_existing();
        return Ok(());
    };
    let _com = crate::win::com::init();
    let pipe = pipe_name()?;
    let link = Rc::new(Link::start(pipe.clone(), wake_handle()));
    let app = Rc::new(RefCell::new(App::new()));
    let seen = Rc::new(RefCell::new(link.state()));
    // The Console's log follower, while it is open.
    let follower: Rc<RefCell<Option<LogFollow>>> = Rc::new(RefCell::new(None));
    let (frame_link, frame_app, frame_follower) = (link.clone(), app.clone(), follower.clone());
    // Picker answers, filled by the picker's thread and delivered when the window wakes.
    let picks: Arc<Mutex<Vec<Picked>>> = Arc::default();
    let frame_picks = picks.clone();
    // Answers of the elevated helper, filled by its thread.
    let admins: Arc<Mutex<Vec<AdminDone>>> = Arc::default();
    let frame_admins = admins.clone();
    let events = WindowEvents {
        on_frame: Box::new(move |input, size, measure| {
            let state = frame_link.state();
            let (frame, effects) = frame_app.borrow_mut().frame(&state, input, measure, &mut crate::win::clipboard::WinClipboard, size);
            for effect in effects {
                match effect {
                    Effect::Send(request) => {
                        let ticket = frame_app.borrow_mut().track(&request);
                        frame_link.send(ticket, request);
                    }
                    Effect::StartEngine => {
                        if let Err(e) = start_engine() {
                            frame_app.borrow_mut().banner = Some(format!("Could not start the engine: {e}"));
                        }
                    }
                    Effect::Redraw => {}
                    Effect::Pick { kind, purpose } => {
                        // The picker runs its own message loop, so it gets its own thread and the
                        // window procedure is never entered from inside it.
                        let (queue, wake, owner) = (frame_picks.clone(), wake_handle(), window_number());
                        std::thread::spawn(move || {
                            let path = crate::win::pick::pick(owner, kind, purpose.title());
                            queue.lock().unwrap_or_else(PoisonError::into_inner).push((purpose, path));
                            wake();
                        });
                    }
                    Effect::Admin { task, home } => {
                        // UAC shows its prompt and the helper is waited for, so off this thread.
                        let (queue, wake) = (frame_admins.clone(), wake_handle());
                        std::thread::spawn(move || {
                            let result = admin(&task, &home).map_err(|e| e.to_string());
                            queue.lock().unwrap_or_else(PoisonError::into_inner).push((task, result));
                            wake();
                        });
                    }
                    Effect::OpenUrl(url) => {
                        if let Err(e) = crate::win::elevate::open_url(&url) {
                            frame_app.borrow_mut().banner = Some(format!("Could not open {url}: {e}"));
                        }
                    }
                    Effect::FollowLog(world) => {
                        *frame_follower.borrow_mut() = world.map(|w| LogFollow::start(pipe.clone(), w, wake_handle()));
                    }
                }
            }
            frame
        }),
        on_wake: Box::new(move || {
            let replies = link.replies();
            let woke_by_reply = !replies.is_empty();
            for (ticket, reply) in replies {
                app.borrow_mut().reply(ticket, reply);
            }
            let answers = std::mem::take(&mut *picks.lock().unwrap_or_else(PoisonError::into_inner));
            let picked = !answers.is_empty();
            for (purpose, path) in answers {
                app.borrow_mut().picked(purpose, path);
            }
            let done = std::mem::take(&mut *admins.lock().unwrap_or_else(PoisonError::into_inner));
            let picked = picked || !done.is_empty();
            for (task, result) in done {
                app.borrow_mut().admin_done(task, result);
            }
            let mut new_lines = false;
            if let Some(follow) = follower.borrow().as_ref()
                && follow.take_changed()
            {
                app.borrow_mut().console = follow.lines();
                new_lines = true;
            }
            let state = link.state();
            let changed = *seen.borrow() != state;
            *seen.borrow_mut() = state;
            changed || woke_by_reply || new_lines || picked
        }),
        show: true,
        close_after: None,
    };
    run_window("One Click 24", events)
}

/// Starts `oc24.exe --engine` on its own, so closing the window never stops it.
fn start_engine() -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg("--engine").creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().map(drop)
}
