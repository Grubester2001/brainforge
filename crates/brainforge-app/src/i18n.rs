//! Translations of interface text.
//!
//! Interface text is written in English in the code and passed through [`t`], which
//! returns the translation from the active [`Catalog`] or the English text itself. A
//! translation is a TOML file in `<settings folder>/locales/<code>.toml`:
//!
//! ```toml
//! name = "Deutsch"
//!
//! [messages]
//! "Settings" = "Einstellungen"
//! "Also used by: {commands}" = "Auch verwendet von: {commands}"
//! ```

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

use serde::Deserialize;

/// The active translations; `None` shows English. A `static` with `RwLock` is shared
/// by every thread: many readers at once, one writer when the language changes.
static CATALOG: RwLock<Option<Catalog>> = RwLock::new(None);

/// True while a catalog is active, so English text skips the lock entirely.
static TRANSLATING: AtomicBool = AtomicBool::new(false);

/// Every translated string handed out so far. [`t`] returns `&'static str` so labels
/// need no allocation each frame; translations are therefore kept for the rest of the
/// run, and each distinct text is kept only once however often languages change.
static INTERNED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

/// A translation file as written on disk.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Locale {
    /// Language name shown in the language menu, in that language.
    pub name: String,
    /// English text to translated text.
    #[serde(default)]
    pub messages: HashMap<String, String>,
}

/// Translations ready for lookup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    messages: HashMap<&'static str, &'static str>,
}

impl Catalog {
    /// Prepare `locale` for lookup.
    ///
    /// # Arguments
    ///
    /// * `locale` - A parsed translation file
    pub fn new(locale: &Locale) -> Self {
        let mut interned = INTERNED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut intern = |text: &str| -> &'static str {
            if let Some(known) = interned.get(text) {
                return known;
            }
            // `Box::leak` gives up ownership so the string lives until the app exits.
            let leaked: &'static str = Box::leak(text.into());
            interned.insert(leaked);
            leaked
        };
        let messages = locale
            .messages
            .iter()
            .map(|(english, translated)| (intern(english), intern(translated)))
            .collect();
        Self { messages }
    }

    /// The translation of `english`, if there is one.
    ///
    /// # Arguments
    ///
    /// * `english` - Text as written in the code
    pub fn lookup(&self, english: &str) -> Option<&'static str> {
        self.messages.get(english).copied()
    }
}

/// Make `catalog` the active translations, or go back to English with `None`.
///
/// # Arguments
///
/// * `catalog` - Translations to use from now on
pub fn install(catalog: Option<Catalog>) {
    TRANSLATING.store(catalog.is_some(), Ordering::Release);
    // A panic while the lock was held cannot leave a half-written `Option`, so a
    // poisoned lock is still safe to use.
    *CATALOG
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = catalog;
}

/// `english` in the active language.
///
/// # Arguments
///
/// * `english` - Interface text as written in the code
///
/// # Returns
///
/// The translation, or `english` if there is none
///
/// # Examples
///
/// ```
/// use brainforge_app::i18n::t;
///
/// assert_eq!(t("Settings"), "Settings");
/// ```
pub fn t(english: &'static str) -> &'static str {
    if !TRANSLATING.load(Ordering::Acquire) {
        return english;
    }
    CATALOG
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|catalog| catalog.lookup(english))
        .unwrap_or(english)
}

/// `english` in the active language with each `{name}` replaced by its value.
///
/// # Arguments
///
/// * `english` - Interface text with `{name}` placeholders
/// * `values` - Placeholder names and their values
///
/// # Examples
///
/// ```
/// use brainforge_app::i18n::tf;
///
/// assert_eq!(tf("{count} notes", &[("count", "3")]), "3 notes");
/// ```
pub fn tf(english: &'static str, values: &[(&str, &str)]) -> String {
    fill(t(english), values)
}

/// `template` with each `{name}` replaced by its value; unknown names stay as they are.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        filled.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            values
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value, close))
        });
        match value {
            Some((value, close)) => {
                filled.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                filled.push('{');
                rest = after;
            }
        }
    }
    filled.push_str(rest);
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn german() -> Locale {
        toml::from_str(
            "name = \"Deutsch\"\n[messages]\n\"Settings\" = \"Einstellungen\"\n\
             \"{count} notes\" = \"{count} Notizen\"\n",
        )
        .unwrap()
    }

    #[test]
    fn catalogs_translate_known_text_only() {
        let catalog = Catalog::new(&german());

        assert_eq!(catalog.lookup("Settings"), Some("Einstellungen"));
        assert_eq!(catalog.lookup("Hotkeys"), None);
    }

    #[test]
    fn interned_text_is_shared_between_catalogs() {
        let first = Catalog::new(&german()).lookup("Settings").unwrap();
        let second = Catalog::new(&german()).lookup("Settings").unwrap();

        // Same address: the second catalog reused the first one's string.
        assert!(std::ptr::eq(first, second));
    }

    #[test]
    fn placeholders_are_filled_and_unknown_ones_kept() {
        assert_eq!(
            fill("{a} and {b} or {c", &[("a", "1"), ("b", "2")]),
            "1 and 2 or {c"
        );
        assert_eq!(fill("{x}{x}", &[("x", "é")]), "éé");
        assert_eq!(fill("{unknown}", &[]), "{unknown}");
    }

    #[test]
    fn english_is_returned_without_a_catalog() {
        assert_eq!(t("Settings"), "Settings");
        assert_eq!(tf("{count} notes", &[("count", "2")]), "2 notes");
    }
}
