//! The game's text language and gi-dlss's own strings in it.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

const STRINGS: &str = include_str!("../locale/strings.toml");
/// Table per game language value (DCIIBLHGNIN); 0 is LanguageNone.
const CODES: [&str; 16] = ["en", "en", "zh-cn", "zh-tw", "fr", "de", "es", "pt", "ru", "ja", "ko", "th", "vi", "id", "tr", "it"];
const ENGLISH: u8 = 1;

type Tables = HashMap<String, HashMap<String, String>>;

static TABLES: OnceLock<Tables> = OnceLock::new();
static ADDRESS: AtomicUsize = AtomicUsize::new(0);
static LANG: AtomicU8 = AtomicU8::new(ENGLISH);
static WARNED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang(u8);

impl Lang {
    /// Anything outside 1..=15 is English: the class is not initialised yet, or a newer value.
    fn from_game(value: i32) -> Self {
        match u8::try_from(value) {
            Ok(value @ 1..=15) => Lang(value),
            _ => Lang(ENGLISH),
        }
    }

    pub fn code(self) -> &'static str {
        CODES[self.0 as usize]
    }
}

impl Default for Lang {
    fn default() -> Self {
        Lang(ENGLISH)
    }
}

/// `text_language` is the absolute address of the game's language static; None stays English.
pub fn init(text_language: Option<usize>) {
    ADDRESS.store(text_language.unwrap_or(0), Ordering::Relaxed);
}

/// Reads the game's language; Some when it changed since the last poll.
pub fn poll() -> Option<Lang> {
    let address = ADDRESS.load(Ordering::Relaxed);
    if address == 0 {
        return None;
    }
    let lang = Lang::from_game(unsafe { std::ptr::read_volatile(address as *const i32) });
    (LANG.swap(lang.0, Ordering::Relaxed) != lang.0).then_some(lang)
}

pub fn current() -> Lang {
    Lang(LANG.load(Ordering::Relaxed))
}

fn tables() -> &'static Tables {
    TABLES.get_or_init(|| {
        toml::from_str(STRINGS).unwrap_or_else(|error| {
            crate::error!("locale: strings.toml: {error}");
            Tables::new()
        })
    })
}

fn lookup(lang: Lang, id: &'static str) -> &'static str {
    let tables = tables();
    let found = [lang.code(), "en"].into_iter().find_map(|code| tables.get(code)?.get(id));
    match found {
        Some(text) => text,
        None => {
            if !WARNED.swap(true, Ordering::Relaxed) {
                crate::warn!("locale: no string {id}");
            }
            id
        }
    }
}

/// The string for `id` in the game's language, else English, else the id itself.
pub fn tr(id: &'static str) -> &'static str {
    lookup(current(), id)
}

/// `tr` with each `{name}` replaced in one pass, so a value is never expanded again.
pub fn fmt(id: &'static str, args: &[(&str, &dyn Display)]) -> String {
    fill(tr(id), args)
}

fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let arg = after.find('}').and_then(|end| Some((args.iter().find(|(name, _)| *name == &after[..end])?.1, end)));
        match arg {
            Some((value, end)) => {
                out.push_str(&value.to_string());
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
pub(crate) fn english_ids() -> std::collections::BTreeSet<&'static str> {
    tables()["en"].keys().map(String::as_str).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name)).collect()
    }

    #[test]
    fn every_language_has_a_table() {
        let codes: BTreeSet<&str> = CODES[1..].iter().copied().collect();
        let tables: BTreeSet<&str> = tables().keys().map(String::as_str).collect();
        assert_eq!(tables, codes);
    }

    #[test]
    fn every_language_has_exactly_the_english_ids() {
        let english = english_ids();
        for (code, table) in tables() {
            let ids: BTreeSet<&str> = table.keys().map(String::as_str).collect();
            assert_eq!(ids, english, "{code}");
        }
    }

    #[test]
    fn placeholders_match_english() {
        let english = &tables()["en"];
        for (code, table) in tables() {
            for (id, text) in table {
                assert_eq!(placeholders(text), placeholders(&english[id]), "{code}.{id}");
            }
        }
    }

    #[test]
    fn no_value_is_empty() {
        for (code, table) in tables() {
            for (id, text) in table {
                assert!(!text.trim().is_empty(), "{code}.{id}");
            }
        }
    }

    #[test]
    fn english_captions_are_title_case() {
        const MINOR: [&str; 9] = ["a", "an", "and", "at", "by", "for", "in", "of", "to"];
        let captions = ["group_", "row_", "opt_"];
        for (id, text) in &tables()["en"] {
            if !captions.iter().any(|prefix| id.starts_with(prefix)) {
                continue;
            }
            for (i, word) in text.split_whitespace().enumerate() {
                let word = word.trim_start_matches(['(', '"']);
                let lower = word.chars().next().is_some_and(char::is_lowercase);
                assert!(!lower || (i > 0 && MINOR.contains(&word)), "en.{id} = {text:?}");
            }
        }
    }

    #[test]
    fn unknown_languages_and_ids_fall_back() {
        assert_eq!(Lang::from_game(0), Lang(ENGLISH));
        assert_eq!(Lang::from_game(16), Lang(ENGLISH));
        assert_eq!(Lang::from_game(-1), Lang(ENGLISH));
        assert_eq!(lookup(Lang::from_game(16), "row_upscaler"), "Upscaler");
        assert_eq!(lookup(Lang::from_game(2), "row_frame_generation"), "帧生成");
        assert_eq!(Lang::from_game(14).code(), "tr");
        assert_eq!(lookup(Lang::from_game(1), "no_such_id"), "no_such_id");
    }

    #[test]
    fn fill_replaces_every_placeholder_once() {
        for (code, table) in tables() {
            for (id, text) in table {
                let args: Vec<(&str, &dyn Display)> = placeholders(text).into_iter().map(|name| (name, &"v" as &dyn Display)).collect();
                assert!(!fill(text, &args).contains('{'), "{code}.{id}");
            }
        }
        assert_eq!(fill("{status} (x{set})", &[("status", &"{set}"), ("set", &4)]), "{set} (x4)");
        assert_eq!(fill("a {b", &[]), "a {b");
    }
}
