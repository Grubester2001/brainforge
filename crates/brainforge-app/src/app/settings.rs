//! The settings window: a list of pages on the left and the chosen page on the right.
//!
//! App-wide settings (general, editor, appearance, hotkeys) are saved to the platform
//! settings file; vault settings (files and links, core modules) to the vault's
//! `.brainforge` folder. Every change applies at once.

use std::path::Path;

use egui::{
    Align, CentralPanel, ComboBox, Context, Layout, Panel, Response, RichText, ScrollArea, Slider,
    TextEdit, Ui, Window,
};

use super::{BrainForgeApp, LOCALES_FOLDER};
use crate::appearance::NoteLayout;
use crate::commands::{Command, format_shortcut};
use crate::i18n::{self, Catalog, t, tf};
use crate::theme::{self, ThemeChoice};
use crate::user_files::TomlFolder;
use crate::workspace::PluginPageRequest;

/// Width of the page list.
const PAGE_LIST_WIDTH: f32 = 150.0;

/// A page of the settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    /// Startup behavior.
    #[default]
    General,
    /// Text size and line layout of notes.
    Editor,
    /// Attachments, link format and excluded folders (per vault).
    FilesAndLinks,
    /// Theme.
    Appearance,
    /// Keyboard shortcuts.
    Hotkeys,
    /// Core module switches (per vault).
    CoreModules,
    /// Third-party plugins.
    Plugins,
}

impl Page {
    /// Every page, in list order.
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Editor,
        Self::FilesAndLinks,
        Self::Appearance,
        Self::Hotkeys,
        Self::CoreModules,
        Self::Plugins,
    ];

    /// Name shown in the page list, in the active language.
    pub fn label(self) -> &'static str {
        t(match self {
            Self::General => "General",
            Self::Editor => "Editor",
            Self::FilesAndLinks => "Files and links",
            Self::Appearance => "Appearance",
            Self::Hotkeys => "Hotkeys",
            Self::CoreModules => "Core modules",
            Self::Plugins => "Plugins",
        })
    }

    /// True for pages that change only the open vault.
    fn per_vault(self) -> bool {
        matches!(self, Self::FilesAndLinks | Self::CoreModules)
    }
}

/// How a slider was used this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SliderUse {
    /// The value changed (apply it).
    changed: bool,
    /// The change is complete (save it): a click, a typed value, or the end of a drag.
    finished: bool,
}

impl SliderUse {
    fn of(response: &Response) -> Self {
        Self {
            changed: response.changed(),
            finished: response.drag_stopped() || (response.changed() && !response.dragged()),
        }
    }

    fn merge(self, other: Self) -> Self {
        Self {
            changed: self.changed || other.changed,
            finished: self.finished || other.finished,
        }
    }
}

impl BrainForgeApp {
    /// Draw the settings window if it is open.
    pub(super) fn settings_window(&mut self, ctx: &Context) {
        let mut open = self.settings_open;
        let mut save = false;
        Window::new(t("Settings"))
            .id(egui::Id::unique("brainforge-settings"))
            .open(&mut open)
            .default_size([720.0, 480.0])
            .collapsible(false)
            .show(ctx, |ui| {
                Panel::left("brainforge-settings-pages")
                    .resizable(false)
                    .exact_size(PAGE_LIST_WIDTH)
                    .show(ui, |ui| {
                        for page in Page::ALL {
                            if ui
                                .selectable_label(self.settings_page == page, page.label())
                                .clicked()
                            {
                                self.settings_page = page;
                            }
                        }
                    });
                CentralPanel::default().show(ui, |ui| {
                    ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| save = self.settings_page(ui, ctx));
                });
            });
        self.settings_open = open;
        if !open {
            // Read the translations again next time, in case files were added.
            self.locales = None;
        }
        if save {
            self.save_config();
        }
    }

    /// Draw the chosen page.
    ///
    /// # Returns
    ///
    /// True if an app-wide setting changed and the settings file needs saving
    fn settings_page(&mut self, ui: &mut Ui, ctx: &Context) -> bool {
        let page = self.settings_page;
        ui.heading(page.label());
        ui.add_space(6.0);
        if page.per_vault() && self.workspace.is_none() {
            ui.weak(t("Open a vault to change its settings."));
            return false;
        }
        match page {
            Page::General => self.general_page(ui),
            Page::Editor => self.editor_page(ui, ctx),
            Page::FilesAndLinks => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.files_settings_ui(ui);
                }
                false
            }
            Page::Appearance => self.appearance_page(ui, ctx),
            Page::Hotkeys => self.hotkey_settings(ui),
            Page::CoreModules => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.module_settings_ui(ui);
                }
                false
            }
            Page::Plugins => self.plugins_page(ui),
        }
    }

    fn general_page(&mut self, ui: &mut Ui) -> bool {
        let mut reopen = self.config.reopen_last_vault();
        let reopened = ui
            .checkbox(&mut reopen, t("Reopen the last vault on startup"))
            .changed();
        if reopened {
            self.config.set_reopen_last_vault(reopen);
        }
        ui.add_space(8.0);
        // `|` (not `||`) so the language menu is drawn even when the box changed.
        reopened | self.language_setting(ui)
    }

    /// The language menu, listing the translations in the locales folder.
    ///
    /// # Returns
    ///
    /// True if the language changed
    fn language_setting(&mut self, ui: &mut Ui) -> bool {
        let Some(folder) = self.paths.user_folder(LOCALES_FOLDER) else {
            return false;
        };
        let locales = self
            .locales
            .get_or_insert_with(|| TomlFolder::read(&folder));
        let current = self.config.language();
        let mut chosen = current;
        let heading = ui.strong(t("Language"));
        let shown = current
            .and_then(|code| locales.get(code))
            .map_or("English", |locale| locale.name.as_str());
        ComboBox::from_id_salt("brainforge-language")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, "English");
                for (code, locale) in &locales.entries {
                    ui.selectable_value(&mut chosen, Some(code.as_str()), &locale.name);
                }
            })
            .response
            .labelled_by(heading.id);
        folder_hint(
            ui,
            tf(
                "Translations are TOML files in {folder}",
                &[("folder", &folder.display().to_string())],
            ),
            &folder,
            self.services.opener.as_ref(),
        );
        problems(ui, &locales.problems);
        if chosen == current {
            return false;
        }
        i18n::install(chosen.and_then(|code| locales.get(code)).map(Catalog::new));
        let chosen = chosen.map(str::to_owned);
        self.config.set_language(chosen);
        true
    }

    fn editor_page(&mut self, ui: &mut Ui, ctx: &Context) -> bool {
        let mut layout = self.config.layout();
        let text_size = ui.add(
            Slider::new(&mut layout.text_size, NoteLayout::TEXT_SIZES)
                .step_by(1.0)
                .suffix(" pt")
                .text(t("Text size")),
        );
        let spacing = ui.add(
            Slider::new(&mut layout.line_spacing, NoteLayout::LINE_SPACINGS)
                .step_by(0.05)
                .text(t("Line spacing")),
        );
        let readable = ui
            .checkbox(&mut layout.readable_line_length, t("Readable line length"))
            .on_hover_text(t("Keep lines short enough to read, centered in wide panes"));
        let width = ui.add_enabled(
            layout.readable_line_length,
            Slider::new(&mut layout.line_width, NoteLayout::LINE_WIDTHS)
                .step_by(10.0)
                .suffix(" pt")
                .text(t("Line width")),
        );
        let used = [text_size, spacing, width]
            .iter()
            .map(SliderUse::of)
            .fold(SliderUse::of(&readable), SliderUse::merge);
        if used.changed {
            self.config.set_layout(layout);
            self.config.layout().publish(ctx);
        }
        used.finished
    }

    fn appearance_page(&mut self, ui: &mut Ui, ctx: &Context) -> bool {
        ui.strong(t("Theme"));
        let custom = self.config.custom_theme();
        let mut theme = custom.is_none().then(|| self.config.theme());
        for choice in ThemeChoice::ALL {
            ui.radio_value(&mut theme, Some(choice), choice.label());
        }
        let mut picked_custom = None;
        if let Some(library) = &self.themes {
            for (id, user_theme) in &library.themes().entries {
                if ui
                    .radio(custom == Some(id.as_str()), &user_theme.name)
                    .clicked()
                {
                    picked_custom = Some(id.clone());
                }
            }
            folder_hint(
                ui,
                tf(
                    "Themes are TOML files in {folder} and apply when saved",
                    &[("folder", &library.folder().display().to_string())],
                ),
                library.folder(),
                self.services.opener.as_ref(),
            );
            problems(ui, &library.themes().problems);
        }
        let theme_changed = match (picked_custom, theme) {
            (Some(id), _) => {
                self.config.set_custom_theme(id);
                true
            }
            (None, Some(choice)) if custom.is_some() || choice != self.config.theme() => {
                self.config.set_theme(choice);
                true
            }
            _ => false,
        };
        ui.add_space(8.0);
        let fonts_changed = self.font_settings(ui, ctx);
        if theme_changed || fonts_changed {
            self.apply_appearance(ctx);
        }
        theme_changed || fonts_changed
    }

    /// Menus for the interface, text and monospace fonts.
    ///
    /// # Returns
    ///
    /// True if a font changed
    fn font_settings(&mut self, ui: &mut Ui, ctx: &Context) -> bool {
        ui.strong(t("Fonts"));
        let Some(families) = self.services.fonts.families(ctx) else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Loading system fonts..."));
            });
            return false;
        };
        let mut fonts = self.config.fonts().clone();
        let mut changed = false;
        for (label, slot) in [
            (t("Interface font"), &mut fonts.interface),
            (t("Text font"), &mut fonts.text),
            (t("Monospace font"), &mut fonts.monospace),
        ] {
            changed |= font_menu(ui, label, slot, families);
        }
        if changed {
            self.config.set_fonts(fonts);
        }
        changed
    }

    /// Show the chosen theme and fonts: the active user theme (with its fonts over the
    /// user's) if it exists, otherwise the built-in theme.
    pub(super) fn apply_appearance(&mut self, ctx: &Context) {
        let user_theme = self
            .config
            .custom_theme()
            .zip(self.themes.as_ref())
            .and_then(|(id, library)| library.themes().get(id));
        let (visuals, fonts) = match user_theme {
            Some(user_theme) => (
                user_theme.visuals(),
                self.config.fonts().overlay(&user_theme.fonts),
            ),
            None => (self.config.theme().visuals(), self.config.fonts().clone()),
        };
        theme::apply_visuals(ctx, visuals);
        if self.applied_fonts.as_ref() != Some(&fonts) {
            self.services.fonts.apply(&fonts, ctx);
            self.applied_fonts = Some(fonts);
        }
    }

    /// Safe mode, then the open vault's plugins.
    ///
    /// # Returns
    ///
    /// True if safe mode changed (the settings need saving)
    fn plugins_page(&mut self, ui: &mut Ui) -> bool {
        let mut safe_mode = self.config.safe_mode();
        let changed = ui
            .checkbox(&mut safe_mode, t("Safe mode"))
            .on_hover_text(t("Keep every plugin off"))
            .changed();
        if changed {
            self.config.set_safe_mode(safe_mode);
        }
        if self.forced_safe_mode {
            ui.weak(t(
                "Started with --safe-mode: plugins stay off until the next start.",
            ));
        }
        let registry = crate::plugin_ui::text_input(
            ui,
            "plugin-registry",
            t("Community plugin list"),
            self.config.plugin_registry(),
        );
        if let Some(url) = &registry {
            self.config.set_plugin_registry(url);
        }
        let changed = changed || registry.is_some();
        ui.add_space(6.0);
        let Some(workspace) = &mut self.workspace else {
            ui.weak(t("Open a vault to manage its plugins."));
            return changed;
        };
        match workspace.plugin_settings_ui(ui, self.config.plugin_registry()) {
            Some(PluginPageRequest::Install) => {
                if let Some(folder) = self.services.dialog.pick_folder(t("Install plugin")) {
                    workspace.install_plugin(&folder);
                }
            }
            Some(PluginPageRequest::OpenFolder(folder)) => {
                if let Err(error) = std::fs::create_dir_all(&folder) {
                    tracing::warn!(%error, "cannot create the plugins folder");
                }
                (self.services.opener)(&folder.display().to_string());
            }
            None => {}
        }
        changed
    }

    /// The hotkey list: filter, record a new shortcut, reset, and conflict warnings.
    ///
    /// # Returns
    ///
    /// True if a hotkey changed (the settings need saving)
    fn hotkey_settings(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let heading = ui.strong(t("Find a command"));
        ui.add(
            TextEdit::singleline(&mut self.hotkey_filter)
                .hint_text(t("Filter commands..."))
                .desired_width(f32::INFINITY),
        )
        .labelled_by(heading.id);
        let conflicts = self.hotkeys.conflicts();
        let filter = self.hotkey_filter.to_lowercase();
        for &command in Command::ALL {
            if !command.name().to_lowercase().contains(&filter) {
                continue;
            }
            let keys = self.hotkeys.keys(command).to_vec();
            let clashing: Vec<&str> = conflicts
                .iter()
                .filter(|(shortcut, commands)| {
                    keys.contains(shortcut) && commands.contains(&command)
                })
                .flat_map(|(_, commands)| commands.iter())
                .filter(|other| **other != command)
                .map(|other| other.name())
                .collect();
            ui.horizontal(|ui| {
                ui.label(command.name());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if keys.as_slice() != command.default_keys()
                        && ui
                            .small_button(t("Reset"))
                            .on_hover_text(t("Restore the default"))
                            .clicked()
                    {
                        self.hotkeys.set(command, command.default_keys().to_vec());
                        changed = true;
                    }
                    if !keys.is_empty() && ui.small_button(t("Clear")).clicked() {
                        self.hotkeys.set(command, Vec::new());
                        changed = true;
                    }
                    let recording = self.recording == Some(command);
                    let label = if recording {
                        t("Press a key...").to_owned()
                    } else if keys.is_empty() {
                        t("Blank").to_owned()
                    } else {
                        keys.iter()
                            .map(format_shortcut)
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let button = ui.selectable_label(recording, label).on_hover_text(tf(
                        "Set the hotkey for {command}",
                        &[("command", command.name())],
                    ));
                    if button.clicked() {
                        self.recording = (!recording).then_some(command);
                    }
                });
            });
            if !clashing.is_empty() {
                ui.label(
                    RichText::new(tf(
                        "Also used by: {commands}",
                        &[("commands", &clashing.join(", "))],
                    ))
                    .color(ui.visuals().warn_fg_color)
                    .small(),
                );
            }
        }
        if changed {
            self.config.set_hotkeys(self.hotkeys.overrides());
        }
        changed
    }
}

/// A combo box choosing one of `families` or the built-in font for `slot`.
///
/// # Returns
///
/// True if the choice changed
fn font_menu(ui: &mut Ui, label: &str, slot: &mut Option<String>, families: &[String]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let heading = ui.label(label);
        ComboBox::from_id_salt(label)
            .selected_text(slot.as_deref().unwrap_or(t("Default")))
            .height(320.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(slot.is_none(), t("Default")).clicked() {
                    *slot = None;
                    changed = true;
                }
                for family in families {
                    // Comparing borrowed text avoids copying every name each frame.
                    if ui
                        .selectable_label(slot.as_deref() == Some(family.as_str()), family)
                        .clicked()
                    {
                        *slot = Some(family.clone());
                        changed = true;
                    }
                }
            })
            .response
            .labelled_by(heading.id);
    });
    changed
}

/// A note saying where user files go, with a button that opens the folder.
fn folder_hint(ui: &mut Ui, hint: String, folder: &Path, opener: &dyn Fn(&str)) {
    ui.horizontal_wrapped(|ui| {
        ui.weak(hint);
        if ui.small_button(t("Open folder")).clicked() {
            if let Err(error) = std::fs::create_dir_all(folder) {
                tracing::warn!(%error, "cannot create a user folder");
            }
            opener(&folder.display().to_string());
        }
    });
}

/// Files that could not be read, in the warning color.
fn problems(ui: &mut Ui, problems: &[String]) {
    for problem in problems {
        ui.label(
            RichText::new(problem)
                .color(ui.visuals().warn_fg_color)
                .small(),
        );
    }
}
