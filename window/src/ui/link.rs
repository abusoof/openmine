//! What the window asks of others: the engine through its pipe, Windows' file picker, the browser,
//! Explorer, the clipboard and the elevated helper.

use super::tasks::background;
use super::{Ui, on, view, words};
use oc24::engine::helper::{AdminJob, run_elevated};
use oc24::engine::{Request, WorldAction};
use oc24::error::Error;
use oc24::json::Json;
use oc24::win::pick::{PickKind, pick};
use oc24::win::pipe::{connect, pipe_name};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;

/// What the engine answered.
pub struct Reply {
    pub message: String,
    pub data: Json,
}

/// Sends one line to the engine and returns its reply line. `Ok(None)` when no engine runs.
fn exchange(line: &str) -> Result<Option<String>, Error> {
    let mut client = match connect(&pipe_name()?) {
        Ok(client) => client,
        Err(Error::Os { code: ERROR_FILE_NOT_FOUND, .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    client.send_line(line)?;
    let reply = client.read_line()?;
    reply.map(Some).ok_or_else(|| Error::Invalid("The engine stopped before it answered.".into()))
}

/// Starts `oc24.exe --engine` on its own, so closing the window never stops it.
pub fn start_engine() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let started = Command::new(exe).arg("--engine").creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn();
    started.map(drop).map_err(|e| e.to_string())
}

/// Opens a folder in Explorer.
fn open_folder(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!("{} is not there.", path.display()));
    }
    Command::new("explorer").arg(path).spawn().map(drop).map_err(|e| e.to_string())
}

impl Ui {
    pub fn connect_link(&self) {
        let ui = self;
        let app = ui.window.global::<view::App>();
        on!(ui, app.on_open_url(url) => if let Err(e) = oc24::win::elevate::open_url(&url) {
            ui.fail(&e.to_string());
        });
        on!(ui, app.on_open_folder(path) => if let Err(words) = open_folder(Path::new(path.as_str())) {
            ui.fail(&words);
        });
        on!(ui, app.on_copy(text) => if oc24::win::clipboard::set_text(&text) {
            ui.say("Copied.");
        } else {
            ui.warn("Could not copy. Select it and press Ctrl+C.");
        });
    }

    /// Asks the engine for one thing. The error is what to tell the person.
    pub async fn call(&self, request: Request) -> Result<Reply, String> {
        let line = request.to_line();
        let Some(answer) = background(move || exchange(&line)).await else {
            return Err("Windows has no room for more work now.".into());
        };
        let Some(line) = answer.map_err(|e| e.to_string())? else {
            self.engine_gone();
            return Err("The engine is not running.".into());
        };
        let reply = Json::parse(&line).map_err(|e| e.to_string())?;
        let message = words::text(&reply, "message");
        if !words::flag(&reply, "ok") {
            return Err(if message.is_empty() { "That did not work.".into() } else { message });
        }
        for warning in words::texts(&reply, "warnings") {
            self.warn(&warning);
        }
        Ok(Reply { message, data: reply.get("data").cloned().unwrap_or(Json::Null) })
    }

    /// One action on one world.
    pub async fn act(&self, world: &str, action: WorldAction) -> Result<Reply, String> {
        self.call(Request::World { id: world.to_string(), action }).await
    }

    /// Windows' own picker over this window. `None` when the person cancels.
    pub async fn choose(&self, kind: PickKind, title: &'static str) -> Option<String> {
        let owner = self.window.window().with_winit_window(|window| match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        });
        let owner = owner.flatten().unwrap_or(0);
        let path = background(move || pick(owner, kind, title)).await.flatten()?;
        Some(path.to_string_lossy().into_owned())
    }

    /// Runs a job that needs administrator rights: Windows shows its prompt first.
    async fn elevated(&self, job: AdminJob) -> Result<(), String> {
        let home = self.home.clone();
        let run = move || {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            run_elevated(&me, &job, &home).map_err(|e| e.to_string())
        };
        background(run).await.unwrap_or_else(|| Err("Windows has no room for more work now.".into()))
    }

    /// Lets a world's server through Windows Firewall.
    pub async fn allow_through_firewall(&self, world: &str) -> Result<Reply, String> {
        let exe = oc24::server::layout::world_dir(&self.home, world).join("bedrock_server.exe");
        self.elevated(AdminJob::FirewallAllow { exe, name: world.to_string() }).await?;
        Ok(Reply { message: "Windows Firewall now lets friends in.".into(), data: Json::Null })
    }

    /// Makes the engine start with Windows, or stops that.
    pub async fn start_with_windows(&self, on: bool) -> Result<Reply, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        self.elevated(AdminJob::Autostart { exe, on }).await?;
        let reply = self.call(Request::Autostart(on)).await?;
        let message = if on { "Your worlds now start with Windows." } else { "Your worlds no longer start with Windows." };
        Ok(Reply { message: message.into(), ..reply })
    }
}
