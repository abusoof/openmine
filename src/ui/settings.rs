//! The world page's Settings tab: every key of `server.properties`, the game rules and default
//! role from `level.dat`, network limits, blocked words and script modules.

use crate::json::Json;
use crate::server::settings::check_value;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Align, Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::model::{State, World};
use crate::ui::theme::{MUTED, PROBLEM, TEXT};
use crate::ui::widgets::{ButtonKind, ItemKind, button, field, menu, open_menu, scroll, switch};
use std::collections::HashMap;

const ROW: f32 = 44.0;
const NOTE: f32 = 22.0;
const TITLE: f32 = 30.0;
const GAP: f32 = 16.0;
const BAR: f32 = 48.0;
/// The most blocked words listed at once; the field finds the others.
const WORDS_SHOWN: usize = 30;
const SECTIONS: [(&str, &str); 5] = [("game", "Game"), ("who_can_join", "Who can join"), ("performance", "Performance"), ("chat", "Chat"), ("advanced", "Advanced")];
const ROLES: [(&str, &str); 3] = [("Visitor", "visitor"), ("Member", "member"), ("Operator", "operator")];

#[derive(Clone, Debug, PartialEq)]
pub enum SettingKind {
    Bool,
    Choice(Vec<String>),
    /// Typed in a field: numbers, ports, limits, ratios and text.
    Field,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingRow {
    pub key: String,
    pub label: String,
    pub section: String,
    pub kind: SettingKind,
    pub value: String,
    pub live: bool,
    /// The end of "<label> is set by …": One Click 24 writes it, so it has no control.
    pub managed: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleRow {
    pub name: String,
    /// A switch; otherwise a whole number.
    pub on_off: bool,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub rules: Vec<RuleRow>,
    pub default_role: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimitRow {
    pub name: String,
    pub drain: String,
    pub bucket: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Extras {
    /// `None` when the world has no network limits file.
    pub limits: Option<Vec<LimitRow>>,
    pub words: Vec<String>,
    pub modules: Vec<(String, bool)>,
}

/// What the three reads answered; `Err` is why one could not be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsData {
    pub settings: Option<Result<Vec<SettingRow>, String>>,
    pub rules: Option<Result<Rules, String>>,
    pub extras: Option<Result<Extras, String>>,
}

/// What the person typed or picked and has not saved yet.
#[derive(Clone, Debug, Default)]
pub struct SettingsForm {
    pub fields: HashMap<String, TextEdit>,
    /// Switches and choices.
    pub picks: HashMap<String, String>,
    pub search: TextEdit,
    pub rules: HashMap<String, TextEdit>,
    pub drains: Vec<TextEdit>,
    pub buckets: Vec<TextEdit>,
    pub word: TextEdit,
    /// The content height of the last frame, for the scroll.
    height: f32,
}

fn text(j: &Json, key: &str) -> String {
    match j.get(key) {
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(other) => other.i64().map(|n| n.to_string()).unwrap_or_default(),
        None => String::new(),
    }
}

fn items(data: &Json, key: &str) -> Vec<Json> {
    match data.get(key) {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

pub fn read_settings(data: &Json) -> Vec<SettingRow> {
    items(data, "settings")
        .iter()
        .map(|j| SettingRow {
            key: text(j, "key"),
            label: text(j, "label"),
            section: text(j, "section"),
            kind: match text(j, "kind").as_str() {
                "bool" => SettingKind::Bool,
                "choice" => SettingKind::Choice(items(j, "choices").iter().filter_map(Json::str).map(String::from).collect()),
                _ => SettingKind::Field,
            },
            value: text(j, "value"),
            live: matches!(j.get("live"), Some(Json::Bool(true))),
            managed: j.get("managed").and_then(Json::str).map(String::from),
        })
        .collect()
}

pub fn read_rules(data: &Json) -> Rules {
    let rules = items(data, "rules").iter().map(|j| RuleRow { name: text(j, "name"), on_off: text(j, "kind") == "bool", value: text(j, "value") }).collect();
    Rules { rules, default_role: data.get("default_role").and_then(Json::str).map(String::from) }
}

pub fn read_extras(data: &Json) -> Extras {
    let limits = match data.get("limits") {
        Some(Json::Arr(groups)) => Some(
            groups
                .iter()
                .map(|g| LimitRow { name: text(g, "name"), drain: text(g, "drain"), bucket: g.get("bucket").and_then(Json::i64).and_then(|b| u32::try_from(b).ok()).unwrap_or(0) })
                .collect(),
        ),
        _ => None,
    };
    let words = items(data, "words").iter().filter_map(Json::str).map(String::from).collect();
    let modules = items(data, "modules").iter().map(|m| (text(m, "name"), matches!(m.get("on"), Some(Json::Bool(true))))).collect();
    Extras { limits, words, modules }
}

impl SettingsForm {
    /// Takes newly read settings. An edit is kept while its key's saved value is unchanged.
    pub fn load_settings(&mut self, old: Option<&[SettingRow]>, new: &[SettingRow]) {
        let before = |key: &str| old.and_then(|o| o.iter().find(|r| r.key == key)).map(|r| r.value.clone());
        let mut fields = HashMap::new();
        let mut picks = HashMap::new();
        for row in new.iter().filter(|r| r.managed.is_none()) {
            let same = before(&row.key).as_deref() == Some(row.value.as_str());
            match row.kind {
                SettingKind::Field => {
                    let edit = self.fields.remove(&row.key).filter(|_| same).unwrap_or_else(|| TextEdit::new(&row.value));
                    fields.insert(row.key.clone(), edit);
                }
                _ => {
                    let pick = self.picks.remove(&row.key).filter(|_| same).unwrap_or_else(|| row.value.clone());
                    picks.insert(row.key.clone(), pick);
                }
            }
        }
        self.fields = fields;
        self.picks = picks;
    }

    pub fn load_rules(&mut self, old: Option<&Rules>, new: &Rules) {
        let before = |name: &str| old.and_then(|o| o.rules.iter().find(|r| r.name == name)).map(|r| r.value.clone());
        let mut rules = HashMap::new();
        for rule in new.rules.iter().filter(|r| !r.on_off) {
            let same = before(&rule.name).as_deref() == Some(rule.value.as_str());
            let edit = self.rules.remove(&rule.name).filter(|_| same).unwrap_or_else(|| TextEdit::new(&rule.value));
            rules.insert(rule.name.clone(), edit);
        }
        self.rules = rules;
    }

    pub fn load_extras(&mut self, new: &Extras) {
        let limits = new.limits.as_deref().unwrap_or_default();
        self.drains = limits.iter().map(|l| TextEdit::new(&l.drain)).collect();
        self.buckets = limits.iter().map(|l| TextEdit::new(&l.bucket.to_string())).collect();
    }

    /// The changed keys in the file's order, and whether every one of them can be saved.
    fn changes(&self, rows: &[SettingRow]) -> (Vec<(String, String)>, bool) {
        let mut changes = Vec::new();
        let mut valid = true;
        for row in rows.iter().filter(|r| r.managed.is_none()) {
            let now = match row.kind {
                SettingKind::Field => self.fields.get(&row.key).map(|e| e.text.clone()),
                _ => self.picks.get(&row.key).cloned(),
            };
            if let Some(now) = now
                && now != row.value
            {
                valid &= check_value(&row.key, &now).is_ok();
                changes.push((row.key.clone(), now));
            }
        }
        (changes, valid)
    }
}

/// What the person asked for on the Settings tab.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsAction {
    Save(Vec<(String, String)>),
    Rule { name: String, value: String },
    DefaultRole(String),
    Limits(Vec<(String, u32)>),
    Words(Vec<String>),
    Modules(Vec<String>),
    Restart,
}

fn capital(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Splits a row into its label part and its control part.
fn split(row: Rect) -> (Rect, Rect) {
    let control_w = 400.0_f32.min(row.w * 0.6);
    (Rect::new(row.x, row.y, row.w - control_w - 12.0, ROW), Rect::new(row.right() - control_w, row.y, control_w, ROW))
}

fn label(ui: &mut Ui, rect: Rect, words: &str, color: crate::ui::theme::Color) {
    ui.shape(Shape::Text { rect, text: words.to_string(), style: TextStyle::new(16.0, color) });
}

fn note(ui: &mut Ui, area: &mut Rect, words: &str, color: crate::ui::theme::Color) {
    let rect = area.take_top(NOTE);
    ui.shape(Shape::Text { rect, text: words.to_string(), style: TextStyle::new(14.0, color) });
}

fn title(ui: &mut Ui, area: &mut Rect, words: &str) {
    area.take_top(GAP);
    ui.shape(Shape::Text { rect: area.take_top(TITLE), text: words.to_string(), style: TextStyle::new(20.0, TEXT).bold().shadowed() });
}

/// A switch at the right end of `control`.
fn switch_at(control: Rect) -> Rect {
    Rect::new(control.right() - 56.0, control.y + 6.0, 56.0, 32.0)
}

fn setting_row(ui: &mut Ui, area: &mut Rect, row: &SettingRow, form: &mut SettingsForm) {
    let (name, control) = split(area.take_top(ROW));
    let (mut name, control) = (name, control);
    if row.managed.is_none() && !row.live {
        let needs = name.take_right(110.0_f32.min(name.w * 0.45));
        ui.shape(Shape::Text { rect: needs, text: "Needs restart".into(), style: TextStyle::new(13.0, MUTED) });
    }
    label(ui, name, &row.label, TEXT);
    let key = format!("settings:{}", row.key);
    if let Some(by) = &row.managed {
        ui.shape(Shape::Text { rect: control, text: row.value.clone(), style: TextStyle::new(15.0, MUTED).aligned(Align::End) });
        note(ui, area, &format!("{} {by}", row.label), MUTED);
        return;
    }
    match &row.kind {
        SettingKind::Bool => {
            let pick = form.picks.entry(row.key.clone()).or_insert_with(|| row.value.clone());
            let mut on = pick == "true";
            if switch(ui, &key, switch_at(control), &mut on) {
                *pick = on.to_string();
            }
        }
        SettingKind::Choice(choices) if choices.len() <= 4 => {
            let pick = form.picks.entry(row.key.clone()).or_insert_with(|| row.value.clone());
            let gap = 6.0;
            let w = 92.0_f32.min((control.w - gap * (choices.len() as f32 - 1.0)) / choices.len() as f32);
            let mut x = control.right() - (w + gap) * choices.len() as f32 + gap;
            for choice in choices {
                let chosen = pick.eq_ignore_ascii_case(choice);
                let kind = if chosen { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("{key}:{choice}"), Rect::new(x, control.y + 4.0, w, 36.0), &capital(choice), kind, true) {
                    *pick = choice.clone();
                }
                x += w + gap;
            }
        }
        SettingKind::Choice(choices) => {
            let pick = form.picks.entry(row.key.clone()).or_insert_with(|| row.value.clone());
            let at = Rect::new(control.right() - 200.0, control.y + 4.0, 200.0, 36.0);
            if button(ui, &key, at, &capital(pick), ButtonKind::Stone, true) {
                open_menu(ui, &key);
            }
            let words: Vec<String> = choices.iter().map(|c| capital(c)).collect();
            let items: Vec<(&str, bool, ItemKind)> = words.iter().map(|w| (w.as_str(), true, ItemKind::Normal)).collect();
            if let Some(i) = menu(ui, &key, at, &items) {
                *pick = choices[i].clone();
            }
        }
        SettingKind::Field => {
            let edit = form.fields.entry(row.key.clone()).or_insert_with(|| TextEdit::new(&row.value));
            let w = 220.0_f32.min(control.w);
            field(ui, &key, Rect::new(control.right() - w, control.y + 4.0, w, 36.0), edit, &row.label);
            if edit.text != row.value
                && let Err(e) = check_value(&row.key, &edit.text)
            {
                let mut line = area.take_top(NOTE);
                line.take_left(line.w - control.w);
                ui.shape(Shape::Text { rect: line, text: e.to_string(), style: TextStyle::new(14.0, PROBLEM).aligned(Align::End) });
            }
        }
    }
}

fn rules_section(ui: &mut Ui, area: &mut Rect, rules: &Rules, form: &mut SettingsForm, stopped: bool, actions: &mut Vec<SettingsAction>) {
    for rule in &rules.rules {
        let (name, control) = split(area.take_top(ROW));
        label(ui, name, &rule.name, TEXT);
        let key = format!("settings:rule:{}", rule.name);
        if rule.on_off {
            let mut on = rule.value == "true";
            if switch(ui, &key, switch_at(control), &mut on) {
                actions.push(SettingsAction::Rule { name: rule.name.clone(), value: on.to_string() });
            }
        } else {
            let edit = form.rules.entry(rule.name.clone()).or_insert_with(|| TextEdit::new(&rule.value));
            let set = Rect::new(control.right() - 80.0, control.y + 4.0, 80.0, 36.0);
            field(ui, &key, Rect::new(set.x - 10.0 - 120.0, set.y, 120.0, 36.0), edit, "Number");
            let wanted = edit.text.trim().to_string();
            let ok = wanted.parse::<i32>().is_ok() && wanted != rule.value;
            if button(ui, &format!("{key}:set"), set, "Set", ButtonKind::Stone, ok) {
                actions.push(SettingsAction::Rule { name: rule.name.clone(), value: wanted });
            }
        }
    }
    let (name, control) = split(area.take_top(ROW));
    label(ui, name, "Role of new players (saved in the world)", TEXT);
    let w = 92.0_f32.min((control.w - 12.0) / 3.0);
    let mut x = control.right() - (w + 6.0) * 3.0 + 6.0;
    for (word, role) in ROLES {
        let chosen = rules.default_role.as_deref() == Some(role);
        let kind = if chosen { ButtonKind::Gold } else { ButtonKind::Stone };
        if button(ui, &format!("settings:role:{role}"), Rect::new(x, control.y + 4.0, w, 36.0), word, kind, stopped) && !chosen {
            actions.push(SettingsAction::DefaultRole(role.to_string()));
        }
        x += w + 6.0;
    }
    if !stopped {
        note(ui, area, "Stop the world to change it.", MUTED);
    }
}

fn limits_section(ui: &mut Ui, area: &mut Rect, limits: &[LimitRow], form: &mut SettingsForm, actions: &mut Vec<SettingsAction>) {
    note(ui, area, "Each group: drain rate (packets a second) and bucket size.", MUTED);
    let mut wanted = Vec::new();
    let mut valid = true;
    for (i, limit) in limits.iter().enumerate() {
        let (name, control) = split(area.take_top(ROW));
        label(ui, name, &limit.name, TEXT);
        let bucket = Rect::new(control.right() - 110.0, control.y + 4.0, 110.0, 36.0);
        let drain = Rect::new(bucket.x - 10.0 - 130.0, bucket.y, 130.0, 36.0);
        if let (Some(d), Some(b)) = (form.drains.get_mut(i), form.buckets.get_mut(i)) {
            field(ui, &format!("settings:drain:{i}"), drain, d, "Drain");
            field(ui, &format!("settings:bucket:{i}"), bucket, b, "Bucket");
            let rate = d.text.trim().to_string();
            valid &= rate.parse::<f64>().is_ok_and(|r| r.is_finite() && r > 0.0);
            let size = b.text.trim().parse::<u32>().ok().filter(|b| *b >= 1);
            valid &= size.is_some();
            wanted.push((rate, size.unwrap_or(0)));
        }
    }
    let changed = wanted.len() == limits.len() && wanted.iter().zip(limits).any(|((d, b), l)| *d != l.drain || *b != l.bucket);
    let row = area.take_top(ROW);
    if !valid {
        label(ui, row, "A drain rate is a number above 0; a bucket size is at least 1.", PROBLEM);
    }
    if button(ui, "settings:limits:save", Rect::new(row.right() - 140.0, row.y + 4.0, 140.0, 36.0), "Save limits", ButtonKind::Gold, changed && valid) {
        actions.push(SettingsAction::Limits(wanted));
    }
}

fn words_section(ui: &mut Ui, area: &mut Rect, words: &[String], form: &mut SettingsForm, actions: &mut Vec<SettingsAction>) {
    let row = area.take_top(ROW);
    let add = Rect::new(row.right() - 90.0, row.y + 4.0, 90.0, 36.0);
    let w = 320.0_f32.min(add.x - row.x - 12.0);
    field(ui, "settings:word", Rect::new(add.x - 12.0 - w, row.y + 4.0, w, 36.0), &mut form.word, "Find or add a word");
    ui.shape(Shape::Text { rect: Rect::new(row.x, row.y, (add.x - 24.0 - w - row.x).max(0.0), ROW), text: "Find or add a word".into(), style: TextStyle::new(16.0, TEXT) });
    let typed = form.word.text.trim().to_string();
    let known = words.iter().any(|w| w.eq_ignore_ascii_case(&typed));
    let ok = !typed.is_empty() && typed.chars().count() <= 64 && !known;
    if button(ui, "settings:word:add", add, "Add", ButtonKind::Stone, ok) {
        let mut all = words.to_vec();
        all.push(typed.clone());
        actions.push(SettingsAction::Words(all));
    }
    let wanted = typed.to_lowercase();
    let found: Vec<&String> = words.iter().filter(|w| w.to_lowercase().contains(&wanted)).collect();
    if words.is_empty() {
        note(ui, area, "No blocked words.", MUTED);
    }
    for word in found.iter().take(WORDS_SHOWN) {
        let row = area.take_top(ROW);
        label(ui, Rect::new(row.x, row.y, row.w - 120.0, ROW), word, TEXT);
        if button(ui, &format!("settings:word:{word}"), Rect::new(row.right() - 110.0, row.y + 4.0, 110.0, 36.0), "Remove", ButtonKind::Stone, true) {
            actions.push(SettingsAction::Words(words.iter().filter(|w| w != word).cloned().collect()));
        }
    }
    if found.len() > WORDS_SHOWN {
        note(ui, area, &format!("{} more. Type to find one.", found.len() - WORDS_SHOWN), MUTED);
    }
}

fn modules_section(ui: &mut Ui, area: &mut Rect, modules: &[(String, bool)], actions: &mut Vec<SettingsAction>) {
    for (name, on) in modules {
        let (label_at, control) = split(area.take_top(ROW));
        label(ui, label_at, name, TEXT);
        let mut flipped = *on;
        if switch(ui, &format!("settings:module:{name}"), switch_at(control), &mut flipped) {
            let list = modules.iter().filter(|(n, o)| if n == name { flipped } else { *o }).map(|(n, _)| n.clone()).collect();
            actions.push(SettingsAction::Modules(list));
        }
    }
}

fn read_state<T>(ui: &mut Ui, area: &mut Rect, part: Option<&Result<T, String>>) -> bool {
    match part {
        None => note(ui, area, "Reading…", MUTED),
        Some(Err(why)) => note(ui, area, why, PROBLEM),
        Some(Ok(_)) => return true,
    }
    false
}

/// The Settings tab. `restarting` is the seconds left before the world restarts to apply.
pub fn settings_tab(ui: &mut Ui, mut area: Rect, data: &SettingsData, form: &mut SettingsForm, world: &World, restarting: Option<u64>) -> Vec<SettingsAction> {
    let mut actions = Vec::new();
    if !world.pending.is_empty() {
        let mut bar = area.take_top(BAR);
        let go = bar.take_right(170.0);
        bar.take_right(12.0);
        label(ui, bar, &format!("Some changes need a restart: {}", world.pending.join(", ")), TEXT);
        match restarting {
            Some(left) => ui.shape(Shape::Text { rect: go, text: format!("Restarting in {left} s…"), style: TextStyle::new(16.0, TEXT).aligned(Align::End) }),
            None => {
                if button(ui, "settings:restart", Rect::new(go.x, go.y + 4.0, go.w, 40.0), "Restart to apply", ButtonKind::Gold, world.state == State::Running) {
                    actions.push(SettingsAction::Restart);
                }
            }
        }
    }
    let rows: &[SettingRow] = match &data.settings {
        Some(Ok(rows)) => rows,
        _ => &[],
    };
    let (changes, valid) = form.changes(rows);
    let mut bar = area.take_top(BAR);
    let save = bar.take_right(170.0);
    let count = match changes.len() {
        0 => String::new(),
        1 => "1 change".into(),
        n => format!("{n} changes"),
    };
    label(ui, bar, &count, TEXT);
    if button(ui, "settings:save", Rect::new(save.x, save.y + 4.0, save.w, 40.0), "Save changes", ButtonKind::Gold, !changes.is_empty() && valid) {
        actions.push(SettingsAction::Save(changes));
    }
    let stopped = matches!(world.state, State::Stopped | State::Failed);
    let height = form.height;
    scroll(ui, "world:settings", area, height, |ui, content| {
        // The height is last frame's, so lay out without its bound; only the scrollbar lags.
        let mut at = Rect::new(content.x, content.y, content.w, f32::MAX / 4.0);
        let top = at.y;
        let section_of = |row: &SettingRow| if SECTIONS.iter().any(|(w, _)| *w == row.section) { row.section.clone() } else { "advanced".to_string() };
        for (word, heading) in SECTIONS {
            if word == "advanced" {
                title(ui, &mut at, "Game rules");
                if read_state(ui, &mut at, data.rules.as_ref())
                    && let Some(Ok(rules)) = &data.rules
                {
                    rules_section(ui, &mut at, rules, form, stopped, &mut actions);
                }
            }
            title(ui, &mut at, heading);
            if !read_state(ui, &mut at, data.settings.as_ref()) {
                continue;
            }
            let mut wanted = String::new();
            if word == "advanced" {
                let row = at.take_top(ROW);
                let w = 320.0_f32.min(row.w);
                field(ui, "settings:search", Rect::new(row.x, row.y + 4.0, w, 36.0), &mut form.search, "Search advanced settings");
                wanted = form.search.text.trim().to_lowercase();
            }
            for row in rows.iter().filter(|r| section_of(r) == word) {
                if !wanted.is_empty() && !row.key.to_lowercase().contains(&wanted) && !row.label.to_lowercase().contains(&wanted) {
                    continue;
                }
                setting_row(ui, &mut at, row, form);
            }
        }
        title(ui, &mut at, "Network limits");
        if read_state(ui, &mut at, data.extras.as_ref())
            && let Some(Ok(extras)) = &data.extras
        {
            match &extras.limits {
                Some(limits) => limits_section(ui, &mut at, limits, form, &mut actions),
                None => note(ui, &mut at, "This world has no network limits file.", MUTED),
            }
            title(ui, &mut at, "Blocked words");
            words_section(ui, &mut at, &extras.words, form, &mut actions);
            title(ui, &mut at, "Script modules");
            modules_section(ui, &mut at, &extras.modules, &mut actions);
        }
        form.height = at.y - top + GAP;
    });
    actions
}
