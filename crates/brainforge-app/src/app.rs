//! The BrainForge main window: ribbon, settings, and either the vault picker or the
//! open vault's workspace.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use eframe::{App, CreationContext, Frame};
use egui::{
    Align, CentralPanel, Context, Event, IconData, Key, KeyboardShortcut, Layout, Panel, Ui,
    ViewportCommand,
};

use crate::attachments::{ImageClipboard, SystemClipboard};
use crate::commands::{Command, Hotkeys};
use crate::config::{AppConfig, default_cache_dir, default_config_path};
use crate::crash;
use crate::fonts::{FontChoice, SystemFonts};
use crate::i18n::{self, Catalog, Locale, t};
use crate::icons::{Icon, icon_button};
use crate::palette::{Chosen, CommandPalette};
use crate::picker::{self, FolderDialog, NativeFolderDialog, PickerAction, PickerState};
use crate::theme::{self, ThemeLibrary};
use crate::user_files::TomlFolder;
use crate::workspace::{Workspace, WorkspaceIo};

mod settings;

/// Display name shown in the title bar and used for platform directories.
pub const APP_NAME: &str = "BrainForge";

/// Smallest and largest UI zoom factor reachable with Ctrl+scroll.
const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.5..=3.0;

/// Zoom change per Ctrl+= or Ctrl+- press.
const ZOOM_STEP: f32 = 1.1;

/// Width of the icon ribbon on the far left.
const RIBBON_WIDTH: f32 = 40.0;

/// 512x512 application icon. `include_bytes!` embeds the file in the executable at
/// compile time, so no asset files need to ship next to it.
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Decode the embedded application icon for the window title bar and taskbar.
///
/// # Returns
///
/// RGBA icon data for [`egui::ViewportBuilder::with_icon`]
///
/// # Errors
///
/// Returns an error if the embedded PNG cannot be decoded.
pub fn window_icon() -> Result<IconData> {
    eframe::icon_data::from_png_bytes(ICON_PNG).context("embedded icon is not a valid PNG")
}

/// Outside services the app talks to; tests replace them with fakes.
pub struct Services {
    /// Folder chooser for opening and creating vaults.
    pub dialog: Box<dyn FolderDialog>,
    /// Image source for Ctrl+V.
    pub clipboard: Box<dyn ImageClipboard>,
    /// Opens URLs and files in the system's default app.
    pub opener: Box<dyn Fn(&str)>,
    /// Installed fonts for the font settings.
    pub fonts: SystemFonts,
}

impl Services {
    /// The real platform services.
    pub fn system() -> Self {
        Self {
            dialog: Box::new(NativeFolderDialog),
            clipboard: Box::new(SystemClipboard),
            opener: Box::new(|target: &str| {
                if let Err(error) = open::that_detached(target) {
                    tracing::warn!(%error, "cannot open a link externally");
                }
            }),
            fonts: SystemFonts::new(),
        }
    }
}

/// Where the app keeps its own files; `None` disables saving (tests).
#[derive(Debug, Clone, Default)]
pub struct AppPaths {
    /// Settings file.
    pub config: Option<PathBuf>,
    /// Folder for per-vault metadata caches.
    pub cache_dir: Option<PathBuf>,
    /// Folder the crash handler writes reports to.
    pub crash_reports: Option<PathBuf>,
}

impl AppPaths {
    /// The platform's settings and cache locations; missing ones are logged and skipped.
    pub fn platform() -> Self {
        let warn =
            |error: anyhow::Error| tracing::warn!(error = %format!("{error:#}"), "no app folder");
        Self {
            config: default_config_path().map_err(warn).ok(),
            cache_dir: default_cache_dir().map_err(warn).ok(),
            crash_reports: crate::logging::default_log_dir().map_err(warn).ok(),
        }
    }

    /// A folder of user files next to the settings file, such as `themes`.
    ///
    /// # Arguments
    ///
    /// * `name` - Folder name
    ///
    /// # Returns
    ///
    /// The folder, or `None` without a settings file
    pub fn user_folder(&self, name: &str) -> Option<PathBuf> {
        Some(self.config.as_ref()?.parent()?.join(name))
    }
}

/// Folder of user themes next to the settings file.
const THEMES_FOLDER: &str = "themes";

/// Folder of translations next to the settings file.
const LOCALES_FOLDER: &str = "locales";

/// Application state.
pub struct BrainForgeApp {
    config: AppConfig,
    paths: AppPaths,
    services: Services,
    picker: PickerState,
    workspace: Option<Workspace>,
    settings_open: bool,
    /// The page shown in the settings window.
    settings_page: settings::Page,
    hotkeys: Hotkeys,
    palette: CommandPalette,
    /// Command whose new hotkey is being recorded in the settings window.
    recording: Option<Command>,
    /// Filter for the hotkey list in the settings window.
    hotkey_filter: String,
    /// Fonts last handed to the font loader, so unchanged fonts are not read again.
    applied_fonts: Option<FontChoice>,
    /// User themes, if the app has a settings folder.
    themes: Option<ThemeLibrary>,
    /// Translations offered in the settings window, read while it is open.
    locales: Option<TomlFolder<Locale>>,
    /// Safe mode for this run only (`--safe-mode`), whatever the settings say.
    forced_safe_mode: bool,
    /// Report of a crash in the last run, shown until the user closes the notice.
    crash_report: Option<PathBuf>,
}

impl BrainForgeApp {
    /// Create the app with the platform's settings and services.
    ///
    /// # Arguments
    ///
    /// * `creation_context` - eframe startup context holding the egui context
    pub fn new(creation_context: &CreationContext<'_>) -> Self {
        Self::with_parts(
            &creation_context.egui_ctx,
            AppPaths::platform(),
            Services::system(),
        )
    }

    /// Create the app with explicit file locations and services.
    ///
    /// Loads settings, applies the language, theme, fonts and zoom, and reopens the last
    /// vault if enabled.
    ///
    /// # Arguments
    ///
    /// * `ctx` - The egui context
    /// * `paths` - Settings and cache locations
    /// * `services` - Dialogs, clipboard and opener
    pub fn with_parts(ctx: &Context, paths: AppPaths, services: Services) -> Self {
        egui_extras::install_image_loaders(ctx);
        let config = paths
            .config
            .as_deref()
            .map_or_else(AppConfig::default, |path| {
                AppConfig::load(path).unwrap_or_else(|error| {
                    tracing::warn!(error = %format!("{error:#}"), "using default settings");
                    AppConfig::default()
                })
            });
        install_language(&paths, config.language());
        config.layout().publish(ctx);
        ctx.set_zoom_factor(config.zoom());
        // Zoom keys are ordinary commands here, so users can rebind them.
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        let hotkeys = Hotkeys::from_overrides(config.hotkeys());
        let startup = config.startup_vault().map(Path::to_path_buf);
        let themes = paths
            .user_folder(THEMES_FOLDER)
            .map(|folder| ThemeLibrary::open(folder, ctx));
        let crash_report = paths.crash_reports.as_deref().and_then(crash::take_pending);
        let mut app = Self {
            config,
            paths,
            services,
            picker: PickerState::default(),
            workspace: None,
            settings_open: false,
            settings_page: settings::Page::default(),
            hotkeys,
            palette: CommandPalette::default(),
            recording: None,
            hotkey_filter: String::new(),
            applied_fonts: None,
            themes,
            locales: None,
            forced_safe_mode: false,
            crash_report,
        };
        app.apply_appearance(ctx);
        if let Some(vault) = startup {
            app.open_vault(ctx, &vault);
        }
        app
    }

    /// Keep every plugin off for this run, without changing the saved settings.
    ///
    /// # Arguments
    ///
    /// * `forced` - True to start in safe mode
    #[must_use]
    pub fn with_forced_safe_mode(mut self, forced: bool) -> Self {
        self.forced_safe_mode = forced;
        self
    }

    /// True if plugins are kept off, by the settings or for this run.
    fn safe_mode(&self) -> bool {
        self.forced_safe_mode || self.config.safe_mode()
    }

    /// The open workspace, if a vault is open.
    #[cfg(test)]
    pub fn workspace(&self) -> Option<&Workspace> {
        self.workspace.as_ref()
    }

    fn open_vault(&mut self, ctx: &Context, root: &Path) {
        self.close_vault();
        let cache = self
            .paths
            .cache_dir
            .as_ref()
            .map(|folder| folder.join(cache_file_name(root)));
        match Workspace::open(root, cache) {
            Ok(workspace) => {
                let name = root.file_name().map_or_else(
                    || root.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                ctx.send_viewport_cmd(ViewportCommand::Title(format!("{name} - {APP_NAME}")));
                self.workspace = Some(workspace);
                self.config.remember_vault(root.to_path_buf());
                self.save_config();
            }
            Err(error) => self.picker.set_error(format!("{error:#}")),
        }
    }

    fn close_vault(&mut self) {
        if let Some(mut workspace) = self.workspace.take() {
            workspace.close();
        }
    }

    /// After a crash in the last run: where the report is and where unsaved notes went.
    fn crash_notice(&mut self, ctx: &Context) {
        let Some(report) = &self.crash_report else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("brainforge-crash-notice")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(t("BrainForge closed unexpectedly"));
            ui.label(t(
                "Notes that were not saved were kept in File recovery. A crash report was \
                 written to:",
            ));
            ui.monospace(report.display().to_string());
            ui.horizontal(|ui| {
                if ui.button(t("Show report")).clicked() {
                    (self.services.opener)(&report.display().to_string());
                }
                close = ui.button(t("OK")).clicked();
            });
        });
        if close || modal.should_close() {
            self.crash_report = None;
        }
    }

    fn save_config(&self) {
        if let Some(path) = &self.paths.config
            && let Err(error) = self.config.save(path)
        {
            tracing::warn!(error = %format!("{error:#}"), "cannot save settings");
        }
    }

    fn ribbon(&mut self, ui: &mut Ui) {
        let mut command = None;
        Panel::left("brainforge-ribbon")
            .resizable(false)
            .exact_size(RIBBON_WIDTH)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    if let Some(workspace) = &mut self.workspace {
                        let left = workspace.left_open();
                        if icon_button(ui, Icon::LeftSidebar, "Toggle file explorer", left)
                            .clicked()
                        {
                            command = Some(Command::ToggleLeftSidebar);
                        }
                        if icon_button(ui, Icon::QuickSwitcher, "Open quick switcher", false)
                            .clicked()
                        {
                            command = Some(Command::QuickSwitcher);
                        }
                        if icon_button(ui, Icon::NewNote, "New note", false).clicked() {
                            command = Some(Command::NewNote);
                        }
                    }
                    if icon_button(ui, Icon::CommandPalette, "Open command palette", false)
                        .clicked()
                    {
                        command = Some(Command::CommandPalette);
                    }
                });
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    ui.add_space(6.0);
                    let settings_open = self.settings_open;
                    if icon_button(ui, Icon::Settings, "Settings", settings_open).clicked() {
                        self.settings_open = !self.settings_open;
                    }
                    if self.workspace.is_some()
                        && icon_button(ui, Icon::SwitchVault, "Switch vault", false).clicked()
                    {
                        command = Some(Command::SwitchVault);
                    }
                    if let Some(workspace) = &self.workspace {
                        let right = workspace.right_open();
                        if icon_button(ui, Icon::RightSidebar, "Toggle right sidebar", right)
                            .clicked()
                        {
                            command = Some(Command::ToggleRightSidebar);
                        }
                    }
                });
            });
        if let Some(command) = command {
            self.run_command(ui.ctx(), command);
        }
    }

    /// Run a command: app commands here, the rest in the workspace.
    fn run_command(&mut self, ctx: &Context, command: Command) {
        let zoom_to = |zoom: f32| {
            ctx.set_zoom_factor(zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end()));
        };
        match command {
            Command::CommandPalette => self.palette.open(),
            Command::OpenSettings => self.settings_open = true,
            Command::SwitchVault => {
                self.close_vault();
                ctx.send_viewport_cmd(ViewportCommand::Title(APP_NAME.to_owned()));
            }
            Command::ZoomIn => zoom_to(ctx.zoom_factor() * ZOOM_STEP),
            Command::ZoomOut => zoom_to(ctx.zoom_factor() / ZOOM_STEP),
            Command::ResetZoom => zoom_to(1.0),
            _ => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.execute(ctx, command, self.services.opener.as_ref());
                }
            }
        }
    }

    /// Run the commands whose hotkeys were pressed (unless a popup has the keyboard).
    fn dispatch_hotkeys(&mut self, ctx: &Context) {
        if self.recording.is_some()
            || self.palette.is_open()
            || self.workspace.as_ref().is_some_and(Workspace::modal_open)
        {
            return;
        }
        let editor_scope = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.editor_scope(ctx));
        for command in self.hotkeys.take_pressed(ctx, editor_scope) {
            self.run_command(ctx, command);
        }
    }

    /// While recording, bind the next key press to the command (Escape cancels).
    fn record_hotkey(&mut self, ctx: &Context) {
        let Some(command) = self.recording else {
            return;
        };
        let pressed = ctx.input_mut(|input| {
            let found = input
                .events
                .iter()
                .position(|event| matches!(event, Event::Key { pressed: true, .. }));
            // `swap_remove` would reorder events; `remove` keeps the rest in order.
            found.map(|at| input.events.remove(at))
        });
        let Some(Event::Key { key, modifiers, .. }) = pressed else {
            return;
        };
        self.recording = None;
        if key == Key::Escape && modifiers.is_none() {
            return;
        }
        self.hotkeys
            .set(command, vec![KeyboardShortcut::new(modifiers, key)]);
        self.config.set_hotkeys(self.hotkeys.overrides());
        self.save_config();
    }
}

impl App for BrainForgeApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut Frame) {
        let ctx = ui.ctx().clone();
        apply_ctrl_scroll_zoom(&ctx);
        if ctx.input(|input| input.viewport().close_requested()) {
            self.close_vault();
            self.config.set_zoom(ctx.zoom_factor());
            self.save_config();
        }

        self.services.fonts.poll(&ctx);
        if self.themes.as_mut().is_some_and(ThemeLibrary::poll) {
            self.apply_appearance(&ctx);
        }
        self.record_hotkey(&ctx);
        self.dispatch_hotkeys(&ctx);
        self.crash_notice(&ctx);
        self.ribbon(ui);
        self.settings_window(&ctx);
        // The closure borrows only `self.workspace`, so `self.palette` can be borrowed
        // mutably at the same time (closures capture the fields they use).
        let workspace = &self.workspace;
        let available = |command| {
            workspace
                .as_ref()
                .is_none_or(|open| open.command_available(command))
        };
        let plugin_commands = workspace.as_ref().map(|open| open.plugin_commands());
        let chosen = self.palette.show(
            &ctx,
            &self.hotkeys,
            available,
            plugin_commands.as_deref().unwrap_or_default(),
        );
        let plugin_command = match chosen {
            Some(Chosen::Plugin(index)) => plugin_commands
                .as_deref()
                .and_then(|commands| commands.get(index))
                .cloned(),
            _ => None,
        };
        drop(plugin_commands);
        match (chosen, plugin_command, &mut self.workspace) {
            (Some(Chosen::Command(command)), _, _) => self.run_command(&ctx, command),
            (_, Some(command), Some(workspace)) => workspace.run_plugin_command(&command),
            _ => {}
        }
        let safe_mode = self.safe_mode();
        if let Some(workspace) = &mut self.workspace {
            // Plugins start on the first frame, once safe mode is known.
            workspace.set_plugin_safe_mode(safe_mode);
            let mut io = WorkspaceIo {
                clipboard: self.services.clipboard.as_mut(),
                opener: self.services.opener.as_ref(),
                code_theme: theme::code_theme(&ctx.global_style().visuals),
            };
            workspace.show(ui, &mut io);
            if let Some(request) = workspace.take_export_request()
                && let Some(destination) = self.services.dialog.save_file(
                    request.format.title(),
                    &request.file_name(),
                    request.format.extension(),
                )
            {
                workspace.export(&request, &destination);
            }
            return;
        }
        let action = CentralPanel::default()
            .show(ui, |ui| {
                picker::show(
                    ui,
                    &mut self.picker,
                    self.config.recent_vaults(),
                    self.services.dialog.as_ref(),
                )
            })
            .inner;
        match action {
            Some(PickerAction::Open(folder)) => self.open_vault(&ctx, &folder),
            Some(PickerAction::Forget(folder)) => {
                self.config.forget_vault(&folder);
                self.save_config();
            }
            None => {}
        }
    }
}

/// Use the translation `language` from the locales folder, or English for `None` or
/// an unreadable file.
fn install_language(paths: &AppPaths, language: Option<&str>) {
    let catalog = language
        .zip(paths.user_folder(LOCALES_FOLDER))
        .and_then(|(code, folder)| {
            TomlFolder::<Locale>::read_one(&folder, code)
                .map_err(|error| tracing::warn!(%error, "using English"))
                .ok()
        });
    i18n::install(catalog.as_ref().map(Catalog::new));
}

/// Cache file for a vault: a hash of its folder, so each vault gets its own file.
fn cache_file_name(root: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    format!("{:016x}.cache", hasher.finish())
}

/// Scale the whole UI by this frame's Ctrl+scroll (or pinch) zoom, within [`ZOOM_RANGE`].
/// Ctrl+= and Ctrl+- are the zoom commands (see [`BrainForgeApp::run_command`]).
fn apply_ctrl_scroll_zoom(ctx: &Context) {
    // `ctx.input` takes a closure because egui guards its input state with a lock.
    let zoom_delta = ctx.input(|input| input.zoom_delta());
    if zoom_delta != 1.0 {
        let zoom = (ctx.zoom_factor() * zoom_delta).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
        ctx.set_zoom_factor(zoom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::NoteLayout;
    use crate::theme::ThemeChoice;
    use egui::accesskit::Role;
    use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, Theme, TouchPhase, Vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    struct NoDialog;

    impl FolderDialog for NoDialog {
        fn pick_folder(&self, _title: &str) -> Option<PathBuf> {
            None
        }

        fn save_file(&self, _title: &str, _file_name: &str, _extension: &str) -> Option<PathBuf> {
            None
        }
    }

    struct NoClipboard;

    impl ImageClipboard for NoClipboard {
        fn image(&mut self) -> Option<crate::attachments::ClipboardImage> {
            None
        }
    }

    fn fake_services() -> Services {
        Services {
            dialog: Box::new(NoDialog),
            clipboard: Box::new(NoClipboard),
            opener: Box::new(|_: &str| {}),
            fonts: SystemFonts::with_database(crate::fonts::tests::builtin_database()),
        }
    }

    fn harness_with(config: &Path) -> Harness<'static, BrainForgeApp> {
        let paths = AppPaths {
            config: Some(config.to_path_buf()),
            cache_dir: config.parent().map(Path::to_path_buf),
            crash_reports: config.parent().map(|folder| folder.join("reports")),
        };
        Harness::builder()
            .with_size(Vec2::new(1000.0, 700.0))
            // Background jobs (backlink search, indexing) may finish a few frames late
            // on slow machines and ask for repaints of their own.
            .with_max_steps(16)
            .build_eframe(move |creation_context| {
                BrainForgeApp::with_parts(&creation_context.egui_ctx, paths, fake_services())
            })
    }

    #[test]
    fn a_crash_in_the_last_run_is_reported_once() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let report = crash::write_report(&folder.path().join("reports"), "boom").unwrap();
        let mut harness = harness_with(&config);
        harness.run();

        // Act
        harness.get_by_label("BrainForge closed unexpectedly");
        harness.get_by_label(&report.display().to_string());
        harness.get_by_label("OK").click();
        harness.run();

        // Assert
        assert!(
            harness
                .query_by_label("BrainForge closed unexpectedly")
                .is_none()
        );
        assert!(
            harness_with(&config)
                .query_by_label("BrainForge closed unexpectedly")
                .is_none()
        );
    }

    fn harness() -> Harness<'static, BrainForgeApp> {
        Harness::new_eframe(|creation_context| {
            BrainForgeApp::with_parts(
                &creation_context.egui_ctx,
                AppPaths::default(),
                fake_services(),
            )
        })
    }

    fn ctrl_scroll(harness: &mut Harness<'_, BrainForgeApp>, lines: f32) {
        harness.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: Vec2::new(0.0, lines),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::CTRL,
        });
        harness.run();
    }

    fn vault_with_note() -> tempfile::TempDir {
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(
            vault.path().join("Welcome.md"),
            "# Welcome\n\nHello [[Other]]\n",
        )
        .unwrap();
        vault
    }

    #[test]
    fn window_icon_decodes_to_512_square() {
        let icon = window_icon().unwrap();

        assert_eq!((icon.width, icon.height), (512, 512));
    }

    #[test]
    fn app_starts_dark_on_the_vault_picker() {
        let mut harness = harness();

        harness.run();

        assert_eq!(harness.ctx.theme(), Theme::Dark);
        harness.get_by_label(APP_NAME);
        harness.get_by_label("Open folder as vault");
    }

    #[test]
    fn ctrl_scroll_up_zooms_in_and_down_zooms_out() {
        let mut harness = harness();
        harness.run();

        ctrl_scroll(&mut harness, 1.0);
        let zoomed_in = harness.ctx.zoom_factor();
        ctrl_scroll(&mut harness, -2.0);
        let zoomed_out = harness.ctx.zoom_factor();

        assert!(zoomed_in > 1.0);
        assert!(zoomed_out < zoomed_in);
    }

    #[test]
    fn zoom_is_clamped_to_range() {
        let mut harness = harness();
        harness.run();

        harness.event(Event::Zoom(100.0));
        harness.run();

        assert_eq!(harness.ctx.zoom_factor(), *ZOOM_RANGE.end());
    }

    #[test]
    fn settings_window_switches_theme_and_saves_it() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let mut harness = harness_with(&config);
        harness.run();

        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("Appearance").click();
        harness.run();
        harness.get_by_label("Light").click();
        harness.run();

        assert_eq!(harness.ctx.theme(), Theme::Light);
        assert_eq!(
            AppConfig::load(&config).unwrap().theme(),
            ThemeChoice::Light
        );
    }

    #[test]
    fn last_vault_reopens_with_explorer_and_sidebars() {
        let folder = tempfile::tempdir().unwrap();
        let config_path = folder.path().join("settings.toml");
        let vault = vault_with_note();
        let mut config = AppConfig::default();
        config.remember_vault(vault.path().to_path_buf());
        config.save(&config_path).unwrap();

        let mut harness = harness_with(&config_path);
        harness.run();

        assert!(harness.state().workspace().is_some());
        harness.get_by_label("Welcome").click();
        harness.run();
        harness.get_by_label("Backlinks");
        harness.get_by_label("Outline");
        harness.get_by_label("Toggle file explorer").click();
        harness.run();
        assert!(!harness.state().workspace().unwrap().left_open());
    }

    #[test]
    fn ctrl_p_opens_the_command_palette_and_ctrl_equals_zooms() {
        let mut harness = harness();
        harness.run();

        harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::P);
        harness.run();
        harness.get_by_label("Command palette");
        harness.key_press(egui::Key::Escape);
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::Equals);
        harness.run();

        assert!(!harness.state().palette.is_open());
        assert!(harness.ctx.zoom_factor() > 1.0);
    }

    #[test]
    fn hotkeys_are_rebound_in_settings_and_saved() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let mut harness = harness_with(&config);
        harness.run();
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("Hotkeys").click();
        harness.run();

        let filter = harness.get_by_role_and_label(egui::Role::TextInput, "Find a command");
        filter.focus();
        filter.type_text("toggle bold");
        harness.run();
        harness.get_by_label("Ctrl+B").click();
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::B);
        harness.run();

        let saved = AppConfig::load(&config).unwrap();
        assert_eq!(
            saved.hotkeys().get("editor:toggle-bold").map(Vec::len),
            Some(1)
        );
        assert_ne!(
            harness.state().hotkeys.keys(Command::Bold),
            Command::Bold.default_keys()
        );
    }

    /// Open the settings window at `page`.
    fn open_settings(harness: &mut Harness<'_, BrainForgeApp>, page: &str) {
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label(page).click();
        harness.run();
    }

    /// Step the app until `done` holds, failing after a few seconds.
    fn run_until(harness: &mut Harness<'_, BrainForgeApp>, done: impl Fn(&Context) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done(&harness.ctx) {
            assert!(std::time::Instant::now() < deadline, "condition never held");
            std::thread::sleep(std::time::Duration::from_millis(20));
            harness.run();
        }
    }

    #[test]
    fn user_themes_apply_save_and_reload_when_edited() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let themes = folder.path().join(THEMES_FOLDER);
        std::fs::create_dir_all(&themes).unwrap();
        let theme_file = themes.join("forest.toml");
        std::fs::write(
            &theme_file,
            "name = \"Forest\"\n[colors]\npanel = \"#1b2b22\"\n",
        )
        .unwrap();
        std::fs::write(themes.join("broken.toml"), "name = 3").unwrap();
        let mut harness = harness_with(&config);
        harness.run();
        open_settings(&mut harness, "Appearance");

        // Act
        harness.get_by_label("Forest").click();
        harness.run();

        // Assert
        let panel = |ctx: &Context| ctx.global_style().visuals.panel_fill;
        assert_eq!(
            panel(&harness.ctx),
            egui::Color32::from_rgb(0x1b, 0x2b, 0x22)
        );
        assert_eq!(
            AppConfig::load(&config).unwrap().custom_theme(),
            Some("forest")
        );
        assert!(harness.query_by_label_contains("broken.toml").is_some());

        // Act: edit the theme file while it is in use.
        std::fs::write(
            &theme_file,
            "name = \"Forest\"\nbase = \"light\"\n[colors]\npanel = \"#eef5ee\"\n",
        )
        .unwrap();

        // Assert
        run_until(&mut harness, |ctx| {
            ctx.global_style().visuals.panel_fill == egui::Color32::from_rgb(0xee, 0xf5, 0xee)
        });
        assert_eq!(harness.ctx.theme(), Theme::Light);
    }

    #[test]
    fn fonts_are_picked_from_the_installed_families_and_saved() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let mut harness = harness_with(&config);
        harness.run();
        open_settings(&mut harness, "Appearance");

        // Act
        harness
            .get_by_role_and_label(Role::ComboBox, "Monospace font")
            .click();
        harness.run();
        harness.get_by_label("Hack").click();
        harness.run();

        // Assert
        run_until(&mut harness, |ctx| {
            ctx.fonts(|fonts| {
                fonts.definitions().families[&egui::FontFamily::Monospace][0] == "system:Hack"
            })
        });
        assert_eq!(
            AppConfig::load(&config)
                .unwrap()
                .fonts()
                .monospace
                .as_deref(),
            Some("Hack")
        );
    }

    #[test]
    fn safe_mode_is_saved_from_the_plugins_page() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let mut harness = harness_with(&config);
        harness.run();
        open_settings(&mut harness, "Plugins");

        // Act
        harness.get_by_label("Safe mode").click();
        harness.run();

        // Assert
        assert!(AppConfig::load(&config).unwrap().safe_mode());
        harness.get_by_label("Open a vault to manage its plugins.");
    }

    #[test]
    fn editor_layout_applies_at_once_and_is_saved() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("settings.toml");
        let mut harness = harness_with(&config);
        harness.run();
        open_settings(&mut harness, "Editor");

        // Act
        harness.get_by_label("Readable line length").click();
        harness.run();
        harness
            .get_by_role_and_label(egui::Role::Slider, "Text size")
            .click();
        harness.run();

        // Assert
        let saved = AppConfig::load(&config).unwrap().layout();
        let shown = NoteLayout::of(&harness.ctx);
        assert!(!saved.readable_line_length);
        assert_ne!(saved.text_size, NoteLayout::default().text_size);
        assert_eq!(shown, saved);
    }

    #[test]
    fn vault_pages_need_a_vault_and_save_into_it() {
        // Arrange
        let folder = tempfile::tempdir().unwrap();
        let config_path = folder.path().join("settings.toml");
        let mut harness = harness_with(&config_path);
        harness.run();
        open_settings(&mut harness, "Files and links");
        let without_vault = harness
            .query_by_label("Open a vault to change its settings.")
            .is_some();
        let vault = vault_with_note();
        let mut config = AppConfig::default();
        config.remember_vault(vault.path().to_path_buf());
        config.save(&config_path).unwrap();
        let mut harness = harness_with(&config_path);
        harness.run();
        open_settings(&mut harness, "Files and links");

        // Act
        harness.get_by_label("Use [[Wikilinks]]").click();
        harness.run();
        harness.get_by_label("Relative path to the note").click();
        harness.run();

        // Assert
        assert!(without_vault);
        let saved =
            std::fs::read_to_string(vault.path().join(".brainforge/settings.toml")).unwrap();
        assert!(saved.contains("use_markdown_links = true"), "{saved}");
        assert!(saved.contains("link_format = \"relative\""), "{saved}");
        let workspace = harness.state().workspace().unwrap();
        assert!(workspace.vault_settings().use_markdown_links());
    }

    #[test]
    fn closing_the_window_saves_zoom() {
        let folder = tempfile::tempdir().unwrap();
        let config_path = folder.path().join("settings.toml");
        let mut harness = harness_with(&config_path);
        harness.run();
        ctrl_scroll(&mut harness, 1.0);
        let zoom = harness.ctx.zoom_factor();

        harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        harness.run();

        assert_eq!(AppConfig::load(&config_path).unwrap().zoom(), zoom);
    }
}
