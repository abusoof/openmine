//! First-time setup, the network check's result, and Fix join problems.

use crate::json::Json;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::geom::Rect;
use crate::ui::model::Status;
use crate::ui::theme::{GOLD, MUTED, PROBLEM, RUNNING, TEXT};
use crate::ui::widgets::{ButtonKind, button, dialog_with, scroll};

/// The network check's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct NetResult {
    pub kind: String,
    pub why: String,
    pub upnp: bool,
}

pub fn read_net(data: &Json) -> NetResult {
    let text = |k: &str| data.get(k).and_then(Json::str).unwrap_or_default().to_string();
    NetResult { kind: text("kind"), why: text("why"), upnp: data.get("upnp").and_then(Json::bool).unwrap_or(false) }
}

impl NetResult {
    pub fn headline(&self) -> (&'static str, crate::ui::theme::Color) {
        match self.kind.as_str() {
            "public" => ("You have a real public address", RUNNING),
            "cgnat" => ("Your provider shares your address (CGNAT)", GOLD),
            _ => ("The network type is not clear", MUTED),
        }
    }

    pub fn advice(&self) -> &'static str {
        match (self.kind.as_str(), self.upnp) {
            ("public", true) => "Open each world's port from its menu: Open the port on the router.",
            ("public", false) => "Turn UPnP on in the router, or forward the world's port (UDP and TCP) to this PC by hand.",
            ("cgnat", _) => "Make a free UDP tunnel at playit.gg to the world's port, then paste its address in the world's Overview.",
            _ => "A playit tunnel works on any network.",
        }
    }
}

/// What the network check shows: not asked, checking, the answer or why it failed.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum NetState {
    #[default]
    NotAsked,
    Checking,
    Done(NetResult),
    Failed(String),
}

/// Draws the network check's state in `area` from the top; returns true when Check was pressed.
pub fn net_block(ui: &mut Ui, area: &mut Rect, key: &str, state: &NetState) -> bool {
    let row = area.take_top(48.0);
    let checking = *state == NetState::Checking;
    let label = if checking { "Checking… (up to 30 seconds)" } else { "Check my network" };
    let w = ui.measure.text(label, &ButtonKind::Stone.label()).w + 40.0;
    let pressed = button(ui, key, Rect::new(row.x, row.y + 4.0, w, 40.0), label, ButtonKind::Stone, !checking);
    match state {
        NetState::Done(result) => {
            let (headline, color) = result.headline();
            ui.shape(Shape::Text { rect: area.take_top(28.0), text: headline.into(), style: TextStyle::new(17.0, color).bold() });
            for words in [result.why.as_str(), result.advice()] {
                let style = TextStyle::new(14.0, MUTED);
                let h = ui.measure.wrapped_height(words, &style, area.w);
                ui.shape(Shape::Paragraph { rect: area.take_top(h + 6.0), text: words.into(), style });
            }
        }
        NetState::Failed(why) => ui.shape(Shape::Text { rect: area.take_top(26.0), text: format!("The check failed: {why}"), style: TextStyle::new(14.0, PROBLEM) }),
        _ => {}
    }
    pressed
}

#[derive(Clone, Debug, PartialEq)]
pub enum WelcomeAction {
    ImportServer,
    Download,
    OpenEula,
    CheckNetwork,
    AddAccount,
    AddWorld,
    Done,
}

/// The first-time setup page.
pub fn welcome_page(ui: &mut Ui, area: Rect, status: &Status, versions: Option<&[String]>, installing: Option<&str>, net: &NetState) -> Vec<WelcomeAction> {
    let mut actions = Vec::new();
    let has_version = versions.is_some_and(|v| !v.is_empty());
    let steps_done = [has_version, matches!(net, NetState::Done(_)), !status.accounts.is_empty(), !status.worlds.is_empty()];
    scroll(ui, "page:welcome", area, 1100.0, |ui, mut area| {
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: "Welcome to One Click 24".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        ui.shape(Shape::Text { rect: area.take_top(30.0), text: "Four steps make a world your Xbox friends can join. Each can be done later too.".into(), style: TextStyle::new(15.0, MUTED) });
        let step = |ui: &mut Ui, area: &mut Rect, n: usize, title: &str, words: &str| {
            area.take_top(16.0);
            let mark = if steps_done[n] { "✓" } else { "•" };
            let color = if steps_done[n] { RUNNING } else { TEXT };
            ui.shape(Shape::Text { rect: area.take_top(32.0), text: format!("{mark} {}. {title}", n + 1), style: TextStyle::new(20.0, color).bold().shadowed() });
            let style = TextStyle::new(14.0, MUTED);
            let h = ui.measure.wrapped_height(words, &style, area.w);
            ui.shape(Shape::Paragraph { rect: area.take_top(h + 6.0), text: words.into(), style });
        };
        step(ui, &mut area, 0, "Get the server", "Bring your old server folder (it is copied, not moved; stop the old server first), or download Mojang's newest server from minecraft.net. Downloading means you accept the Minecraft EULA.");
        let row = area.take_top(52.0);
        let mut x = row.x;
        for (label, action, kind, on) in [
            ("Import my server folder", WelcomeAction::ImportServer, ButtonKind::Stone, true),
            (if installing.is_some() { "Downloading…" } else { "Download the newest server" }, WelcomeAction::Download, ButtonKind::Gold, installing.is_none()),
            ("Read the EULA", WelcomeAction::OpenEula, ButtonKind::Stone, true),
        ] {
            let w = ui.measure.text(label, &kind.label()).w + 40.0;
            if button(ui, &format!("welcome:{label}"), Rect::new(x, row.y + 6.0, w, 40.0), label, kind, on) {
                actions.push(action);
            }
            x += w + 10.0;
        }
        if let Some(v) = versions.filter(|v| !v.is_empty()) {
            ui.shape(Shape::Text { rect: area.take_top(26.0), text: format!("Installed: {}", v.join(", ")), style: TextStyle::new(14.0, RUNNING) });
        }
        step(ui, &mut area, 1, "Check the network", "Behind CGNAT (common on mobile and many home providers) friends can only join through a tunnel. This finds out which you have.");
        if net_block(ui, &mut area, "welcome:net", net) {
            actions.push(WelcomeAction::CheckNetwork);
        }
        step(ui, &mut area, 2, "Sign in a second Xbox account", "Use another account than the one you play with: its friends see your world in their list. This works through Xbox's own services but is not an official Mojang feature.");
        let row = area.take_top(52.0);
        if button(ui, "welcome:account", Rect::new(row.x, row.y + 6.0, 200.0, 40.0), "Add account", ButtonKind::Stone, true) {
            actions.push(WelcomeAction::AddAccount);
        }
        step(ui, &mut area, 3, "Make the first world", "Make a new world, or import a world folder or a .mcworld file. Then add your friends in its Players tab.");
        let row = area.take_top(52.0);
        if button(ui, "welcome:world", Rect::new(row.x, row.y + 6.0, 200.0, 40.0), "Add world", ButtonKind::Stone, has_version) {
            actions.push(WelcomeAction::AddWorld);
        }
        area.take_top(24.0);
        let style = TextStyle::new(14.0, MUTED);
        let words = "A world is ready for friends only after someone joins it from another network (a friend's home, or a phone hotspot). A join from your own Wi-Fi proves nothing about the internet.";
        let h = ui.measure.wrapped_height(words, &style, area.w);
        ui.shape(Shape::Paragraph { rect: area.take_top(h + 10.0), text: words.into(), style });
        let row = area.take_top(52.0);
        if button(ui, "welcome:done", Rect::new(row.x, row.y + 6.0, 160.0, 40.0), "Done", ButtonKind::Gold, true) {
            actions.push(WelcomeAction::Done);
        }
    });
    actions
}

/// One finding of Fix join problems.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub ok: bool,
    pub title: String,
    pub words: String,
    pub fix: String,
}

pub fn read_findings(data: &Json) -> Vec<Finding> {
    match data.get("findings") {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|f| {
                let text = |k: &str| f.get(k).and_then(Json::str).unwrap_or_default().to_string();
                Finding { ok: f.get("ok").and_then(Json::bool).unwrap_or(false), title: text("title"), words: text("words"), fix: text("fix") }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The Fix join problems dialog. True when it is closed.
pub fn findings_dialog(ui: &mut Ui, world: &str, findings: &[Finding]) -> bool {
    let w = 480.0_f32.min(ui.size.w - 32.0) - 48.0;
    let style = TextStyle::new(13.0, MUTED);
    let texts: Vec<String> = findings.iter().map(|f| if f.fix.is_empty() { f.words.clone() } else { format!("{} Fix: {}", f.words, f.fix).trim().to_string() }).collect();
    let heights: Vec<f32> = texts.iter().map(|t| if t.is_empty() { 0.0 } else { ui.measure.wrapped_height(t, &style, w) + 4.0 }).collect();
    let total: f32 = heights.iter().map(|h| 24.0 + h + 8.0).sum::<f32>().min((ui.size.h - 260.0).max(120.0));
    let answer = dialog_with(ui, &format!("Fix join problems: {world}"), "What could stop a friend from joining, worst first.", &[("Close", ButtonKind::Gold, true)], total, |ui, r| {
        let mut area = r;
        let mut order: Vec<usize> = (0..findings.len()).collect();
        order.sort_by_key(|i| findings[*i].ok);
        for i in order {
            if area.h < 24.0 {
                break;
            }
            let f = &findings[i];
            let (mark, color) = if f.ok { ("✓", RUNNING) } else { ("⚠", PROBLEM) };
            ui.shape(Shape::Text { rect: area.take_top(24.0), text: format!("{mark} {}", f.title), style: TextStyle::new(15.0, color).bold() });
            if heights[i] > 0.0 {
                let h = heights[i].min(area.h.max(0.0));
                ui.shape(Shape::Paragraph { rect: area.take_top(h), text: texts[i].clone(), style });
            }
            area.take_top(8.0_f32.min(area.h.max(0.0)));
        }
    });
    answer.is_some()
}
