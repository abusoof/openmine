//! The page of one world: its header, its tabs, and the world menu (also used by Home rows).

use crate::ui::ctx::{Id, Key, Ui};
use crate::ui::draw::{Align, Shape, TextStyle};
use crate::ui::geom::Rect;
use crate::ui::home::{HomeAction, main_button, short_version, state_mark};
use crate::ui::icons::landscape;
use crate::ui::model::{State, Status, World};
use crate::engine::WorldAction;
use crate::json::Json;
use crate::ui::chart::bars;
use crate::ui::edit::TextEdit;
use crate::ui::theme::{EDGE, GOLD, MUTED, PROBLEM, RUNNING, TEXT};
use crate::ui::widgets::{ButtonKind, ItemKind, button, field, menu, open_menu, scroll, switch};

const PICTURE: f32 = 72.0;
const HEADER_H: f32 = 96.0;
const TAB_H: f32 = 40.0;
const TAB_GAP: f32 = 8.0;
const GAP: f32 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Players,
    Settings,
    Backups,
    Console,
    Packs,
}

pub const TABS: [(Tab, &str); 6] = [(Tab::Overview, "Overview"), (Tab::Packs, "Packs"), (Tab::Players, "Players"), (Tab::Settings, "Settings"), (Tab::Backups, "Backups"), (Tab::Console, "Console")];

/// An item of the world menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuChoice {
    Tab(Tab),
    Show,
    Move,
    Rename,
    Picture,
    Clone,
    Delete,
    Firewall,
    Export,
    ChangeVersion,
    FixJoin,
    OpenPort,
}

/// What the person asked for in the header.
#[derive(Clone, Debug, PartialEq)]
pub enum HeaderAction {
    /// Start, Stop or End, as on Home.
    Main(HomeAction),
    Restart,
    Menu(MenuChoice),
    Tab(Tab),
    Back,
}

/// The world menu at `anchor`, once opened with `open_menu(ui, key)`.
pub fn world_menu(ui: &mut Ui, key: &str, anchor: Rect, world: &World, status: &Status) -> Option<MenuChoice> {
    let owner_ok = world.account.as_ref().is_some_and(|a| status.accounts.iter().any(|x| &x.id == a));
    let stopped = matches!(world.state, State::Stopped | State::Failed);
    let choices = [
        ("World settings", true, MenuChoice::Tab(Tab::Settings)),
        ("Players", true, MenuChoice::Tab(Tab::Players)),
        ("Backups", true, MenuChoice::Tab(Tab::Backups)),
        ("Console", true, MenuChoice::Tab(Tab::Console)),
        ("Show to friends", owner_ok && !world.shown, MenuChoice::Show),
        ("Move to…", stopped, MenuChoice::Move),
        ("Rename…", stopped, MenuChoice::Rename),
        ("Change picture…", true, MenuChoice::Picture),
        ("Let friends through the firewall…", world.state != State::Outside, MenuChoice::Firewall),
        ("Clone…", world.state != State::Outside, MenuChoice::Clone),
        ("Export…", world.state != State::Outside, MenuChoice::Export),
        ("Change version…", stopped, MenuChoice::ChangeVersion),
        ("Fix join problems…", world.state != State::Outside, MenuChoice::FixJoin),
        ("Open the port on the router", world.state != State::Outside, MenuChoice::OpenPort),
        ("Delete…", stopped, MenuChoice::Delete),
    ];
    let items: Vec<(&str, bool, ItemKind)> = choices
        .iter()
        .map(|(label, on, choice)| (*label, *on, if *choice == MenuChoice::Delete { ItemKind::Danger } else { ItemKind::Normal }))
        .collect();
    menu(ui, key, anchor, &items).map(|i| choices[i].2)
}

/// "Survival · 1.26.70 · ServerBot01", or "… · Local only".
pub fn world_line(world: &World, status: &Status) -> String {
    let owner = world.account.as_ref().and_then(|a| status.accounts.iter().find(|x| &x.id == a)).map_or("Local only", |a| a.gamertag.as_str());
    format!("{} · {} · {}", world.mode.word(), short_version(&world.version), owner)
}

/// The back button, picture, name, line, state and buttons, then the tabs. Takes their room
/// from the top of `area`.
pub fn header(ui: &mut Ui, area: &mut Rect, world: &World, status: &Status, tab: Tab, blink: bool) -> Vec<HeaderAction> {
    let mut actions = Vec::new();
    let back = area.take_top(52.0);
    if button(ui, "page:back", Rect::new(back.x, back.y, 130.0, 40.0), "← Worlds", ButtonKind::Stone, true) {
        actions.push(HeaderAction::Back);
    }
    let mut head = area.take_top(HEADER_H);
    let picture = Rect::new(head.x, head.y, PICTURE, PICTURE);
    match &world.picture {
        Some(path) => ui.shape(Shape::Image { rect: picture, path: path.clone() }),
        None => ui.shape(Shape::Pixels { rect: picture, art: landscape(&world.id), alpha: 1.0 }),
    }
    head.take_left(PICTURE + GAP);
    let more = head.take_right(52.0);
    head.take_right(10.0);
    let restart = head.take_right(120.0);
    head.take_right(10.0);
    let main = head.take_right(140.0);
    head.take_right(GAP);
    ui.shape(Shape::Text { rect: Rect::new(head.x, head.y, head.w, 36.0), text: world.name.clone(), style: TextStyle::new(28.0, TEXT).bold().shadowed() });
    ui.shape(Shape::Text { rect: Rect::new(head.x, head.y + 38.0, head.w, 24.0), text: world_line(world, status), style: TextStyle::new(15.0, MUTED) });
    state_mark(ui, Rect::new(head.x, head.y + 64.0, head.w, 26.0), world.state, blink);
    let (label, kind, enabled, action) = main_button(world);
    if button(ui, "world:main", Rect::new(main.x, main.y + 16.0, main.w, 40.0), label, kind, enabled) {
        actions.push(HeaderAction::Main(action));
    }
    if button(ui, "world:restart", Rect::new(restart.x, restart.y + 16.0, restart.w, 40.0), "Restart", ButtonKind::Stone, world.state == State::Running) {
        actions.push(HeaderAction::Restart);
    }
    let more = Rect::new(more.x, more.y + 17.0, more.w, 38.0);
    let key = format!("world:more:{}", world.id);
    if button(ui, &key, more, "···", ButtonKind::Stone, true) {
        open_menu(ui, &key);
    }
    if let Some(choice) = world_menu(ui, &key, more, world, status) {
        actions.push(HeaderAction::Menu(choice));
    }
    area.take_top(8.0);
    let row = area.take_top(TAB_H);
    let w = ((row.w - TAB_GAP * 4.0) / 5.0).min(150.0);
    for (i, (this, label)) in TABS.iter().enumerate() {
        let rect = Rect::new(row.x + i as f32 * (w + TAB_GAP), row.y, w, TAB_H);
        let kind = if *this == tab { ButtonKind::Gold } else { ButtonKind::Stone };
        if button(ui, &format!("world:tab:{label}"), rect, label, kind, true) && *this != tab {
            actions.push(HeaderAction::Tab(*this));
        }
    }
    area.take_top(GAP);
    actions
}

/// Memory and CPU of a world's server, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub memory_mb: Vec<f32>,
    pub cpu: Vec<f32>,
}

impl Series {
    pub fn from_json(data: &Json) -> Series {
        let numbers = |key: &str| match data.get(key) {
            Some(Json::Arr(items)) => items.iter().filter_map(|v| if let Json::Num(text) = v { text.parse().ok() } else { None }).collect(),
            _ => Vec::new(),
        };
        Series { memory_mb: numbers("memory_mb"), cpu: numbers("cpu") }
    }
}

const ROW: f32 = 44.0;
const TITLE: f32 = 30.0;
const CHART_H: f32 = 122.0;

/// The Overview tab: who is online, quick commands, the charts, the tunnel and the version.
/// Gives the console commands asked for.
pub fn overview(ui: &mut Ui, area: Rect, world: &World, say: &mut TextEdit, series: Option<&Series>) -> Vec<String> {
    let mut commands = Vec::new();
    let running = world.state == State::Running;
    let players = world.players.len().max(1) as f32;
    let content_h = TITLE + players * ROW + GAP + TITLE + 40.0 + 12.0 + 40.0 + 2.0 * GAP + CHART_H + GAP + 2.0 * 28.0;
    scroll(ui, "world:overview", area, content_h, |ui, mut area| {
        let title = TextStyle::new(20.0, TEXT).bold().shadowed();
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Online now".into(), style: title });
        if world.players.is_empty() {
            ui.shape(Shape::Text { rect: area.take_top(ROW), text: "Nobody is online.".into(), style: TextStyle::new(16.0, MUTED) });
        }
        for name in &world.players {
            let mut row = area.take_top(ROW);
            let kick = row.take_right(90.0);
            ui.shape(Shape::Text { rect: Rect::new(row.x, row.y, row.w, 36.0), text: name.clone(), style: TextStyle::new(16.0, TEXT) });
            if button(ui, &format!("world:kick:{name}"), Rect::new(kick.x, kick.y, kick.w, 36.0), "Kick", ButtonKind::Stone, running) {
                commands.push(format!("kick \"{name}\""));
            }
        }
        area.take_top(GAP);
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Quick".into(), style: title });
        let mut row = area.take_top(40.0);
        for (label, command, w) in [("Day", "time set day", 90.0), ("Night", "time set night", 100.0), ("Clear weather", "weather clear", 170.0)] {
            if button(ui, &format!("world:quick:{label}"), row.take_left(w), label, ButtonKind::Stone, running) {
                commands.push(command.to_string());
            }
            row.take_left(8.0);
        }
        area.take_top(12.0);
        let mut row = area.take_top(40.0);
        let send = row.take_right(200.0);
        row.take_right(10.0);
        field(ui, "world:say", row, say, "A message for everyone");
        if button(ui, "world:say:send", send, "Send to everyone", ButtonKind::Stone, running && !say.text.trim().is_empty()) {
            commands.push(format!("say {}", say.text.trim()));
            *say = TextEdit::default();
        }
        area.take_top(2.0 * GAP);
        let mut row = area.take_top(CHART_H);
        let w = (row.w - 24.0) / 2.0;
        let empty = Series::default();
        let series = series.unwrap_or(&empty);
        let top = series.memory_mb.iter().copied().fold(0.0, f32::max);
        let memory_max = ((top * 1.25) / 100.0).ceil().max(1.0) * 100.0;
        bars(ui, row.take_left(w), &series.memory_mb, memory_max, GOLD, "Memory (MB)");
        row.take_left(24.0);
        bars(ui, row, &series.cpu, 100.0, RUNNING, "CPU (%)");
        area.take_top(GAP);
        let tunnel = match (&world.tunnel, &world.tunnel_ip) {
            (Some(tunnel), Some(ip)) => format!("Tunnel: {tunnel} → {ip}"),
            (Some(tunnel), None) => format!("Tunnel: {tunnel}"),
            (None, _) => "No tunnel. Friends on other networks may not reach this world.".into(),
        };
        let color = if world.tunnel.is_some() { TEXT } else { MUTED };
        ui.shape(Shape::Text { rect: area.take_top(28.0), text: tunnel, style: TextStyle::new(16.0, color) });
        ui.shape(Shape::Text { rect: area.take_top(28.0), text: format!("Server {}", world.version), style: TextStyle::new(16.0, MUTED) });
    });
    commands
}

const LINE_H: f32 = 20.0;
const CONSOLE_SCROLL: &str = "world:console:lines";
const COMMAND_KEY: &str = "world:console:command";

/// The Console's fields and whether its lines stay at the bottom.
#[derive(Debug)]
pub struct ConsoleState<'a> {
    pub search: &'a mut TextEdit,
    pub command: &'a mut TextEdit,
    /// The view was at the bottom last frame, so new lines keep it there.
    pub stick: &'a mut bool,
}

/// The Console tab: this world's log, a search, and a command field. Gives the command sent.
pub fn console(ui: &mut Ui, mut area: Rect, world: &World, lines: &[String], state: ConsoleState) -> Option<String> {
    let mut top = area.take_top(40.0);
    let count = top.take_right(170.0);
    top.take_right(12.0);
    field(ui, "world:console:search", top, state.search, "Search the log");
    let wanted = state.search.text.trim().to_lowercase();
    let shown: Vec<&String> = lines.iter().filter(|l| wanted.is_empty() || l.to_lowercase().contains(&wanted)).collect();
    let words = if wanted.is_empty() { format!("{} lines", lines.len()) } else { format!("{} of {} lines", shown.len(), lines.len()) };
    ui.shape(Shape::Text { rect: count, text: words, style: TextStyle::new(15.0, MUTED).aligned(Align::End) });
    area.take_top(12.0);
    let mut bottom = area.take_bottom(40.0);
    area.take_bottom(12.0);
    // Lines in a dark well, newest at the bottom; only the rows in view are drawn.
    ui.shape(Shape::Fill { rect: area, color: EDGE, alpha: 0.6 });
    let view = Rect::new(area.x + 8.0, area.y + 6.0, (area.w - 16.0).max(0.0), (area.h - 12.0).max(0.0));
    let content_h = shown.len() as f32 * LINE_H;
    let id = Id::of(CONSOLE_SCROLL);
    if *state.stick {
        ui.memory.scroll.insert(id, f32::MAX);
    }
    let style = TextStyle::new(14.0, TEXT).mono();
    scroll(ui, CONSOLE_SCROLL, view, content_h, |ui, content| {
        let first = ((view.y - content.y) / LINE_H).floor().max(0.0) as usize;
        let rows = (view.h / LINE_H).ceil() as usize + 1;
        for (i, line) in shown.iter().enumerate().skip(first).take(rows) {
            ui.shape(Shape::Text { rect: Rect::new(content.x, content.y + i as f32 * LINE_H, content.w, LINE_H), text: (*line).clone(), style });
        }
    });
    let max = (content_h - view.h).max(0.0);
    *state.stick = ui.memory.scroll.get(&id).is_none_or(|offset| *offset >= max - 1.0);
    let send = bottom.take_right(110.0);
    bottom.take_right(10.0);
    // A focused field takes Enter as a press of itself, so look before it does.
    let enter = ui.memory.focus == Some(Id::of(COMMAND_KEY)) && !ui.blocked() && ui.input.keys.contains(&Key::Enter);
    field(ui, COMMAND_KEY, bottom, state.command, "Type a command, like list");
    let ready = world.state == State::Running && !state.command.text.trim().is_empty();
    let enter = enter && ready;
    if button(ui, "world:console:send", send, "Send", ButtonKind::Gold, ready) || enter {
        let text = state.command.text.trim().to_string();
        *state.command = TextEdit::default();
        return Some(text);
    }
    None
}

/// "12 KB", "340 MB" or "1.2 GB".
pub fn size_words(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.0} MB", b / (KB * KB))
    } else if bytes == 0 {
        "0 KB".into()
    } else {
        format!("{:.0} KB", (b / KB).max(1.0))
    }
}

/// "2026-12-15 04:00" from the backup folder "2026-12-15_0400".
pub fn backup_date(name: &str) -> String {
    match (name.get(..10), name.get(11..13), name.get(13..15)) {
        (Some(day), Some(h), Some(m)) if name.len() == 15 => format!("{day} {h}:{m}"),
        _ => name.to_string(),
    }
}

/// "04:00" or "4:30" as hour and minute.
pub fn parse_time(text: &str) -> Option<(u8, u8)> {
    let (h, m) = text.trim().split_once(':')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if !digits(h) || h.len() > 2 || !digits(m) || m.len() != 2 {
        return None;
    }
    let (h, m): (u8, u8) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// A world's backups, as the engine lists them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BackupList {
    /// Where they are.
    pub dir: String,
    /// Name and bytes, newest first.
    pub backups: Vec<(String, u64)>,
    pub warning: Option<String>,
}

/// The daily backup settings as they are being edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BackupForm {
    pub enabled: bool,
    pub time: TextEdit,
    pub keep: TextEdit,
    /// A folder of the person's choice; `None` is the default one.
    pub dir: Option<String>,
}

/// The list and the settings from a `backups` reply.
pub fn read_backups(data: &Json) -> (BackupList, BackupForm) {
    let text = |j: &Json, key: &str| j.get(key).and_then(Json::str).map(String::from);
    let backups = match data.get("backups") {
        Some(Json::Arr(items)) => items.iter().filter_map(|b| Some((text(b, "name")?, b.get("bytes").and_then(Json::i64).unwrap_or(0).max(0) as u64))).collect(),
        _ => Vec::new(),
    };
    let list = BackupList { dir: text(data, "dir").unwrap_or_default(), backups, warning: text(data, "warning") };
    let empty = Json::Null;
    let settings = data.get("settings").unwrap_or(&empty);
    let number = |key: &str| settings.get(key).and_then(Json::i64).unwrap_or(0);
    let form = BackupForm {
        enabled: matches!(settings.get("enabled"), Some(Json::Bool(true))),
        time: TextEdit::new(&format!("{:02}:{:02}", number("hour"), number("minute"))),
        keep: TextEdit::new(&number("keep").to_string()),
        dir: text(settings, "dir"),
    };
    (list, form)
}

/// What the person asked for on the Backups tab.
#[derive(Clone, Debug, PartialEq)]
pub enum BackupAction {
    BackUp,
    Restore(String),
    Save(WorldAction),
    ChooseFolder,
}

/// The Backups tab. `busy` is "Backing up…" or "Restoring…" while such a request runs; it
/// disables the buttons.
pub fn backups_tab(ui: &mut Ui, area: Rect, list: Option<&BackupList>, form: &mut BackupForm, busy: Option<&str>) -> Vec<BackupAction> {
    let mut actions = Vec::new();
    let free = busy.is_none();
    let count = list.map_or(1, |l| l.backups.len().max(1)) as f32;
    let content_h = 40.0 + GAP + TITLE + count * (ROW + 8.0) + 28.0 + GAP + TITLE + 40.0 + 28.0 + 40.0 + 12.0 + 40.0;
    scroll(ui, "world:backups", area, content_h, |ui, mut area| {
        let title = TextStyle::new(20.0, TEXT).bold().shadowed();
        let mut row = area.take_top(40.0);
        if button(ui, "world:backup:now", row.take_left(170.0), "Back up now", ButtonKind::Gold, free) {
            actions.push(BackupAction::BackUp);
        }
        row.take_left(16.0);
        if let Some(words) = busy {
            ui.shape(Shape::Text { rect: row, text: words.to_string(), style: TextStyle::new(16.0, TEXT) });
        }
        area.take_top(GAP);
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Backups".into(), style: title });
        match list {
            None => ui.shape(Shape::Text { rect: area.take_top(ROW), text: "Reading the backups…".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(list) if list.backups.is_empty() => ui.shape(Shape::Text { rect: area.take_top(ROW), text: "No backups yet.".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(list) => {
                for (name, bytes) in &list.backups {
                    let panel = area.take_top(ROW + 8.0);
                    let panel = Rect::new(panel.x, panel.y, panel.w, ROW);
                    ui.shape(Shape::Panel { rect: panel });
                    let mut inner = Rect::new(panel.x + 14.0, panel.y + 4.0, panel.w - 22.0, 36.0);
                    let restore = inner.take_right(120.0);
                    let size = inner.take_right(110.0);
                    ui.shape(Shape::Text { rect: inner, text: backup_date(name), style: TextStyle::new(16.0, TEXT) });
                    ui.shape(Shape::Text { rect: size, text: size_words(*bytes), style: TextStyle::new(16.0, MUTED) });
                    if button(ui, &format!("world:restore:{name}"), restore, "Restore", ButtonKind::Stone, free) {
                        actions.push(BackupAction::Restore(name.clone()));
                    }
                }
            }
        }
        let warning = list.and_then(|l| l.warning.clone()).unwrap_or_default();
        ui.shape(Shape::Text { rect: area.take_top(28.0), text: warning, style: TextStyle::new(15.0, PROBLEM) });
        area.take_top(GAP);
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Daily backup".into(), style: title });
        let mut row = area.take_top(40.0);
        let on = row.take_left(60.0);
        switch(ui, "world:backup:daily", Rect::new(on.x, on.y + 4.0, on.w, 32.0), &mut form.enabled);
        row.take_left(14.0);
        ui.shape(Shape::Text { rect: row.take_left(120.0), text: "Every day at".into(), style: TextStyle::new(16.0, TEXT) });
        field(ui, "world:backup:time", row.take_left(100.0), &mut form.time, "04:00");
        row.take_left(20.0);
        ui.shape(Shape::Text { rect: row.take_left(56.0), text: "Keep".into(), style: TextStyle::new(16.0, TEXT) });
        field(ui, "world:backup:keep", row.take_left(80.0), &mut form.keep, "7");
        let time = parse_time(&form.time.text);
        let keep = form.keep.text.trim().parse::<u32>().ok().filter(|k| (1..=100).contains(k));
        let mut problems = Vec::new();
        if time.is_none() {
            problems.push("Use a time like 04:00.");
        }
        if keep.is_none() {
            problems.push("Keep 1 to 100 backups.");
        }
        ui.shape(Shape::Text { rect: area.take_top(28.0), text: problems.join(" "), style: TextStyle::new(15.0, PROBLEM) });
        let mut row = area.take_top(40.0);
        let default = row.take_right(140.0);
        row.take_right(10.0);
        let choose = row.take_right(170.0);
        row.take_right(14.0);
        let folder = form.dir.clone().unwrap_or_else(|| "The default folder".into());
        ui.shape(Shape::Text { rect: row, text: folder, style: TextStyle::new(16.0, if form.dir.is_some() { TEXT } else { MUTED }) });
        if button(ui, "world:backup:choose", choose, "Choose folder…", ButtonKind::Stone, free) {
            actions.push(BackupAction::ChooseFolder);
        }
        if button(ui, "world:backup:default", default, "Use default", ButtonKind::Stone, free && form.dir.is_some()) {
            form.dir = None;
        }
        area.take_top(12.0);
        let save = area.take_top(40.0);
        if let (Some((hour, minute)), Some(keep)) = (time, keep) {
            if button(ui, "world:backup:save", Rect::new(save.x, save.y, 120.0, 40.0), "Save", ButtonKind::Gold, free) {
                actions.push(BackupAction::Save(WorldAction::SetBackup { enabled: form.enabled, hour, minute, keep, dir: form.dir.clone() }));
            }
        } else {
            button(ui, "world:backup:save", Rect::new(save.x, save.y, 120.0, 40.0), "Save", ButtonKind::Gold, false);
        }
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_words_read_well() {
        assert_eq!(size_words(12 * 1024), "12 KB");
        assert_eq!(size_words(300), "1 KB");
        assert_eq!(size_words(340 * 1024 * 1024), "340 MB");
        assert_eq!(size_words(1_288_490_189), "1.2 GB");
        assert_eq!(size_words(0), "0 KB");
    }

    #[test]
    fn backup_dates_read_well() {
        assert_eq!(backup_date("2026-12-15_0400"), "2026-12-15 04:00");
        assert_eq!(backup_date("odd"), "odd");
    }

    #[test]
    fn daily_times_are_checked() {
        assert_eq!(parse_time("04:00"), Some((4, 0)));
        assert_eq!(parse_time(" 4:30 "), Some((4, 30)));
        assert_eq!(parse_time("23:59"), Some((23, 59)));
        for bad in ["24:00", "4:60", "4", "", "a:b", "04:0", "-1:00"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }
}
