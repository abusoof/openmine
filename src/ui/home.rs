//! The Home page: each account with its worlds as rows, then the worlds nobody owns.

use crate::ui::ctx::{Drag, Id, Ui};
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::geom::{Point, Rect};
use crate::ui::icons::landscape;
use crate::ui::model::{Account, State, Status, World, bot_line, mode_art, players_word, sections, state_word};
use crate::ui::theme::{MUTED, PROBLEM, RUNNING, STARTING, STOPPED, TEXT};
use crate::ui::widgets::{ButtonKind, button, open_menu, scroll};
use crate::ui::world::{MenuChoice, world_menu};

pub const PAD_TOP: f32 = 28.0;
pub const PAD_SIDE: f32 = 32.0;
const HEADER_H: f32 = 40.0;
const FOOTER_H: f32 = 44.0;
const TITLE_H: f32 = 36.0;
const BOT_H: f32 = 24.0;
const AFTER_HEAD: f32 = 10.0;
const ROW_H: f32 = 84.0;
const ROW_GAP: f32 = 10.0;
const EMPTY_H: f32 = 40.0;
const SECTION_GAP: f32 = 24.0;
/// A pointer that moves this far with the button down drags the row.
const DRAG_START: f32 = 6.0;

/// What the person asked for on Home.
#[derive(Clone, Debug, PartialEq)]
pub enum HomeAction {
    Start(String),
    Stop(String),
    End(String),
    Open(String),
    /// An item of the world menu.
    Menu { world: String, choice: MenuChoice },
    MoveTo { world: String, account: Option<String> },
    AddAccount,
    /// "+ World" of a section: its account, or `None` for Local only, and its title.
    AddWorld { account: Option<String>, section: String },
}

pub fn state_color(state: State) -> crate::ui::theme::Color {
    match state {
        State::Running => RUNNING,
        State::Starting | State::Stopping | State::Waiting | State::Outside => STARTING,
        State::Stopped => STOPPED,
        State::Failed => PROBLEM,
    }
}

/// The main button of a world: what it says, its kind, whether it works, and what it asks for.
pub fn main_button(world: &World) -> (&'static str, ButtonKind, bool, HomeAction) {
    let id = world.id.clone();
    match world.state {
        State::Running | State::Starting | State::Waiting => ("Stop", ButtonKind::Stone, true, HomeAction::Stop(id)),
        State::Stopping => ("Stop", ButtonKind::Stone, false, HomeAction::Stop(id)),
        State::Stopped | State::Failed => ("Start", ButtonKind::Gold, true, HomeAction::Start(id)),
        State::Outside => ("End it", ButtonKind::Danger, true, HomeAction::End(id)),
    }
}

/// "1.26.70" from "1.26.70.3", as the mockup shows it.
pub fn short_version(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() > 3 { parts[..3].join(".") } else { version.to_string() }
}

/// The square and the word of a state. `blink` dims the square of a changing state.
pub fn state_mark(ui: &mut Ui, area: Rect, state: State, blink: bool) {
    let alpha = if state.moving() && blink { 0.35 } else { 1.0 };
    ui.shape(Shape::Fill { rect: Rect::new(area.x, area.y + area.h / 2.0 - 4.5, 9.0, 9.0), color: state_color(state), alpha });
    ui.shape(Shape::Text { rect: Rect::new(area.x + 17.0, area.y, area.w - 17.0, area.h), text: state_word(&state), style: TextStyle::new(15.0, TEXT) });
}

fn section_height(worlds: usize, has_account: bool) -> f32 {
    let head = TITLE_H + if has_account { BOT_H } else { 0.0 } + AFTER_HEAD;
    let body = if worlds == 0 { EMPTY_H + ROW_GAP } else { worlds as f32 * (ROW_H + ROW_GAP) };
    head + body + SECTION_GAP
}

fn footer_text(status: &Status) -> String {
    let mut parts = vec!["Engine running".to_string()];
    if status.awake {
        parts.push("Keeping this PC awake".into());
    }
    if let Some(at) = &status.next_backup {
        parts.push(format!("Next backup {at}"));
    }
    if status.standby_warning {
        parts.push("This PC can freeze in standby".into());
    }
    parts.join(" · ")
}

/// Draws Home into `area` (the window right of the sidebar) and returns what was asked for.
pub fn home(ui: &mut Ui, area: Rect, status: &Status, blink: bool) -> Vec<HomeAction> {
    let mut actions = Vec::new();
    let mut inner = Rect::new(area.x + PAD_SIDE, area.y + PAD_TOP, area.w - 2.0 * PAD_SIDE, area.h - 2.0 * PAD_TOP);
    let mut header = inner.take_top(HEADER_H);
    let add_style = TextStyle::new(16.0, TEXT);
    let add_w = (ui.measure.text("+ Add account", &add_style).w + 40.0).max(150.0);
    let add = header.take_right(add_w);
    ui.shape(Shape::Text { rect: header, text: "Worlds".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
    if button(ui, "home:add-account", add, "+ Add account", ButtonKind::Gold, true) {
        actions.push(HomeAction::AddAccount);
    }
    let footer = inner.take_bottom(FOOTER_H);
    ui.shape(Shape::Panel { rect: footer });
    ui.shape(Shape::Text { rect: footer.inset(16.0).translate(0.0, 0.0), text: footer_text(status), style: TextStyle::new(15.0, MUTED) });
    inner.take_top(16.0);
    inner.take_bottom(16.0);
    let view = inner;

    let found = sections(status);
    let content_h: f32 = found.iter().map(|s| section_height(s.worlds.len(), s.account.is_some())).sum::<f32>().max(EMPTY_H);
    let mut heads: Vec<(Rect, Option<String>)> = Vec::new();
    let mut rows: Vec<(Id, &World)> = Vec::new();
    scroll(ui, "home", view, content_h, |ui, content| {
        if found.is_empty() {
            ui.shape(Shape::Text { rect: Rect::new(content.x, content.y, content.w, EMPTY_H), text: "No worlds yet. Add a world or an account to begin.".into(), style: TextStyle::new(16.0, MUTED) });
        }
        let mut y = content.y;
        for (i, section) in found.iter().enumerate() {
            let mut head = Rect::new(content.x, y, content.w, TITLE_H);
            let add = head.take_right(130.0);
            ui.shape(Shape::Text { rect: head, text: section.title.clone(), style: TextStyle::new(21.0, TEXT).bold().shadowed() });
            if button(ui, &format!("home:add-world:{i}"), Rect::new(add.x, add.y, add.w, 36.0), "+ World", ButtonKind::Stone, true) {
                actions.push(HomeAction::AddWorld { account: section.account.map(|a| a.id.clone()), section: section.title.clone() });
            }
            let mut head_h = TITLE_H;
            if let Some(account) = section.account {
                bot_row(ui, Rect::new(content.x, y + TITLE_H, content.w - 140.0, BOT_H), account, status);
                head_h += BOT_H;
            }
            heads.push((Rect::new(content.x, y, content.w, head_h), section.account.map(|a| a.id.clone())));
            y += head_h + AFTER_HEAD;
            if section.worlds.is_empty() {
                ui.shape(Shape::Text { rect: Rect::new(content.x, y, content.w, EMPTY_H), text: "No worlds yet. Add one with + World.".into(), style: TextStyle::new(15.0, MUTED) });
                y += EMPTY_H + ROW_GAP;
            }
            for world in &section.worlds {
                let id = row(ui, Rect::new(content.x, y, content.w, ROW_H), world, status, blink, &mut actions);
                rows.push((id, world));
                y += ROW_H + ROW_GAP;
            }
            y += SECTION_GAP;
        }
    });
    drag_rows(ui, &rows, &heads, &mut actions);
    actions
}

fn bot_row(ui: &mut Ui, rect: Rect, account: &Account, status: &Status) {
    let color = if account.needs_login {
        PROBLEM
    } else if account.bot_running {
        RUNNING
    } else {
        STOPPED
    };
    ui.shape(Shape::Fill { rect: Rect::new(rect.x, rect.y + rect.h / 2.0 - 4.5, 9.0, 9.0), color, alpha: 1.0 });
    ui.shape(Shape::Text { rect: Rect::new(rect.x + 17.0, rect.y, rect.w - 17.0, rect.h), text: bot_line(account, status), style: TextStyle::new(15.0, MUTED) });
}

/// One world row. Returns the id of its open area, which is also what drags.
fn row(ui: &mut Ui, rect: Rect, world: &World, status: &Status, blink: bool, actions: &mut Vec<HomeAction>) -> Id {
    ui.shape(Shape::Panel { rect });
    let picture = Rect::new(rect.x + 12.0, rect.y + 12.0, 60.0, 60.0);
    match &world.picture {
        Some(path) => ui.shape(Shape::Image { rect: picture, path: path.clone() }),
        None => ui.shape(Shape::Pixels { rect: picture, art: landscape(&world.id), alpha: 1.0 }),
    }
    let more = Rect::new(rect.right() - 12.0 - 40.0, rect.y + (ROW_H - 38.0) / 2.0, 40.0, 38.0);
    let main = Rect::new(more.x - 8.0 - 110.0, rect.y + (ROW_H - 40.0) / 2.0, 110.0, 40.0);
    let state = Rect::new(main.x - 16.0 - 180.0, rect.y, 180.0, ROW_H);
    let text_x = picture.right() + 14.0;
    let text_w = (state.x - 14.0 - text_x).max(0.0);

    let open = Id::of(&format!("home:row:{}", world.id));
    let r = ui.interact(open, Rect::new(rect.x, rect.y, main.x - 8.0 - rect.x, rect.h), true, true);
    let dragged = ui.memory.drag.is_some_and(|d| d.id == open && d.moved);
    if r.clicked && !dragged {
        actions.push(HomeAction::Open(world.id.clone()));
    }
    if r.hovered && ui.input.pressed && matches!(world.state, State::Stopped | State::Failed) {
        ui.memory.drag = Some(Drag { id: open, from: ui.input.mouse, moved: false, start: 0.0 });
    }
    crate::ui::widgets::focus_ring(ui, rect, &r);

    ui.shape(Shape::Text { rect: Rect::new(text_x, rect.y + 12.0, text_w, 28.0), text: world.name.clone(), style: TextStyle::new(19.0, TEXT).bold().shadowed() });
    ui.shape(Shape::Pixels { rect: Rect::new(text_x, rect.y + 52.0, 15.0, 15.0), art: mode_art(&world.mode), alpha: 1.0 });
    let (line, color) = match (&world.problem, world.state) {
        (Some(problem), State::Failed) => (problem.clone(), PROBLEM),
        _ => (format!("{} · {} · {}", world.mode.word(), short_version(&world.version), players_word(world.players.len())), MUTED),
    };
    ui.shape(Shape::Text { rect: Rect::new(text_x + 21.0, rect.y + 46.0, (text_w - 21.0).max(0.0), 26.0), text: line, style: TextStyle::new(15.0, color) });
    state_mark(ui, state, world.state, blink);

    let (label, kind, enabled, action) = main_button(world);
    if button(ui, &format!("home:main:{}", world.id), main, label, kind, enabled) {
        actions.push(action);
    }
    let key = format!("home:more:{}", world.id);
    if button(ui, &key, more, "···", ButtonKind::Stone, true) {
        open_menu(ui, &key);
    }
    if let Some(choice) = world_menu(ui, &key, more, world, status) {
        actions.push(HomeAction::Menu { world: world.id.clone(), choice });
    }
    open
}

/// A stopped row dragged onto an account's header moves the world there.
fn drag_rows(ui: &mut Ui, rows: &[(Id, &World)], heads: &[(Rect, Option<String>)], actions: &mut Vec<HomeAction>) {
    let Some(mut drag) = ui.memory.drag else { return };
    let Some((_, world)) = rows.iter().find(|(id, _)| *id == drag.id) else { return };
    let mouse = ui.input.mouse;
    let far = |from: Point| (mouse.x - from.x).hypot(mouse.y - from.y) > DRAG_START;
    if ui.input.down && !drag.moved && far(drag.from) {
        drag.moved = true;
        ui.memory.drag = Some(drag);
    }
    if drag.moved {
        let ghost = Rect::new(mouse.x + 8.0, mouse.y + 8.0, 300.0, 44.0);
        ui.top_layer(|ui| {
            ui.shape(Shape::Panel { rect: ghost });
            ui.shape(Shape::Text { rect: ghost.inset(10.0), text: world.name.clone(), style: TextStyle::new(17.0, TEXT).shadowed() });
        });
    }
    if ui.input.released || !ui.input.down {
        if drag.moved
            && let Some((_, account)) = heads.iter().find(|(rect, _)| rect.contains(mouse))
            && *account != world.account
        {
            actions.push(HomeAction::MoveTo { world: world.id.clone(), account: account.clone() });
        }
        ui.memory.drag = None;
    }
}
