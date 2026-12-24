//! Settings that are saved together: each one as a row, and what the person changed so far.

use super::words::{list, plain, text, texts as words_of, title};
use super::{texts, view};
use oc24::json::Json;
use std::collections::HashMap;

/// One setting of the server.
#[derive(Default)]
pub struct Setting {
    pub key: String,
    pub section: String,
    pub label: String,
    /// bool, choice, int, port, limit, number, ratio or text.
    pub kind: String,
    pub value: String,
    pub choices: Vec<String>,
    pub note: String,
    /// Why the person cannot change it; empty when they can.
    pub managed: String,
    pub min: Option<i64>,
    pub max: Option<i64>,
}

impl Setting {
    fn from_json(data: &Json) -> Setting {
        let key = text(data, "key");
        let label = Some(text(data, "label")).filter(|l| !l.is_empty()).unwrap_or_else(|| key.clone());
        Setting {
            section: text(data, "section"),
            label,
            kind: text(data, "kind"),
            value: data.get("value").map(plain).unwrap_or_default(),
            choices: words_of(data, "choices"),
            note: text(data, "note"),
            managed: text(data, "managed"),
            min: data.get("min").and_then(Json::i64),
            max: data.get("max").and_then(Json::i64),
            key,
        }
    }

    /// The settings of a world, from the engine's answer.
    pub fn list(data: &Json) -> Vec<Setting> {
        list(data, "settings").iter().map(Setting::from_json).collect()
    }
}

#[derive(Default)]
pub struct Form {
    /// What is saved.
    saved: HashMap<String, String>,
    /// What the person changed, in that order.
    changed: Vec<(String, String)>,
}

impl Form {
    /// The settings as they are saved now. What the person changed stays changed.
    pub fn start(&mut self, settings: &[Setting]) {
        self.saved = settings.iter().map(|s| (s.key.clone(), s.value.clone())).collect();
        self.changed.retain(|(key, value)| self.saved.get(key).is_some_and(|saved| saved != value));
    }

    pub fn edit(&mut self, key: &str, value: &str) {
        self.changed.retain(|(changed, _)| changed != key);
        if self.saved.get(key).is_some_and(|saved| saved != value) {
            self.changed.push((key.to_string(), value.to_string()));
        }
    }

    pub fn is_dirty(&self) -> bool {
        !self.changed.is_empty()
    }

    pub fn changes(&self) -> Vec<(String, String)> {
        self.changed.clone()
    }

    /// These changes are saved now.
    pub fn done(&mut self, changes: &[(String, String)]) {
        self.changed.retain(|change| !changes.contains(change));
    }

    pub fn discard(&mut self) {
        self.changed.clear();
    }

    /// The setting as a row: a switch, a list, a number or text.
    pub fn row(&self, setting: &Setting) -> view::FieldView {
        let value = self.changed.iter().find(|(key, _)| *key == setting.key).map_or(&setting.value, |(_, value)| value);
        let kind = match setting.kind.as_str() {
            "bool" => "switch",
            "choice" => "choice",
            "int" | "port" => "number",
            "limit" | "number" | "ratio" => "decimal",
            _ => "text",
        };
        let is_managed = !setting.managed.is_empty();
        let whole = |number: Option<i64>, usual: i32| number.and_then(|n| i32::try_from(n).ok()).unwrap_or(usual);
        view::FieldView {
            key: setting.key.as_str().into(),
            label: setting.label.as_str().into(),
            note: if is_managed { format!("{} {}", setting.label, setting.managed).into() } else { setting.note.as_str().into() },
            kind: kind.into(),
            value: value.as_str().into(),
            index: setting.choices.iter().position(|choice| choice == value).map_or(-1, |at| at as i32),
            choices: texts(&setting.choices),
            words: texts(setting.choices.iter().map(|choice| title(choice))),
            off: is_managed,
            min: whole(setting.min, 0),
            max: whole(setting.max, i32::MAX),
        }
    }
}
