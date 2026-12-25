//! Color themes: the built-in dark (default), light, dark blue and gray themes, and
//! user themes read from TOML files that reload as soon as they are saved.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use brainforge_markdown::CodeTheme;
use egui::{Color32, Context, Stroke, Theme, Visuals};
use notify_debouncer_full::notify::{self, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

use crate::fonts::FontChoice;
use crate::user_files::TomlFolder;

/// A color theme the user can pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// egui's dark palette.
    #[default]
    Dark,
    /// egui's light palette.
    Light,
    /// Dark navy backgrounds with blue accents.
    DarkBlue,
    /// Neutral mid-gray backgrounds.
    Gray,
    /// Black backgrounds, white text and borders, and yellow highlights.
    HighContrast,
}

impl ThemeChoice {
    /// Every theme, in menu order.
    pub const ALL: [Self; 5] = [
        Self::Dark,
        Self::Light,
        Self::DarkBlue,
        Self::Gray,
        Self::HighContrast,
    ];

    /// Name shown in menus, in the active language.
    pub fn label(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::DarkBlue => "Dark blue",
            Self::Gray => "Gray",
            Self::HighContrast => "High contrast",
        })
    }

    /// True for themes with light text on dark backgrounds.
    pub fn is_dark(self) -> bool {
        !matches!(self, Self::Light)
    }

    /// The egui visuals for this theme.
    pub fn visuals(self) -> Visuals {
        match self {
            Self::Dark => Visuals::dark(),
            Self::Light => Visuals::light(),
            Self::DarkBlue => DARK_BLUE.paint(Visuals::dark()),
            Self::Gray => GRAY.paint(Visuals::dark()),
            Self::HighContrast => high_contrast(HIGH_CONTRAST.paint(Visuals::dark())),
        }
    }
}

/// White borders on every control and white text everywhere (dimmed text included),
/// over the high contrast palette.
fn high_contrast(mut visuals: Visuals) -> Visuals {
    let border = Stroke::new(1.0, Color32::WHITE);
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.bg_stroke = border;
        state.fg_stroke.color = Color32::WHITE;
    }
    // Pressed controls are yellow, so their text turns black to stay readable.
    widgets.active.fg_stroke.color = Color32::BLACK;
    widgets.hovered.bg_stroke = Stroke::new(2.0, HIGH_CONTRAST_ACCENT);
    visuals.override_text_color = Some(Color32::WHITE);
    visuals.selection.stroke = Stroke::new(1.0, Color32::BLACK);
    visuals
}

/// Make `visuals` the style of every egui widget.
///
/// # Arguments
///
/// * `ctx` - The egui context
/// * `visuals` - Colors to use; `dark_mode` picks egui's dark or light mode
pub fn apply_visuals(ctx: &Context, visuals: Visuals) {
    // egui keeps one style per light/dark mode; a theme replaces the one it is based on.
    let mode = if visuals.dark_mode {
        Theme::Dark
    } else {
        Theme::Light
    };
    ctx.set_visuals_of(mode, visuals);
    ctx.set_theme(mode);
}

/// Syntax-highlighting and diagram colors that suit `visuals`.
///
/// # Arguments
///
/// * `visuals` - Current egui visuals
pub fn code_theme(visuals: &Visuals) -> CodeTheme {
    if visuals.dark_mode {
        CodeTheme::Dark
    } else {
        CodeTheme::Light
    }
}

/// A color written as `"#rrggbb"` or `"#rrggbbaa"` in a theme file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexColor(pub Color32);

impl<'de> Deserialize<'de> for HexColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        // `Error::custom` turns any message into the deserializer's own error type.
        Color32::from_hex(&text)
            .map(Self)
            .map_err(|_| de::Error::custom(format!("invalid color \"{text}\", use #rrggbb")))
    }
}

/// An opaque color for the built-in theme tables (`const fn` runs at compile time).
const fn rgb(red: u8, green: u8, blue: u8) -> Option<HexColor> {
    Some(HexColor(Color32::from_rgb(red, green, blue)))
}

/// Colors a theme changes; each one left out keeps the base theme's color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct ThemeColors {
    /// Side panels and the main area.
    pub panel: Option<HexColor>,
    /// Floating windows and menus.
    pub window: Option<HexColor>,
    /// Text fields and code blocks.
    pub extreme: Option<HexColor>,
    /// Striped rows.
    pub faint: Option<HexColor>,
    /// Buttons and other controls.
    pub widget: Option<HexColor>,
    /// Controls under the mouse, and window borders.
    pub hovered: Option<HexColor>,
    /// Pressed controls and the text selection.
    pub accent: Option<HexColor>,
    /// Ordinary text.
    pub text: Option<HexColor>,
    /// Links.
    pub link: Option<HexColor>,
}

/// Dark navy backgrounds with blue accents.
const DARK_BLUE: ThemeColors = ThemeColors {
    panel: rgb(0x16, 0x1e, 0x2e),
    window: rgb(0x1b, 0x25, 0x38),
    extreme: rgb(0x0e, 0x14, 0x20),
    faint: rgb(0x1f, 0x2a, 0x40),
    widget: rgb(0x26, 0x33, 0x4d),
    hovered: rgb(0x30, 0x41, 0x63),
    accent: rgb(0x3b, 0x82, 0xf6),
    text: None,
    link: None,
};

/// Highlight color of the high contrast theme.
const HIGH_CONTRAST_ACCENT: Color32 = Color32::from_rgb(0xff, 0xd7, 0x00);

/// Black backgrounds with white text, yellow highlights and cyan links.
const HIGH_CONTRAST: ThemeColors = ThemeColors {
    panel: rgb(0x00, 0x00, 0x00),
    window: rgb(0x00, 0x00, 0x00),
    extreme: rgb(0x00, 0x00, 0x00),
    faint: rgb(0x1a, 0x1a, 0x1a),
    widget: rgb(0x00, 0x00, 0x00),
    hovered: rgb(0x33, 0x33, 0x33),
    accent: Some(HexColor(HIGH_CONTRAST_ACCENT)),
    text: rgb(0xff, 0xff, 0xff),
    link: rgb(0x5c, 0xe1, 0xff),
};

/// Neutral mid-gray backgrounds.
const GRAY: ThemeColors = ThemeColors {
    panel: rgb(0x3a, 0x3a, 0x3c),
    window: rgb(0x40, 0x40, 0x42),
    extreme: rgb(0x2c, 0x2c, 0x2e),
    faint: rgb(0x44, 0x44, 0x46),
    widget: rgb(0x4c, 0x4c, 0x4f),
    hovered: rgb(0x5a, 0x5a, 0x5e),
    accent: rgb(0x8e, 0x8e, 0x93),
    text: None,
    link: None,
};

impl ThemeColors {
    /// `visuals` with these colors painted over it.
    ///
    /// # Arguments
    ///
    /// * `visuals` - The base theme
    pub fn paint(&self, mut visuals: Visuals) -> Visuals {
        // `if let Some(HexColor(color))` unpacks the option and the newtype in one step.
        if let Some(HexColor(panel)) = self.panel {
            visuals.panel_fill = panel;
            visuals.widgets.noninteractive.bg_fill = panel;
            visuals.widgets.noninteractive.weak_bg_fill = panel;
        }
        if let Some(HexColor(window)) = self.window {
            visuals.window_fill = window;
        }
        if let Some(HexColor(extreme)) = self.extreme {
            visuals.extreme_bg_color = extreme;
        }
        if let Some(HexColor(faint)) = self.faint {
            visuals.faint_bg_color = faint;
        }
        if let Some(HexColor(widget)) = self.widget {
            for state in [&mut visuals.widgets.inactive, &mut visuals.widgets.open] {
                state.bg_fill = widget;
                state.weak_bg_fill = widget;
            }
        }
        if let Some(HexColor(hovered)) = self.hovered {
            visuals.widgets.hovered.bg_fill = hovered;
            visuals.widgets.hovered.weak_bg_fill = hovered;
            visuals.window_stroke = Stroke::new(1.0, hovered);
        }
        if let Some(HexColor(accent)) = self.accent {
            visuals.widgets.active.bg_fill = accent;
            visuals.widgets.active.weak_bg_fill = accent;
            visuals.selection.bg_fill = accent.gamma_multiply(0.6);
            if visuals.dark_mode {
                visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
            }
        }
        if let Some(HexColor(text)) = self.text {
            visuals.widgets.noninteractive.fg_stroke.color = text;
            visuals.widgets.inactive.fg_stroke.color = text;
        }
        if let Some(HexColor(link)) = self.link {
            visuals.hyperlink_color = link;
        }
        visuals
    }
}

/// The built-in palette a user theme starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeBase {
    /// egui's dark palette.
    #[default]
    Dark,
    /// egui's light palette.
    Light,
}

/// A theme read from `<settings folder>/themes/<id>.toml`, for example:
///
/// ```toml
/// name = "Forest"
/// base = "dark"
///
/// [colors]
/// panel = "#1b2b22"
/// accent = "#3fa66b"
///
/// [fonts]
/// text = "Georgia"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CustomTheme {
    /// Name shown in the settings.
    pub name: String,
    /// Palette the colors are painted over.
    #[serde(default)]
    pub base: ThemeBase,
    /// Colors that differ from the base.
    #[serde(default)]
    pub colors: ThemeColors,
    /// Fonts that replace the user's chosen fonts while the theme is active.
    #[serde(default)]
    pub fonts: FontChoice,
}

impl CustomTheme {
    /// The egui visuals for this theme.
    pub fn visuals(&self) -> Visuals {
        let base = match self.base {
            ThemeBase::Dark => Visuals::dark(),
            ThemeBase::Light => Visuals::light(),
        };
        self.colors.paint(base)
    }
}

/// How long the themes folder must be quiet before it is read again.
const RELOAD_DELAY: Duration = Duration::from_millis(200);

/// The user themes folder, read again whenever a file in it changes.
pub struct ThemeLibrary {
    folder: PathBuf,
    themes: TomlFolder<CustomTheme>,
    /// The folder watcher (dropping it stops watching) and its change signals.
    watcher: Option<(
        Debouncer<RecommendedWatcher, RecommendedCache>,
        Receiver<()>,
    )>,
}

impl ThemeLibrary {
    /// Read the themes in `folder` (created if missing) and start watching it.
    ///
    /// Without a working watcher the themes still load, but changes need a restart.
    ///
    /// # Arguments
    ///
    /// * `folder` - Themes folder
    /// * `ctx` - The egui context, repainted when a theme file changes
    pub fn open(folder: PathBuf, ctx: &Context) -> Self {
        if let Err(error) = fs::create_dir_all(&folder) {
            tracing::warn!(folder = %folder.display(), %error, "cannot create the themes folder");
        }
        let watcher = watch(&folder, ctx.clone())
            .map_err(|error| tracing::warn!(%error, "user themes will not reload"))
            .ok();
        Self {
            themes: TomlFolder::read(&folder),
            folder,
            watcher,
        }
    }

    /// The themes folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every theme that was read, and problems with files that could not be.
    pub fn themes(&self) -> &TomlFolder<CustomTheme> {
        &self.themes
    }

    /// Read the folder again if a file in it changed.
    ///
    /// # Returns
    ///
    /// True if the themes were read again
    pub fn poll(&mut self) -> bool {
        let changed = self
            .watcher
            .as_ref()
            .is_some_and(|(_, changes)| changes.try_iter().count() > 0);
        if changed {
            self.themes = TomlFolder::read(&self.folder);
        }
        changed
    }
}

/// Watch `folder` (not its subfolders), signalling and repainting on every change.
fn watch(
    folder: &Path,
    ctx: Context,
) -> notify::Result<(
    Debouncer<RecommendedWatcher, RecommendedCache>,
    Receiver<()>,
)> {
    let (sender, receiver) = channel();
    // The closure runs on the watcher's thread; `move` hands it the sender and context.
    let mut debouncer = new_debouncer(RELOAD_DELAY, None, move |_: DebounceEventResult| {
        if sender.send(()).is_ok() {
            ctx.request_repaint();
        }
    })?;
    debouncer.watch(folder, RecursiveMode::NonRecursive)?;
    Ok((debouncer, receiver))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_distinct_panels() {
        let fills: std::collections::HashSet<_> = ThemeChoice::ALL
            .iter()
            .map(|theme| theme.visuals().panel_fill)
            .collect();

        assert_eq!(fills.len(), ThemeChoice::ALL.len());
    }

    #[test]
    fn high_contrast_is_white_on_black_with_bordered_controls() {
        let visuals = ThemeChoice::HighContrast.visuals();

        assert_eq!(visuals.panel_fill, Color32::BLACK);
        assert_eq!(visuals.override_text_color, Some(Color32::WHITE));
        assert_eq!(visuals.widgets.inactive.bg_stroke.color, Color32::WHITE);
        assert_eq!(visuals.widgets.active.bg_fill, HIGH_CONTRAST_ACCENT);
        assert_eq!(visuals.widgets.active.fg_stroke.color, Color32::BLACK);
    }

    #[test]
    fn only_light_is_light() {
        let light: Vec<_> = ThemeChoice::ALL
            .iter()
            .filter(|theme| !theme.visuals().dark_mode)
            .collect();

        assert_eq!(light, [&ThemeChoice::Light]);
        assert_eq!(code_theme(&ThemeChoice::Light.visuals()), CodeTheme::Light);
    }

    #[test]
    fn apply_switches_egui_mode() {
        let ctx = Context::default();

        apply_visuals(&ctx, ThemeChoice::Light.visuals());
        assert_eq!(ctx.theme(), Theme::Light);
        apply_visuals(&ctx, ThemeChoice::DarkBlue.visuals());

        assert_eq!(ctx.theme(), Theme::Dark);
        assert_eq!(
            ctx.global_style().visuals.panel_fill,
            ThemeChoice::DarkBlue.visuals().panel_fill
        );
    }

    #[test]
    fn user_themes_paint_over_their_base() {
        let theme: CustomTheme = toml::from_str(
            "name = \"Paper\"\nbase = \"light\"\n[colors]\npanel = \"#fafaf0\"\n\
             link = \"#aa3300\"\n[fonts]\ntext = \"Serif\"\n",
        )
        .unwrap();

        let visuals = theme.visuals();

        assert!(!visuals.dark_mode);
        assert_eq!(visuals.panel_fill, Color32::from_rgb(0xfa, 0xfa, 0xf0));
        assert_eq!(visuals.hyperlink_color, Color32::from_rgb(0xaa, 0x33, 0x00));
        assert_eq!(visuals.window_fill, Visuals::light().window_fill);
        assert_eq!(theme.fonts.text.as_deref(), Some("Serif"));
    }

    #[test]
    fn bad_colors_are_rejected_with_the_value() {
        let error =
            toml::from_str::<CustomTheme>("name = \"X\"\n[colors]\npanel = \"red\"\n").unwrap_err();

        assert!(error.to_string().contains("invalid color \"red\""));
    }

    #[test]
    fn saved_theme_files_are_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let themes = folder.path().join("themes");
        let mut library = ThemeLibrary::open(themes.clone(), &Context::default());
        assert!(library.themes().entries.is_empty());

        fs::write(themes.join("forest.toml"), "name = \"Forest\"").unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !library.poll() || library.themes().get("forest").is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "theme was never reloaded"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(library.folder(), themes);
        assert_eq!(library.themes().get("forest").unwrap().name, "Forest");
    }
}
