//! World names: what a person may type, and what goes into `level-name` and folder names.

use crate::error::{Error, Result};

const LONGEST: usize = 40;
const NOT_ALLOWED: [char; 10] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|', ','];
const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// The trimmed name, or why it cannot be a world's name. A name is also a folder name and the
/// server's `level-name`; a comma would break the file list of a running backup.
pub fn check_world_name(name: &str) -> Result<String> {
    let name = name.trim();
    let invalid = |why: &str| Err(Error::Invalid(format!("{why} Choose another name.")));
    if name.is_empty() {
        return invalid("The name is empty.");
    }
    if name.chars().count() > LONGEST {
        return invalid(&format!("The name is longer than {LONGEST} letters."));
    }
    if let Some(c) = name.chars().find(|c| NOT_ALLOWED.contains(c) || c.is_control()) {
        let shown = if c.is_control() { "a control character".to_string() } else { format!("\"{c}\"") };
        return invalid(&format!("A name cannot have {shown} in it."));
    }
    if name.ends_with('.') {
        return invalid("A name cannot end with a dot.");
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0");
    if RESERVED.contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return invalid(&format!("Windows keeps the name {name} for itself."));
    }
    Ok(name.to_string())
}

/// What goes into `level-name` and the world's folder name: the checked name when it has only
/// English letters, digits and signs; otherwise `world-<id>`. Whether BDS opens a non-English
/// level folder is not proven, so such a name lives only in the config.
pub fn level_name(checked: &str, id: &str) -> String {
    if checked.is_ascii() { checked.to_string() } else { format!("world-{id}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_names_are_checked() {
        let long = "x".repeat(41);
        for bad in ["", "  ", ".", "..", "a/b", "a\\b", "CON", "con", "lpt1.txt", "Com9", "end.", "a,b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a|b", long.as_str(), "a\u{7}b"] {
            assert!(check_world_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_world_name("  عالم الأصدقاء ").unwrap(), "عالم الأصدقاء");
        assert_eq!(check_world_name("Mountainvalley 2").unwrap(), "Mountainvalley 2");
        assert_eq!(check_world_name(&"x".repeat(40)).unwrap().chars().count(), 40);
        assert_eq!(check_world_name("Console").unwrap(), "Console");
    }

    #[test]
    fn level_name_is_the_checked_name_in_english_letters_only() {
        assert_eq!(level_name("Mountainvalley", "a1"), "Mountainvalley");
        assert_eq!(level_name("My World 2", "a1"), "My World 2");
        assert_eq!(level_name("عالم", "a1"), "world-a1");
        assert_eq!(level_name("Café", "b2"), "world-b2");
    }
}
