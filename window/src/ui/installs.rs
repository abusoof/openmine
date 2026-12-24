//! Adding mods and maps: one at a time, so the engine tests each on its own.

use super::tasks::spawn;
use super::{Tab, Ui, fill, on, shown, view, words};
use oc24::engine::{Request, WorldAction};
use slint::{ComponentHandle, Model, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Waiting,
    Running,
    Failed,
    Done,
}

impl Step {
    fn word(self) -> &'static str {
        match self {
            Step::Waiting => "waiting",
            Step::Running => "running",
            Step::Failed => "failed",
            Step::Done => "done",
        }
    }
}

struct Install {
    key: i32,
    /// The world that gets it; empty for a map, which becomes a world.
    world: String,
    name: String,
    request: Request,
    step: Step,
    /// What went wrong.
    message: String,
    /// A page to get it from by hand.
    open: String,
}

impl Install {
    /// Its number at CurseForge, when it comes from there.
    fn project(&self) -> Option<&str> {
        match &self.request {
            Request::StoreInstall { id, .. } => Some(id),
            _ => None,
        }
    }

    fn view(&self) -> view::InstallView {
        let does = if self.project().is_some() { "Downloading and adding it" } else { "Adding it" };
        let words = match self.step {
            Step::Waiting => "Waiting for the one before it…".to_string(),
            Step::Running => format!("{does}, after a backup of the world…"),
            Step::Failed | Step::Done => self.message.clone(),
        };
        view::InstallView { key: self.key, name: self.name.as_str().into(), words: words.into(), state: self.step.word().into(), open: self.open.as_str().into() }
    }
}

#[derive(Default)]
pub struct Installs {
    list: RefCell<Vec<Install>>,
    last_key: Cell<i32>,
    adding: Cell<bool>,
    rows: Rc<VecModel<view::InstallView>>,
}

impl Installs {
    /// How many are being added, or wait for it.
    pub fn unfinished(&self) -> i32 {
        self.list.borrow().iter().filter(|i| matches!(i.step, Step::Waiting | Step::Running)).count() as i32
    }

    /// Where the newest install of this CurseForge project into this world stands: "" for none.
    pub fn state_of(&self, project: &str, world: &str) -> &'static str {
        let list = self.list.borrow();
        let mut of_project = list.iter().rev().filter(|i| i.world == world && i.project() == Some(project));
        of_project.find(|i| i.step != Step::Failed).map_or("", |i| i.step.word())
    }
}

impl Ui {
    pub fn connect_installs(&self) {
        let ui = self;
        let page = ui.window.global::<view::Mods>();
        page.set_installs(shown(&ui.installs.rows));
        on!(ui, page.on_dismiss(key) => {
            ui.installs.list.borrow_mut().retain(|i| i.key != key);
            ui.show_installs();
        });
    }

    pub fn add_mod_file(&self, world: &str, path: &str) {
        let request = Request::World { id: world.to_string(), action: WorldAction::InstallMod(path.to_string()) };
        self.queue_install(world, &words::stem(path), request);
    }

    pub fn queue_install(&self, world: &str, name: &str, request: Request) {
        let key = self.installs.last_key.get() + 1;
        self.installs.last_key.set(key);
        let install = Install { key, world: world.to_string(), name: name.to_string(), request, step: Step::Waiting, message: String::new(), open: String::new() };
        self.installs.list.borrow_mut().push(install);
        self.installs_changed();
        if !self.installs.adding.replace(true) {
            let ui = self.clone();
            spawn(async move {
                ui.add_waiting().await;
                ui.installs.adding.set(false);
            });
        }
    }

    async fn add_waiting(&self) {
        loop {
            let next = {
                let mut list = self.installs.list.borrow_mut();
                let Some(install) = list.iter_mut().find(|i| i.step == Step::Waiting) else { return };
                install.step = Step::Running;
                (install.key, install.world.clone(), install.name.clone(), install.request.clone())
            };
            let (key, world, name, request) = next;
            self.installs_changed();
            let (step, message, open) = match self.call(request).await {
                Ok(reply) => match words::some_text(&reply.data, "open") {
                    Some(page) => (Step::Failed, reply.message, page),
                    None => {
                        self.say(&if reply.message.is_empty() { format!("{name} was added.") } else { reply.message });
                        (Step::Done, String::new(), String::new())
                    }
                },
                Err(words) => {
                    self.fail(&format!("{name}: {words}"));
                    (Step::Failed, words, String::new())
                }
            };
            if let Some(install) = self.installs.list.borrow_mut().iter_mut().find(|i| i.key == key) {
                (install.step, install.message, install.open) = (step, message, open);
            }
            self.installs_changed();
            self.reload(&world, Tab::Mods);
        }
    }

    fn installs_changed(&self) {
        self.show_result_states();
        self.show_engine();
        self.show_installs();
    }

    /// What is being added to the open world, and whether it has any mods at all.
    pub fn show_installs(&self) {
        let world = self.state.borrow().world.clone();
        if !self.still_on(&world, Tab::Mods) {
            return;
        }
        let rows = self.installs.list.borrow().iter().filter(|i| i.world == world && i.step != Step::Done).map(Install::view).collect();
        fill(&self.installs.rows, rows);
        let page = self.window.global::<view::Mods>();
        page.set_empty(page.get_count() == 0 && self.installs.rows.row_count() == 0);
    }
}
