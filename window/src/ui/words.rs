//! Values as the words and numbers the window shows, and values out of the engine's answers.

use oc24::json::Json;

/// The text under `key`; empty when there is none.
pub fn text(data: &Json, key: &str) -> String {
    data.get(key).and_then(Json::str).unwrap_or_default().to_string()
}

/// The text under `key`; `None` for null and for empty text.
pub fn some_text(data: &Json, key: &str) -> Option<String> {
    Some(text(data, key)).filter(|t| !t.is_empty())
}

pub fn flag(data: &Json, key: &str) -> bool {
    data.get(key).and_then(Json::bool).unwrap_or(false)
}

/// The whole number under `key`, also when it comes as text; 0 when there is none.
pub fn number(data: &Json, key: &str) -> i64 {
    match data.get(key) {
        Some(Json::Num(digits) | Json::Str(digits)) => digits.parse().unwrap_or(0),
        _ => 0,
    }
}

/// The list under `key`; empty when there is none.
pub fn list<'a>(data: &'a Json, key: &str) -> &'a [Json] {
    match data.get(key) {
        Some(Json::Arr(items)) => items,
        _ => &[],
    }
}

/// The texts of the list under `key`.
pub fn texts(data: &Json, key: &str) -> Vec<String> {
    list(data, key).iter().filter_map(Json::str).map(str::to_string).collect()
}

/// Text, a number or a yes-or-no as plain words.
pub fn plain(value: &Json) -> String {
    match value {
        Json::Str(text) => text.clone(),
        Json::Null => String::new(),
        other => other.to_string(),
    }
}

/// A number with a fraction, such as a slider's value.
pub fn decimal(value: Option<&Json>) -> f64 {
    match value {
        Some(Json::Num(digits)) => digits.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// `max-players` as `Max players`.
pub fn title(word: &str) -> String {
    let words = word.replace(['-', '_'], " ");
    let mut letters = words.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// The letter that stands for a player or an account without a picture.
pub fn letter(name: &str) -> String {
    name.trim().chars().next().map_or_else(|| "?".to_string(), |c| c.to_uppercase().collect())
}

/// ["a", "b", "c"] as words: a, b and c.
pub fn word_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// The name of a file without its folder and its ending.
pub fn stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(at) if at + 1 < name.len() => name[..at].to_string(),
        _ => name.to_string(),
    }
}

/// `1.26.70.3` as people know it: `1.26.70`.
pub fn short_version(version: &str) -> String {
    version.split('.').take(3).collect::<Vec<_>>().join(".")
}

/// True when version `a` is newer than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |version: &str| version.split('.').map(|p| p.parse().unwrap_or(0)).collect::<Vec<u64>>();
    let (a, b) = (parts(a), parts(b));
    let part = |version: &[u64], at: usize| version.get(at).copied().unwrap_or(0);
    let length = a.len().max(b.len());
    (0..length).map(|at| part(&a, at)).gt((0..length).map(|at| part(&b, at)))
}

/// A file's size.
pub fn bytes(count: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if unit > 1 { 1 } else { 0 };
    format!("{value:.digits$} {}", UNITS[unit])
}

/// 1234567 as 1.2M.
pub fn count(number: i64) -> String {
    let short = |value: f64, sign: &str| {
        let digits = format!("{value:.1}");
        format!("{}{sign}", digits.strip_suffix(".0").unwrap_or(&digits))
    };
    match number {
        1_000_000.. => short(number as f64 / 1e6, "M"),
        1_000.. => short(number as f64 / 1e3, "K"),
        _ => number.to_string(),
    }
}

/// A backup's name (2026-12-19_1501) as words: 19 Dec 2026, 15:01.
pub fn when(name: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let digits = |from: usize, to: usize| name.get(from..to).filter(|t| t.bytes().all(|b| b.is_ascii_digit()));
    let marks = name.get(4..5) == Some("-") && name.get(7..8) == Some("-") && name.get(10..11) == Some("_");
    let parts = (digits(0, 4), digits(5, 7), digits(8, 10), digits(11, 13), digits(13, 15));
    let (true, (Some(year), Some(month), Some(day), Some(hour), Some(minute))) = (marks, parts) else { return name.to_string() };
    let month = month.parse::<usize>().ok().and_then(|m| MONTHS.get(m.checked_sub(1)?));
    match month {
        Some(month) => format!("{} {month} {year}, {hour}:{minute}", day.trim_start_matches('0')),
        None => name.to_string(),
    }
}
