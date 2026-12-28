//! The languages of the interface. The English text in the code is the key, and `zh.toml` has the
//! Chinese one for it. What has none there shows in English.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

const ZH: &str = include_str!("zh.toml");

/// English until the app says otherwise, so tests don't depend on the computer they run on.
static CHINESE: AtomicBool = AtomicBool::new(false);
static TABLE: LazyLock<HashMap<&str, &str>> =
    LazyLock::new(|| read(ZH).filter(|(_, text)| !text.is_empty()).collect());

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    /// Simplified Chinese.
    Chinese,
}

impl Language {
    /// The one for the languages a system is set to, the preferred one first. Traditional Chinese
    /// is a language of its own, which there is no table for.
    pub fn of_system(tags: &[impl AsRef<str>]) -> Language {
        let Some(first) = tags.first() else {
            return Language::English;
        };
        let tag = first.as_ref().to_lowercase().replace('_', "-");
        let mut parts = tag.split('-');
        let chinese = parts.next() == Some("zh");
        let rest: Vec<&str> = parts.collect();
        let simplified = match rest.as_slice() {
            [] => true,
            // The script counts more than the country: zh-Hans-HK is Simplified.
            parts if parts.contains(&"hans") => true,
            parts if parts.contains(&"hant") => false,
            parts => parts.contains(&"cn") || parts.contains(&"sg"),
        };
        match chinese && simplified {
            true => Language::Chinese,
            false => Language::English,
        }
    }

    /// Its BCP 47 tag, for choosing fonts.
    pub fn tag(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Chinese => "zh-Hans",
        }
    }
}

/// Sets the language for everything that is drawn or said from now on.
pub fn set(language: Language) {
    CHINESE.store(language == Language::Chinese, Ordering::Relaxed);
}

pub fn language() -> Language {
    match CHINESE.load(Ordering::Relaxed) {
        true => Language::Chinese,
        false => Language::English,
    }
}

/// Tells a process that Lux starts for itself which language it is in, by its tag.
pub const VARIABLE: &str = "LUX_LANGUAGE";

pub fn set_from_parent() {
    if std::env::var(VARIABLE).is_ok_and(|tag| tag == Language::Chinese.tag()) {
        set(Language::Chinese);
    }
}

/// The Chinese for an English text, whatever language is set.
pub fn chinese(text: &str) -> Option<&'static str> {
    TABLE.get(text).copied()
}

/// What to show for `text` in place of it.
pub fn translated(text: &str) -> Option<&'static str> {
    match language() {
        Language::English => None,
        Language::Chinese => chinese(text),
    }
}

/// `text` in the language of the interface.
pub fn t(text: &str) -> &str {
    translated(text).unwrap_or(text)
}

/// The same for a text that means different things in different places. The table has it as
/// `place|text`.
pub fn t_in(place: &str, text: &'static str) -> &'static str {
    match language() {
        Language::English => text,
        Language::Chinese => chinese(&format!("{place}|{text}")).unwrap_or(text),
    }
}

/// Marks a text that is translated later, where `t` gets it from a variable.
pub const fn later(text: &'static str) -> &'static str {
    text
}

/// A text with values in it: `tf!("Delete {name}?", name)`, or `name = host.title()`. The places
/// have names, so that a translation can have them in another order.
#[macro_export]
macro_rules! tf {
    ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        match $crate::translated($text) {
            Some(text) => $crate::fill(
                text,
                &[$((stringify!($name), &$crate::tf!(@ $name $($value)?))),+],
            ),
            None => format!($text, $($name = $crate::tf!(@ $name $($value)?)),+),
        }
    };
    (@ $name:ident) => { $name };
    (@ $name:ident $value:expr) => { $value };
}

/// Puts values in the places of a text. What a value has in braces stays as it is.
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let place = after.split_once('}').and_then(|(name, behind)| {
            let value = values.iter().find(|(n, _)| *n == name)?;
            Some((value.1, behind))
        });
        match place {
            Some((value, behind)) => {
                out.push_str(&value.to_string());
                rest = behind;
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out + rest
}

/// The lines `"English" = "Chinese"` of a table. Everything else in it is for people.
fn read(table: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    table.lines().filter_map(|line| {
        let (key, text) = line.strip_prefix('"')?.split_once("\" = \"")?;
        Some((plain(key), plain(text.trim_end().strip_suffix('"')?)))
    })
}

fn plain(text: &'static str) -> &'static str {
    match text.contains('\\') {
        // Kept for as long as the program runs, like the rest of the table.
        true => unescaped(text).leak(),
        false => text,
    }
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
