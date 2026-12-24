//! The settings window: a list of pages on the left and the chosen page on the right.
//!
//! App-wide settings (general, editor, appearance, hotkeys) are saved to the platform
//! settings file; vault settings (files and links, core modules) to the vault's
//! `.brainforge` folder. Every change applies at once.

use egui::{
    Align, CentralPanel, Context, Layout, Panel, Response, RichText, ScrollArea, Slider, TextEdit,
    Ui, Window,
};

use super::BrainForgeApp;
use crate::appearance::NoteLayout;
use crate::commands::{Command, format_shortcut};
use crate::theme::ThemeChoice;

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

    /// Name shown in the page list.
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Editor => "Editor",
            Self::FilesAndLinks => "Files and links",
            Self::Appearance => "Appearance",
            Self::Hotkeys => "Hotkeys",
            Self::CoreModules => "Core modules",
            Self::Plugins => "Plugins",
        }
    }

    /// True for pages that change the open vault rather than the app.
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
        Window::new("Settings")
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
            ui.weak("Open a vault to change its settings.");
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
            Page::Plugins => {
                ui.weak("No plugins are installed.");
                false
            }
        }
    }

    fn general_page(&mut self, ui: &mut Ui) -> bool {
        let mut reopen = self.config.reopen_last_vault();
        let changed = ui
            .checkbox(&mut reopen, "Reopen the last vault on startup")
            .changed();
        if changed {
            self.config.set_reopen_last_vault(reopen);
        }
        changed
    }

    fn editor_page(&mut self, ui: &mut Ui, ctx: &Context) -> bool {
        let mut layout = self.config.layout();
        let text_size = ui.add(
            Slider::new(&mut layout.text_size, NoteLayout::TEXT_SIZES)
                .step_by(1.0)
                .suffix(" pt")
                .text("Text size"),
        );
        let spacing = ui.add(
            Slider::new(&mut layout.line_spacing, NoteLayout::LINE_SPACINGS)
                .step_by(0.05)
                .text("Line spacing"),
        );
        let readable = ui
            .checkbox(&mut layout.readable_line_length, "Readable line length")
            .on_hover_text("Keep lines short enough to read, centered in wide panes");
        let width = ui.add_enabled(
            layout.readable_line_length,
            Slider::new(&mut layout.line_width, NoteLayout::LINE_WIDTHS)
                .step_by(10.0)
                .suffix(" pt")
                .text("Line width"),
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
        ui.strong("Theme");
        let mut theme = self.config.theme();
        for choice in ThemeChoice::ALL {
            ui.radio_value(&mut theme, choice, choice.label());
        }
        let changed = theme != self.config.theme();
        if changed {
            self.config.set_theme(theme);
            theme.apply(ctx);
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
        let heading = ui.strong("Find a command");
        ui.add(
            TextEdit::singleline(&mut self.hotkey_filter)
                .hint_text("Filter commands...")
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
                            .small_button("Reset")
                            .on_hover_text("Restore the default")
                            .clicked()
                    {
                        self.hotkeys.set(command, command.default_keys().to_vec());
                        changed = true;
                    }
                    if !keys.is_empty() && ui.small_button("Clear").clicked() {
                        self.hotkeys.set(command, Vec::new());
                        changed = true;
                    }
                    let recording = self.recording == Some(command);
                    let label = if recording {
                        "Press a key...".to_owned()
                    } else if keys.is_empty() {
                        "Blank".to_owned()
                    } else {
                        keys.iter()
                            .map(format_shortcut)
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let button = ui
                        .selectable_label(recording, label)
                        .on_hover_text(format!("Set the hotkey for {}", command.name()));
                    if button.clicked() {
                        self.recording = (!recording).then_some(command);
                    }
                });
            });
            if !clashing.is_empty() {
                ui.label(
                    RichText::new(format!("Also used by: {}", clashing.join(", ")))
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
