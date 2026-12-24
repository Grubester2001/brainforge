//! Core feature modules (daily and periodic notes, templates, unique notes, random
//! note, word count, slash commands, note composer, file recovery, format converter,
//! bases, canvas), each of which can be turned off.
//!
//! Module settings belong to the vault and live in `.brainforge/modules.toml`. A vault
//! without that file starts from Obsidian's settings for the same features
//! (`.obsidian/core-plugins.json`, `daily-notes.json`, `templates.json`,
//! `zk-prefixer.json`), so folders and formats carry over.

pub mod converter;
pub mod dates;
pub mod templates;

use anyhow::{Context as _, Result};
use brainforge_core::{Vault, VaultFs, VaultPath};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::Command;
use crate::workspace::write_vault_file;

/// Where module settings are stored in a vault.
const SETTINGS_FILE: &str = ".brainforge/modules.toml";

/// A feature that can be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    /// One note per day.
    DailyNotes,
    /// One note per week and per month.
    PeriodicNotes,
    /// Insert template files and the date or time.
    Templates,
    /// Notes named by a timestamp.
    UniqueNotes,
    /// Open a random note.
    RandomNote,
    /// Word and character counts in the status bar.
    WordCount,
    /// Run commands by typing `/` in the editor.
    SlashCommands,
    /// Merge notes and extract a selection into a new note.
    NoteComposer,
    /// Snapshots of notes before they are saved over, and a restore dialog.
    FileRecovery,
    /// Rewrite notes from other apps' Markdown into Obsidian's.
    FormatConverter,
    /// Database views: `.base` files shown as tables of notes.
    Bases,
    /// Canvases: `.canvas` files of cards and edges.
    Canvas,
}

impl Module {
    /// Every module, in settings order.
    pub const ALL: [Self; 12] = [
        Self::DailyNotes,
        Self::PeriodicNotes,
        Self::Templates,
        Self::UniqueNotes,
        Self::RandomNote,
        Self::WordCount,
        Self::SlashCommands,
        Self::NoteComposer,
        Self::FileRecovery,
        Self::FormatConverter,
        Self::Bases,
        Self::Canvas,
    ];

    /// Name shown in settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::DailyNotes => "Daily notes",
            Self::PeriodicNotes => "Periodic notes (weekly, monthly)",
            Self::Templates => "Templates",
            Self::UniqueNotes => "Unique note creator",
            Self::RandomNote => "Random note",
            Self::WordCount => "Word count",
            Self::SlashCommands => "Slash commands",
            Self::NoteComposer => "Note composer",
            Self::FileRecovery => "File recovery",
            Self::FormatConverter => "Format converter",
            Self::Bases => "Bases (database views)",
            Self::Canvas => "Canvas",
        }
    }

    /// Obsidian's id for the same core plugin, if it has one.
    fn obsidian_id(self) -> Option<&'static str> {
        match self {
            Self::DailyNotes => Some("daily-notes"),
            Self::Templates => Some("templates"),
            Self::UniqueNotes => Some("zk-prefixer"),
            Self::RandomNote => Some("random-note"),
            Self::WordCount => Some("word-count"),
            Self::SlashCommands => Some("slash-command"),
            Self::NoteComposer => Some("note-composer"),
            Self::FileRecovery => Some("file-recovery"),
            Self::FormatConverter => Some("markdown-importer"),
            Self::Bases => Some("bases"),
            Self::Canvas => Some("canvas"),
            Self::PeriodicNotes => None,
        }
    }

    /// The module a command belongs to (`None`: always available).
    pub fn of(command: Command) -> Option<Self> {
        match command {
            Command::DailyNote | Command::PreviousDailyNote | Command::NextDailyNote => {
                Some(Self::DailyNotes)
            }
            Command::WeeklyNote | Command::MonthlyNote => Some(Self::PeriodicNotes),
            Command::InsertTemplate | Command::InsertDate | Command::InsertTime => {
                Some(Self::Templates)
            }
            Command::UniqueNote => Some(Self::UniqueNotes),
            Command::RandomNote => Some(Self::RandomNote),
            Command::MergeNote | Command::ExtractSelection => Some(Self::NoteComposer),
            Command::FileRecovery => Some(Self::FileRecovery),
            Command::FormatConverter => Some(Self::FormatConverter),
            Command::NewBase => Some(Self::Bases),
            Command::NewCanvas => Some(Self::Canvas),
            _ => None,
        }
    }
}

/// Where a kind of periodic note lives and what it is named.
///
/// Each series has its own default format, so only the folder and template fall back
/// to empty when missing from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteSeries {
    /// Folder for new notes ("" is the vault root).
    #[serde(default)]
    pub folder: String,
    /// File name as a moment.js date format; `/` makes subfolders.
    pub format: String,
    /// Template note for new notes ("" for none), with or without `.md`.
    #[serde(default)]
    pub template: String,
}

impl NoteSeries {
    fn with_format(format: &str) -> Self {
        Self {
            folder: String::new(),
            format: format.to_owned(),
            template: String::new(),
        }
    }

    /// Path of the note for `when`.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder or formatted name is not a valid path.
    pub fn path_for(&self, when: NaiveDateTime) -> Result<VaultPath> {
        let name = dates::format_date(&self.format, when);
        let folder = self.folder.trim_matches('/');
        let full = if folder.is_empty() {
            format!("{name}.md")
        } else {
            format!("{folder}/{name}.md")
        };
        VaultPath::new(&full).with_context(|| format!("invalid note path {full:?}"))
    }

    /// The date of the note at `path`, if it is one of this series' notes.
    pub fn date_of(&self, path: &VaultPath) -> Option<NaiveDate> {
        let folder = self.folder.trim_matches('/');
        let relative = if folder.is_empty() {
            path.as_str()
        } else {
            path.as_str().strip_prefix(folder)?.strip_prefix('/')?
        };
        dates::parse_date(&self.format, relative.strip_suffix(".md")?)
    }
}

/// Daily note settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyNotes {
    /// Turned on.
    pub enabled: bool,
    /// Folder, format and template.
    #[serde(flatten)]
    pub series: NoteSeries,
    /// Open today's note when the vault opens.
    pub open_on_startup: bool,
}

impl Default for DailyNotes {
    fn default() -> Self {
        Self {
            enabled: true,
            series: NoteSeries::with_format("YYYY-MM-DD"),
            open_on_startup: false,
        }
    }
}

/// Weekly and monthly note settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeriodicNotes {
    /// Turned on.
    pub enabled: bool,
    /// Weekly notes.
    pub weekly: NoteSeries,
    /// Monthly notes.
    pub monthly: NoteSeries,
}

impl Default for PeriodicNotes {
    fn default() -> Self {
        Self {
            enabled: false,
            weekly: NoteSeries::with_format("gggg-[W]ww"),
            monthly: NoteSeries::with_format("YYYY-MM"),
        }
    }
}

/// Template settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Templates {
    /// Turned on.
    pub enabled: bool,
    /// Folder holding template notes.
    pub folder: String,
    /// Format of `{{date}}` and "Insert current date".
    pub date_format: String,
    /// Format of `{{time}}` and "Insert current time".
    pub time_format: String,
}

impl Default for Templates {
    fn default() -> Self {
        Self {
            enabled: true,
            folder: String::new(),
            date_format: "YYYY-MM-DD".to_owned(),
            time_format: "HH:mm".to_owned(),
        }
    }
}

/// Unique note creator settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UniqueNotes {
    /// Turned on.
    pub enabled: bool,
    /// Folder, timestamp format and template.
    #[serde(flatten)]
    pub series: NoteSeries,
}

impl Default for UniqueNotes {
    fn default() -> Self {
        Self {
            enabled: false,
            series: NoteSeries::with_format("YYYYMMDDHHmm"),
        }
    }
}

/// File recovery settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileRecovery {
    /// Turned on.
    pub enabled: bool,
    /// Least time between two snapshots of one note, in minutes (0: every save).
    pub interval_minutes: u32,
    /// Snapshots older than this many days are deleted when the vault opens.
    pub keep_days: u32,
}

impl Default for FileRecovery {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_minutes: 5,
            keep_days: 7,
        }
    }
}

/// A module with nothing to set but on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toggle {
    /// Turned on.
    pub enabled: bool,
}

impl Toggle {
    const ON: Self = Self { enabled: true };
    const OFF: Self = Self { enabled: false };
}

impl Default for Toggle {
    fn default() -> Self {
        Self::ON
    }
}

/// Every module's settings. The defaults match Obsidian's core plugin defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModuleSettings {
    /// Daily notes.
    pub daily_notes: DailyNotes,
    /// Weekly and monthly notes.
    pub periodic_notes: PeriodicNotes,
    /// Templates.
    pub templates: Templates,
    /// Unique note creator.
    pub unique_notes: UniqueNotes,
    /// Random note.
    pub random_note: Toggle,
    /// Word count.
    pub word_count: Toggle,
    /// Slash commands.
    pub slash_commands: Toggle,
    /// Note composer.
    pub note_composer: Toggle,
    /// File recovery.
    pub file_recovery: FileRecovery,
    /// Format converter.
    pub format_converter: Toggle,
    /// Bases.
    pub bases: Toggle,
    /// Canvas.
    pub canvas: Toggle,
}

impl Default for ModuleSettings {
    fn default() -> Self {
        Self {
            daily_notes: DailyNotes::default(),
            periodic_notes: PeriodicNotes::default(),
            templates: Templates::default(),
            unique_notes: UniqueNotes::default(),
            random_note: Toggle::OFF,
            word_count: Toggle::ON,
            slash_commands: Toggle::OFF,
            note_composer: Toggle::ON,
            file_recovery: FileRecovery::default(),
            format_converter: Toggle::OFF,
            bases: Toggle::ON,
            canvas: Toggle::ON,
        }
    }
}

impl ModuleSettings {
    /// Load the vault's module settings, or start from its Obsidian settings.
    ///
    /// # Errors
    ///
    /// Returns an error if `.brainforge/modules.toml` exists but cannot be read or parsed.
    pub fn load(vault: &Vault) -> Result<Self> {
        let path = VaultPath::new(SETTINGS_FILE)?;
        match vault.fs().read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).context("modules.toml is not UTF-8")?;
                toml::from_str(&text).with_context(|| format!("invalid {SETTINGS_FILE}"))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::from_obsidian(|name| {
                    let path = VaultPath::new(&format!(".obsidian/{name}")).ok()?;
                    serde_json::from_slice(&vault.fs().read(&path).ok()?).ok()
                }))
            }
            Err(error) => Err(error).with_context(|| format!("cannot read {SETTINGS_FILE}")),
        }
    }

    /// Save to `.brainforge/modules.toml`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save(&self, vault: &Vault) -> Result<()> {
        let text = toml::to_string_pretty(self).context("cannot encode module settings")?;
        write_vault_file(vault, &VaultPath::new(SETTINGS_FILE)?, text.as_bytes())
    }

    /// Settings taken from Obsidian's files, read through `json(file name)`.
    fn from_obsidian(json: impl Fn(&str) -> Option<Value>) -> Self {
        let mut settings = Self::default();
        let text = |value: &Value, key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        if let Some(daily) = json("daily-notes.json") {
            let series = &mut settings.daily_notes.series;
            series.folder = text(&daily, "folder").unwrap_or_default();
            series.format = text(&daily, "format").unwrap_or(series.format.clone());
            series.template = text(&daily, "template").unwrap_or_default();
            settings.daily_notes.open_on_startup = daily
                .get("autorun")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        }
        if let Some(templates) = json("templates.json") {
            let current = &mut settings.templates;
            current.folder = text(&templates, "folder").unwrap_or_default();
            current.date_format =
                text(&templates, "dateFormat").unwrap_or(current.date_format.clone());
            current.time_format =
                text(&templates, "timeFormat").unwrap_or(current.time_format.clone());
        }
        if let Some(unique) = json("zk-prefixer.json") {
            let series = &mut settings.unique_notes.series;
            series.folder = text(&unique, "folder").unwrap_or_default();
            series.format = text(&unique, "format").unwrap_or(series.format.clone());
            series.template = text(&unique, "template").unwrap_or_default();
        }
        if let Some(plugins) = json("core-plugins.json") {
            for module in Module::ALL {
                if let Some(id) = module.obsidian_id() {
                    settings.set_enabled(module, core_plugin_enabled(&plugins, id));
                }
            }
        }
        settings
    }

    /// True if `module` is turned on.
    pub fn enabled(&self, module: Module) -> bool {
        match module {
            Module::DailyNotes => self.daily_notes.enabled,
            Module::PeriodicNotes => self.periodic_notes.enabled,
            Module::Templates => self.templates.enabled,
            Module::UniqueNotes => self.unique_notes.enabled,
            Module::RandomNote => self.random_note.enabled,
            Module::WordCount => self.word_count.enabled,
            Module::SlashCommands => self.slash_commands.enabled,
            Module::NoteComposer => self.note_composer.enabled,
            Module::FileRecovery => self.file_recovery.enabled,
            Module::FormatConverter => self.format_converter.enabled,
            Module::Bases => self.bases.enabled,
            Module::Canvas => self.canvas.enabled,
        }
    }

    /// Turn `module` on or off.
    pub fn set_enabled(&mut self, module: Module, on: bool) {
        *self.enabled_mut(module) = on;
    }

    /// The on/off switch of `module`.
    pub fn enabled_mut(&mut self, module: Module) -> &mut bool {
        match module {
            Module::DailyNotes => &mut self.daily_notes.enabled,
            Module::PeriodicNotes => &mut self.periodic_notes.enabled,
            Module::Templates => &mut self.templates.enabled,
            Module::UniqueNotes => &mut self.unique_notes.enabled,
            Module::RandomNote => &mut self.random_note.enabled,
            Module::WordCount => &mut self.word_count.enabled,
            Module::SlashCommands => &mut self.slash_commands.enabled,
            Module::NoteComposer => &mut self.note_composer.enabled,
            Module::FileRecovery => &mut self.file_recovery.enabled,
            Module::FormatConverter => &mut self.format_converter.enabled,
            Module::Bases => &mut self.bases.enabled,
            Module::Canvas => &mut self.canvas.enabled,
        }
    }

    /// True unless `command` belongs to a module that is turned off.
    pub fn allows(&self, command: Command) -> bool {
        Module::of(command).is_none_or(|module| self.enabled(module))
    }
}

/// True if Obsidian's `core-plugins.json` turns plugin `id` on. Newer versions write a
/// map of id to enabled, older ones a list of the enabled ids.
fn core_plugin_enabled(plugins: &Value, id: &str) -> bool {
    match plugins {
        Value::Object(map) => map.get(id).and_then(Value::as_bool).unwrap_or(false),
        Value::Array(list) => list.iter().any(|item| item.as_str() == Some(id)),
        _ => false,
    }
}

/// The first day of the week (Sunday, as in moment's English weeks) holding `date`.
pub fn week_start(date: NaiveDate) -> NaiveDate {
    date - chrono::Days::new(u64::from(date.weekday().num_days_from_sunday()))
}

/// The first day of the month holding `date`.
pub fn month_start(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

/// The next existing note of a series after (or before) `from`.
///
/// # Arguments
///
/// * `series` - Folder and format
/// * `paths` - Candidate notes (every note in the vault)
/// * `from` - The date to step from
/// * `forward` - Later notes when true, earlier ones when false
///
/// # Returns
///
/// The nearest note's path, if any
pub fn adjacent_note<'a>(
    series: &NoteSeries,
    paths: impl Iterator<Item = &'a VaultPath>,
    from: NaiveDate,
    forward: bool,
) -> Option<&'a VaultPath> {
    let dated = paths.filter_map(|path| Some((series.date_of(path)?, path)));
    if forward {
        dated
            .filter(|(date, _)| *date > from)
            .min_by_key(|(date, _)| *date)
    } else {
        dated
            .filter(|(date, _)| *date < from)
            .max_by_key(|(date, _)| *date)
    }
    .map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn defaults_follow_obsidian_and_commands_follow_modules() {
        let mut settings = ModuleSettings::default();

        assert!(settings.allows(Command::DailyNote));
        assert!(!settings.allows(Command::RandomNote));
        assert!(settings.allows(Command::QuickSwitcher));
        settings.set_enabled(Module::DailyNotes, false);
        assert!(!settings.allows(Command::NextDailyNote));
        assert!(Module::ALL.iter().all(|module| !module.label().is_empty()));
    }

    #[test]
    fn obsidian_settings_seed_folders_formats_and_switches() {
        let files = HashMap::from([
            (
                "daily-notes.json",
                json!({"folder": "Journal", "format": "DD-MM-YYYY", "autorun": true}),
            ),
            (
                "templates.json",
                json!({"folder": "Templates", "timeFormat": "h:mm A"}),
            ),
            ("zk-prefixer.json", json!({"format": "YYYYMMDDHHmmss"})),
            (
                "core-plugins.json",
                json!({"daily-notes": true, "templates": false, "random-note": true}),
            ),
        ]);

        let settings = ModuleSettings::from_obsidian(|name| files.get(name).cloned());

        assert_eq!(settings.daily_notes.series.folder, "Journal");
        assert_eq!(settings.daily_notes.series.format, "DD-MM-YYYY");
        assert!(settings.daily_notes.open_on_startup);
        assert_eq!(settings.templates.folder, "Templates");
        assert_eq!(settings.templates.date_format, "YYYY-MM-DD");
        assert_eq!(settings.templates.time_format, "h:mm A");
        assert_eq!(settings.unique_notes.series.format, "YYYYMMDDHHmmss");
        assert!(settings.enabled(Module::DailyNotes));
        assert!(!settings.enabled(Module::Templates));
        assert!(settings.enabled(Module::RandomNote));
        assert!(!settings.enabled(Module::WordCount));
    }

    #[test]
    fn old_core_plugin_lists_and_missing_files_are_understood() {
        let list = ModuleSettings::from_obsidian(|name| {
            (name == "core-plugins.json").then(|| json!(["word-count", "slash-command"]))
        });
        let none = ModuleSettings::from_obsidian(|_| None);

        assert!(list.enabled(Module::SlashCommands));
        assert!(!list.enabled(Module::DailyNotes));
        assert_eq!(none, ModuleSettings::default());
    }

    #[test]
    fn settings_round_trip_through_toml() {
        let mut settings = ModuleSettings::default();
        settings.periodic_notes.weekly.folder = "Weeks".to_owned();
        settings.set_enabled(Module::SlashCommands, true);

        let text = toml::to_string_pretty(&settings).unwrap();

        assert_eq!(toml::from_str::<ModuleSettings>(&text).unwrap(), settings);
        assert_eq!(
            toml::from_str::<ModuleSettings>("").unwrap(),
            ModuleSettings::default()
        );
    }

    #[test]
    fn series_paths_and_dates_round_trip() {
        let series = NoteSeries {
            folder: "Journal/".to_owned(),
            format: "YYYY/MM/YYYY-MM-DD".to_owned(),
            template: String::new(),
        };
        let when = date(2026, 3, 9).and_hms_opt(8, 0, 0).unwrap();

        let path = series.path_for(when).unwrap();

        assert_eq!(path.as_str(), "Journal/2026/03/2026-03-09.md");
        assert_eq!(series.date_of(&path), Some(date(2026, 3, 9)));
        assert_eq!(
            series.date_of(&VaultPath::new("Other/2026-03-09.md").unwrap()),
            None
        );
    }

    #[test]
    fn adjacent_note_skips_gaps_and_other_notes() {
        let series = NoteSeries::with_format("YYYY-MM-DD");
        let paths: Vec<VaultPath> = [
            "2026-01-01.md",
            "2026-01-05.md",
            "Ideas.md",
            "2026-01-09.md",
        ]
        .iter()
        .map(|name| VaultPath::new(name).unwrap())
        .collect();

        let next = adjacent_note(&series, paths.iter(), date(2026, 1, 5), true);
        let previous = adjacent_note(&series, paths.iter(), date(2026, 1, 3), false);
        let none = adjacent_note(&series, paths.iter(), date(2026, 1, 9), true);

        assert_eq!(next.unwrap().as_str(), "2026-01-09.md");
        assert_eq!(previous.unwrap().as_str(), "2026-01-01.md");
        assert_eq!(none, None);
    }

    #[test]
    fn period_starts() {
        assert_eq!(week_start(date(2026, 1, 7)), date(2026, 1, 4));
        assert_eq!(month_start(date(2026, 1, 31)), date(2026, 1, 1));
    }
}
