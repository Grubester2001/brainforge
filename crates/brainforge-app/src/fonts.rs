//! Interface, note text and monospace fonts picked from the fonts installed on the
//! system.
//!
//! Reading the system font list takes a noticeable fraction of a second, so it happens
//! on a background thread, only once, and only when a custom font is chosen or the
//! font menus are first shown. egui's built-in fonts stay behind every chosen font as
//! fallbacks for characters the chosen font lacks.

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, LazyLock, OnceLock};

use egui::{Context, FontData, FontDefinitions, FontFamily, Id};
use fontdb::{Database, Family, Query};
use serde::{Deserialize, Serialize};

/// The egui font family used for note text, so it can differ from the interface font.
static TEXT_FAMILY: LazyLock<FontFamily> =
    LazyLock::new(|| FontFamily::Name("brainforge-text".into()));

/// Marks, in the egui context's data, that the text family has been installed.
fn installed_id() -> Id {
    Id::unique("brainforge-text-family")
}

/// Font families chosen by the user; `None` keeps egui's built-in font.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FontChoice {
    /// Menus, panels and buttons.
    pub interface: Option<String>,
    /// Note text in the editor and the reading view.
    pub text: Option<String>,
    /// Code blocks and inline code.
    pub monospace: Option<String>,
}

impl FontChoice {
    /// True if no custom font is chosen.
    pub fn is_default(&self) -> bool {
        self.interface.is_none() && self.text.is_none() && self.monospace.is_none()
    }

    /// This choice with every font that `over` sets replaced by it (a theme's fonts
    /// win over the user's own).
    ///
    /// # Arguments
    ///
    /// * `over` - Fonts that take precedence
    pub fn overlay(&self, over: &Self) -> Self {
        // `Option::or` keeps the first value that is `Some`; `.clone()` copies the
        // strings because both choices stay in use.
        Self {
            interface: over.interface.clone().or_else(|| self.interface.clone()),
            text: over.text.clone().or_else(|| self.text.clone()),
            monospace: over.monospace.clone().or_else(|| self.monospace.clone()),
        }
    }

    /// Each chosen family with the egui family it goes first in.
    fn slots(&self) -> [(Option<&str>, FontFamily); 3] {
        [
            (self.interface.as_deref(), FontFamily::Proportional),
            (self.text.as_deref(), TEXT_FAMILY.clone()),
            (self.monospace.as_deref(), FontFamily::Monospace),
        ]
    }
}

/// The egui font family for note text: the chosen text font once fonts were installed
/// with [`SystemFonts::apply`], otherwise the interface font.
///
/// # Arguments
///
/// * `ctx` - The egui context
pub fn text_family(ctx: &Context) -> FontFamily {
    if ctx.data(|data| data.get_temp::<bool>(installed_id()).unwrap_or(false)) {
        TEXT_FAMILY.clone()
    } else {
        FontFamily::Proportional
    }
}

/// egui's built-in fonts plus the chosen system fonts in front of them.
///
/// A family that cannot be found in `database` (or no database at all) keeps the
/// built-in font.
///
/// # Arguments
///
/// * `choice` - Chosen families
/// * `database` - System fonts, if loaded
///
/// # Returns
///
/// Definitions that always include the note text family
pub fn definitions(choice: &FontChoice, database: Option<&Database>) -> FontDefinitions {
    let mut definitions = FontDefinitions::default();
    // The text family starts as a copy of the built-in proportional fonts, before the
    // interface font is put in front of those.
    let proportional = definitions
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    definitions
        .families
        .insert(TEXT_FAMILY.clone(), proportional);
    let Some(database) = database else {
        return definitions;
    };
    for (name, family) in choice.slots() {
        let Some(name) = name else { continue };
        let key = format!("system:{name}");
        if !definitions.font_data.contains_key(&key) {
            let Some(data) = face_data(database, name) else {
                tracing::warn!(font = name, "font family not found");
                continue;
            };
            definitions.font_data.insert(key.clone(), Arc::new(data));
        }
        definitions
            .families
            .entry(family)
            .or_default()
            .insert(0, key);
    }
    definitions
}

/// The regular face of `family`, copied out of the font file.
fn face_data(database: &Database, family: &str) -> Option<FontData> {
    let id = database.query(&Query {
        families: &[Family::Name(family)],
        ..Query::default()
    })?;
    database.with_face_data(id, |bytes, index| FontData {
        index,
        ..FontData::from_owned(bytes.to_vec())
    })
}

/// The system font database and its family names, loaded once.
struct Library {
    database: Database,
    /// Family names, sorted and without duplicates.
    families: Vec<String>,
}

impl Library {
    fn new(database: Database) -> Self {
        // A `BTreeSet` sorts and removes duplicates (one family has many faces).
        let families: BTreeSet<&str> = database
            .faces()
            .filter_map(|face| face.families.first())
            .map(|(name, _language)| name.as_str())
            .collect();
        let families = families.into_iter().map(str::to_owned).collect();
        Self { database, families }
    }

    fn system() -> Self {
        let mut database = Database::new();
        database.load_system_fonts();
        Self::new(database)
    }
}

/// Loads system fonts in the background and installs chosen fonts into egui.
pub struct SystemFonts {
    /// Filled once by whichever background job needs it first; `Arc` shares it with
    /// those threads.
    library: Arc<OnceLock<Library>>,
    /// True once a job that loads the library was started.
    loading: bool,
    /// Definitions being built for the latest [`SystemFonts::apply`].
    pending: Option<Receiver<FontDefinitions>>,
}

impl Default for SystemFonts {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemFonts {
    /// Nothing loaded yet.
    pub fn new() -> Self {
        Self {
            library: Arc::new(OnceLock::new()),
            loading: false,
            pending: None,
        }
    }

    /// Use `database` instead of the system fonts (tests).
    ///
    /// # Arguments
    ///
    /// * `database` - Fonts to offer
    pub fn with_database(database: Database) -> Self {
        let library = OnceLock::new();
        // `set` only fails if the cell is already full, which a new cell is not.
        let _ = library.set(Library::new(database));
        Self {
            library: Arc::new(library),
            loading: true,
            pending: None,
        }
    }

    /// Installed font families, or `None` while they load (loading starts on the
    /// first call, and the UI repaints when it ends).
    ///
    /// # Arguments
    ///
    /// * `ctx` - The egui context
    pub fn families(&mut self, ctx: &Context) -> Option<&[String]> {
        if self.library.get().is_none() && !self.loading {
            self.loading = true;
            let library = Arc::clone(&self.library);
            let ctx = ctx.clone();
            spawn(move || {
                library.get_or_init(Library::system);
                ctx.request_repaint();
            });
        }
        self.library
            .get()
            .map(|library| library.families.as_slice())
    }

    /// Use `choice` for egui's fonts. With built-in fonts only this applies at once;
    /// otherwise the fonts are read in the background and installed by a later
    /// [`SystemFonts::poll`].
    ///
    /// # Arguments
    ///
    /// * `choice` - Chosen families
    /// * `ctx` - The egui context
    pub fn apply(&mut self, choice: &FontChoice, ctx: &Context) {
        if choice.is_default() {
            self.pending = None;
            install(ctx, definitions(choice, None));
            return;
        }
        self.loading = true;
        let (sender, receiver) = channel();
        // Replacing the receiver drops an older one, so a job still building outdated
        // fonts finds nobody to send them to.
        self.pending = Some(receiver);
        let library = Arc::clone(&self.library);
        let choice = choice.clone();
        let ctx = ctx.clone();
        spawn(move || {
            let library = library.get_or_init(Library::system);
            if sender
                .send(definitions(&choice, Some(&library.database)))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    /// Install fonts finished by the background job, if any.
    ///
    /// # Arguments
    ///
    /// * `ctx` - The egui context
    ///
    /// # Returns
    ///
    /// True if fonts were installed this call
    pub fn poll(&mut self, ctx: &Context) -> bool {
        let Some(definitions) = self.pending.as_ref().and_then(|job| job.try_recv().ok()) else {
            return false;
        };
        self.pending = None;
        install(ctx, definitions);
        true
    }
}

/// Hand `definitions` to egui and mark the text family as available.
fn install(ctx: &Context, definitions: FontDefinitions) {
    ctx.set_fonts(definitions);
    ctx.data_mut(|data| data.insert_temp(installed_id(), true));
}

/// Run `job` on a named background thread, logging if no thread can be started.
fn spawn(job: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new()
        .name("font-loader".to_owned())
        .spawn(job)
    {
        tracing::warn!(%error, "cannot start the font loader");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A font database holding egui's built-in fonts, so tests do not depend on the
    /// fonts installed on the machine.
    pub(crate) fn builtin_database() -> Database {
        let mut database = Database::new();
        for data in FontDefinitions::default().font_data.values() {
            database.load_font_data(data.bytes().to_vec());
        }
        database
    }

    /// Poll until the background job installed fonts.
    pub(crate) fn wait_for_fonts(fonts: &mut SystemFonts, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !fonts.poll(ctx) {
            assert!(Instant::now() < deadline, "fonts were never installed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn overlay_prefers_the_theme_fonts() {
        let user = FontChoice {
            interface: Some("A".into()),
            text: Some("B".into()),
            monospace: None,
        };
        let theme = FontChoice {
            text: Some("C".into()),
            ..FontChoice::default()
        };

        let merged = user.overlay(&theme);

        assert_eq!(merged.interface.as_deref(), Some("A"));
        assert_eq!(merged.text.as_deref(), Some("C"));
        assert!(merged.monospace.is_none());
        assert!(FontChoice::default().is_default());
    }

    #[test]
    fn families_are_sorted_and_unique() {
        let mut fonts = SystemFonts::with_database(builtin_database());

        let families = fonts.families(&Context::default()).unwrap().to_vec();

        assert!(!families.is_empty());
        assert!(families.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn chosen_fonts_go_first_and_unknown_ones_are_skipped() {
        let database = builtin_database();
        let family = Library::new(builtin_database()).families[0].clone();
        let choice = FontChoice {
            interface: Some("No Such Font".into()),
            text: Some(family.clone()),
            monospace: Some(family.clone()),
        };

        let definitions = definitions(&choice, Some(&database));

        let key = format!("system:{family}");
        assert_eq!(definitions.families[&TEXT_FAMILY][0], key);
        assert_eq!(definitions.families[&FontFamily::Monospace][0], key);
        assert_eq!(
            definitions.families[&FontFamily::Proportional],
            FontDefinitions::default().families[&FontFamily::Proportional]
        );
    }

    #[test]
    fn apply_installs_the_text_family_in_the_background() {
        let ctx = Context::default();
        let mut fonts = SystemFonts::with_database(builtin_database());
        assert_eq!(text_family(&ctx), FontFamily::Proportional);
        let family = fonts.families(&ctx).unwrap()[0].clone();

        fonts.apply(
            &FontChoice {
                text: Some(family),
                ..FontChoice::default()
            },
            &ctx,
        );
        wait_for_fonts(&mut fonts, &ctx);

        assert_eq!(text_family(&ctx), *TEXT_FAMILY);
        assert!(!fonts.poll(&ctx));
    }
}
