//! The Console tab: what the server writes, and commands for it.

use super::tasks::sleep;
use super::words::texts;
use super::{Ui, on, view};
use oc24::engine::{Request, WorldAction};
use slint::ComponentHandle;

/// How many of the newest lines show.
const LINES: usize = 600;

/// The server's own lines carry their own time: this drops ours in front of them.
fn own_words(line: &str) -> &str {
    let after_time = line.splitn(3, ' ').nth(2);
    after_time.and_then(|rest| rest.strip_prefix("[BDS ")?.split_once("] ")).map_or(line, |(_, words)| words)
}

impl Ui {
    pub fn connect_console(&self) {
        let ui = self;
        let page = ui.window.global::<view::Console>();
        on!(ui, async page.on_send() => ui.send_command().await);
    }

    /// Shows the newest lines of the open world's server for as long as the tab is open.
    pub async fn follow_log(&self) {
        let world = self.state.borrow().world.clone();
        let turn = self.turn();
        let page = self.window.global::<view::Console>();
        page.set_log(Default::default());
        page.set_command(Default::default());
        self.read_log(&world, turn).await;
        if self.same_turn(turn) {
            page.set_opened(page.get_opened().wrapping_add(1));
        }
        while self.same_turn(turn) {
            sleep(2000).await;
            self.read_log(&world, turn).await;
        }
    }

    async fn read_log(&self, world: &str, turn: u32) {
        if !self.same_turn(turn) {
            return;
        }
        // When it fails, the next try comes soon.
        let Ok(reply) = self.call(Request::Log { follow: false, world: Some(world.to_string()) }).await else { return };
        if !self.same_turn(turn) {
            return;
        }
        let lines = texts(&reply.data, "lines");
        let newest = &lines[lines.len().saturating_sub(LINES)..];
        let log = newest.iter().map(|line| own_words(line)).collect::<Vec<_>>().join("\n");
        let log = if log.is_empty() { "Nothing yet. The server writes here while it runs.".to_string() } else { log };
        self.window.global::<view::Console>().set_log(log.into());
    }

    async fn send_command(&self) {
        let world = self.state.borrow().world.clone();
        let turn = self.turn();
        let page = self.window.global::<view::Console>();
        let typed = page.get_command();
        let command = typed.trim();
        let command = command.strip_prefix('/').unwrap_or(command).to_string();
        if command.is_empty() {
            return;
        }
        page.set_command(Default::default());
        if let Err(words) = self.act(&world, WorldAction::Command(command.clone())).await {
            self.fail(&words);
            page.set_command(command.into());
        }
        sleep(500).await;
        self.read_log(&world, turn).await;
    }
}
