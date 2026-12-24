//! The Backups tab.

use super::sheets::Confirm;
use super::words::{bytes, flag, list, number, some_text, text, when};
use super::{Tab, Ui, fill, on, shown, view};
use oc24::engine::WorldAction;
use oc24::json::Json;
use slint::{ComponentHandle, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Default)]
pub struct Backups {
    rows: Rc<VecModel<view::BackupView>>,
    /// The folder of this world's own; `None` for the usual one.
    dir: RefCell<Option<String>>,
    /// The daily backup as it was last shown: on, when, and how many stay.
    daily: RefCell<Option<(bool, String, String)>>,
}

impl Ui {
    pub fn connect_backups(&self) {
        let ui = self;
        let page = ui.window.global::<view::Backups>();
        page.set_list(shown(&ui.backups.rows));
        on!(ui, async page.on_now() => {
            let world = ui.state.borrow().world.clone();
            if ui.busy("back up", ui.act(&world, WorldAction::Backup)).await.is_some() {
                ui.reload(&world, Tab::Backups);
            }
        });
        on!(ui, async page.on_save() => ui.save_backup_settings().await);
        on!(ui, async page.on_restore(name) => ui.restore(&name).await);
    }

    /// `fresh` when the tab just opened: what was typed in it before is gone.
    pub async fn load_backups(&self, fresh: bool) {
        let world = self.state.borrow().world.clone();
        let result = self.act(&world, WorldAction::Backups).await;
        if !self.still_on(&world, Tab::Backups) {
            return;
        }
        match result {
            Ok(reply) => {
                self.show_backups(&reply.data, fresh);
                self.tab_ready();
            }
            Err(words) => self.tab_failed(&words),
        }
    }

    fn show_backups(&self, data: &Json, fresh: bool) {
        let backups = list(data, "backups").iter().map(|b| {
            let name = text(b, "name");
            view::BackupView { words: when(&name).into(), size: bytes(number(b, "bytes")).into(), name: name.into() }
        });
        let backups: Vec<_> = backups.collect();
        let page = self.window.global::<view::Backups>();
        page.set_summary(if backups.is_empty() { "None yet".into() } else { format!("{} saved", backups.len()).into() });
        page.set_dir(text(data, "dir").into());
        page.set_warning(text(data, "warning").into());
        fill(&self.backups.rows, backups);
        let settings = data.get("settings").unwrap_or(&Json::Null);
        *self.backups.dir.borrow_mut() = some_text(settings, "dir");
        let time = format!("{:02}:{:02}", number(settings, "hour"), number(settings, "minute"));
        let daily = Some((flag(settings, "enabled"), time, number(settings, "keep").to_string()));
        if self.backups.daily.replace(daily.clone()) != daily || fresh {
            let (is_on, time, keep) = daily.unwrap_or_default();
            page.set_on(is_on);
            page.set_time(time.into());
            page.set_keep(keep.into());
        }
    }

    async fn save_backup_settings(&self) {
        let world = self.state.borrow().world.clone();
        let page = self.window.global::<view::Backups>();
        let time = page.get_time();
        let part = |digits: &str, most: u8| digits.trim().parse::<u8>().ok().filter(|part| *part <= most);
        let Some((hour, minute)) = time.split_once(':').and_then(|(hour, minute)| Some((part(hour, 23)?, part(minute, 59)?))) else {
            self.warn("Write the time like 04:00.");
            return;
        };
        let keep = page.get_keep().trim().parse::<u32>().unwrap_or(7).max(1);
        page.set_time(format!("{hour:02}:{minute:02}").into());
        page.set_keep(keep.to_string().into());
        let dir = self.backups.dir.borrow().clone();
        self.busy("save backups", self.act(&world, WorldAction::SetBackup { enabled: page.get_on(), hour, minute, keep, dir })).await;
    }

    async fn restore(&self, name: &str) {
        let Some(world) = self.current() else { return };
        let text = format!("{} goes back to how it was then. The world as it is now is backed up first. Players are disconnected while it starts again.", world.name);
        let question = Confirm { heading: &format!("Restore {}?", when(name)), text: &text, ok: "Restore", ..Default::default() };
        if self.confirm(question).await && self.busy("restore", self.act(&world.id, WorldAction::Restore(name.to_string()))).await.is_some() {
            self.reload(&world.id, Tab::Backups);
        }
    }
}
