//! The workspace side of the core modules: their commands, the template and merge
//! choosers, and the module settings panel.
//!
//! The settings and the date and template logic live in [`crate::modules`]; this file
//! turns them into notes, tabs and edits.

use std::hash::{BuildHasher, RandomState};
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use brainforge_core::{VaultError, VaultPath};
use chrono::{Local, NaiveDate, NaiveDateTime};
use egui::{CollapsingHeader, Context, DragValue, TextEdit, Ui};

use super::util::unique_path;
use super::{Dialog, OpenIn, Tab, Workspace};
use crate::commands::Command;
use crate::fuzzy::rank;
use crate::modules::templates::{TemplateContext, expand};
use crate::modules::{
    Module, NoteSeries, adjacent_note, dates::format_date, month_start, week_start,
};
use crate::palette::{ListItem, ListOutcome, ListState, MAX_ROWS, show_list};

/// Longest note name taken from the first line of an extracted selection.
const EXTRACT_NAME_CHARS: usize = 60;

/// What an open chooser picks a note for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// A template to insert into the active note.
    Template,
    /// The note to merge this one into.
    MergeInto(VaultPath),
}

/// A popup list of notes (templates, or merge targets).
#[derive(Debug, Clone)]
pub struct Chooser {
    purpose: Purpose,
    list: ListState,
}

/// Which periodic note a command opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    Day,
    Week,
    Month,
}

/// The current local date and time (what "today" means to the user).
fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// A note name from the first line of `text`: heading marks and characters that are
/// not allowed in file names removed, at most [`EXTRACT_NAME_CHARS`] characters.
fn name_from_text(text: &str) -> String {
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let name: String = first
        .trim_start_matches(|c: char| c == '#' || c.is_whitespace())
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .filter(|c| !matches!(c, '#' | '^' | '[' | ']'))
        .take(EXTRACT_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Untitled".to_owned()
    } else {
        name.to_owned()
    }
}

/// The vault path of a template name as settings hold it (with or without `.md`).
fn template_path(name: &str) -> Result<VaultPath> {
    let name = name.trim().trim_matches('/');
    let full = if name.ends_with(".md") {
        name.to_owned()
    } else {
        format!("{name}.md")
    };
    VaultPath::new(&full).with_context(|| format!("invalid template path {full:?}"))
}

/// Draw a one-line text field with a label; true if it changed.
fn text_setting(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        let label = ui.label(label);
        ui.add(TextEdit::singleline(value).desired_width(200.0))
            .labelled_by(label.id)
            .changed()
    })
    .inner
}

/// Draw the folder, format and template fields of a note series; true if any changed.
fn series_settings(ui: &mut Ui, series: &mut NoteSeries) -> bool {
    let mut changed = text_setting(ui, "Folder", &mut series.folder);
    changed |= text_setting(ui, "Date format", &mut series.format);
    changed | text_setting(ui, "Template", &mut series.template)
}

impl Workspace {
    /// True if `command` can run: it belongs to no module, or to one that is on.
    ///
    /// # Arguments
    ///
    /// * `command` - The command to check
    pub fn command_available(&self, command: Command) -> bool {
        self.modules.allows(command)
    }

    /// Run a module's command. Commands of modules that are off do nothing, so
    /// hotkeys of a disabled module have no effect.
    ///
    /// # Returns
    ///
    /// False if `command` belongs to no module (the caller handles it)
    pub(super) fn run_module_command(&mut self, ctx: &Context, command: Command) -> bool {
        if Module::of(command).is_none() {
            return false;
        }
        if !self.modules.allows(command) {
            return true;
        }
        let today = now().date();
        match command {
            Command::DailyNote => self.open_periodic(ctx, Period::Day, today, OpenIn::Current),
            Command::PreviousDailyNote | Command::NextDailyNote => {
                self.step_daily(ctx, command == Command::NextDailyNote);
            }
            Command::WeeklyNote => self.open_periodic(ctx, Period::Week, today, OpenIn::Current),
            Command::MonthlyNote => self.open_periodic(ctx, Period::Month, today, OpenIn::Current),
            Command::InsertTemplate => {
                if self.active_editor_path().is_some() {
                    self.chooser = Some(Chooser {
                        purpose: Purpose::Template,
                        list: ListState::default(),
                    });
                }
            }
            Command::InsertDate | Command::InsertTime => {
                if self.active_editor_path().is_some() {
                    let templates = &self.modules.templates;
                    let format = if command == Command::InsertDate {
                        &templates.date_format
                    } else {
                        &templates.time_format
                    };
                    let text = format_date(format, now());
                    self.insert_into_active(&text);
                }
            }
            Command::UniqueNote => self.create_unique(ctx),
            Command::RandomNote => self.open_random(ctx),
            Command::MergeNote => {
                if let Some(path) = self.active_path().filter(|path| path.is_markdown()) {
                    self.chooser = Some(Chooser {
                        purpose: Purpose::MergeInto(path.clone()),
                        list: ListState::default(),
                    });
                }
            }
            Command::ExtractSelection => self.start_extract(),
            Command::FileRecovery => self.open_history(),
            Command::FormatConverter => self.open_converter(),
            Command::NewBase => self.create_base(ctx),
            Command::NewCanvas => self.create_canvas(ctx),
            _ => {}
        }
        true
    }

    /// Open today's daily note if the module asks for it on startup.
    pub(super) fn open_startup_note(&mut self, ctx: &Context) {
        let daily = &self.modules.daily_notes;
        if daily.enabled && daily.open_on_startup {
            self.open_periodic(ctx, Period::Day, now().date(), OpenIn::NewTab);
        }
    }

    /// Open the note of `period` holding `date`, creating it from its template.
    fn open_periodic(&mut self, ctx: &Context, period: Period, date: NaiveDate, how: OpenIn) {
        let (series, start) = match period {
            Period::Day => (&self.modules.daily_notes.series, date),
            Period::Week => (&self.modules.periodic_notes.weekly, week_start(date)),
            Period::Month => (&self.modules.periodic_notes.monthly, month_start(date)),
        };
        // `{{date}}` is the note's own date; `{{time}}` is the time it was created.
        let when = start.and_time(now().time());
        let series = series.clone();
        match self.create_in_series(&series, when, false) {
            Ok(path) => {
                self.open_file(ctx, &path, how);
            }
            Err(error) => self.error = Some(format!("Cannot open the note: {error:#}")),
        }
    }

    /// The note of `series` for `when`, created from the series' template if missing.
    /// With `unique`, a taken name gets a number instead of being reused.
    fn create_in_series(
        &mut self,
        series: &NoteSeries,
        when: NaiveDateTime,
        unique: bool,
    ) -> Result<VaultPath> {
        let path = if unique {
            let name = format_date(&series.format, when);
            unique_path(&self.vault, series.folder.trim_matches('/'), &name, "md")?
        } else {
            series.path_for(when)?
        };
        if self.vault.index().id(&path).is_some() {
            return Ok(path);
        }
        let text = self.template_text(&series.template, path.stem(), when);
        match self.vault.create_note(&path, &text) {
            Ok(_) => {
                self.invalidate(true);
                Ok(path)
            }
            Err(VaultError::AlreadyExists(_)) => Ok(path),
            Err(error) => Err(error.into()),
        }
    }

    /// The expanded text of template `name` ("" for none). A missing template is
    /// reported in the error banner and gives an empty note rather than none.
    fn template_text(&mut self, name: &str, title: &str, when: NaiveDateTime) -> String {
        if name.trim().is_empty() {
            return String::new();
        }
        let read = template_path(name).and_then(|path| {
            self.vault
                .read_text(&path)
                .with_context(|| format!("cannot read template {path}"))
        });
        match read {
            Ok(template) => {
                let templates = &self.modules.templates;
                let context = TemplateContext {
                    title,
                    when,
                    date_format: &templates.date_format,
                    time_format: &templates.time_format,
                };
                expand(&template, &context)
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                String::new()
            }
        }
    }

    /// Open the daily note before or after the active one (or today).
    fn step_daily(&mut self, ctx: &Context, forward: bool) {
        let series = &self.modules.daily_notes.series;
        let from = self
            .active_path()
            .and_then(|path| series.date_of(path))
            .unwrap_or_else(|| now().date());
        let paths = self.vault.index().files().map(|(_, path)| path);
        match adjacent_note(series, paths, from, forward).cloned() {
            Some(path) => {
                self.open_file(ctx, &path, OpenIn::Current);
            }
            None => {
                let which = if forward { "later" } else { "earlier" };
                self.error = Some(format!("No {which} daily note"));
            }
        }
    }

    /// Create a note named after the current time and open it for typing.
    fn create_unique(&mut self, ctx: &Context) {
        let series = self.modules.unique_notes.series.clone();
        match self.create_in_series(&series, now(), true) {
            Ok(path) => {
                if let Some((pane, index)) = self.open_file(ctx, &path, OpenIn::Current)
                    && let Some(view) = self
                        .pane_mut(pane)
                        .and_then(|pane| pane.tabs.get_mut(index))
                        .and_then(Tab::note_view)
                {
                    view.editor.request_focus();
                }
            }
            Err(error) => self.error = Some(format!("Cannot create a note: {error:#}")),
        }
    }

    /// Open a random note other than the active one.
    fn open_random(&mut self, ctx: &Context) {
        let active = self.active_path();
        let notes: Vec<&VaultPath> = self
            .vault
            .index()
            .files()
            .map(|(_, path)| path)
            .filter(|path| path.is_markdown() && Some(*path) != active)
            .collect();
        if notes.is_empty() {
            return;
        }
        // `RandomState` is seeded randomly per process and per instance, so hashing
        // the current instant gives a fresh, evenly spread number without a crate.
        let random = RandomState::new().hash_one(Instant::now());
        // `as usize` keeps the low bits; any of them are equally random.
        let path = notes[random as usize % notes.len()].clone();
        self.open_file(ctx, &path, OpenIn::Current);
    }

    /// Ask for the name of a note to move the active selection into.
    fn start_extract(&mut self) {
        let selection = self.active_note_tab().and_then(|(tab, docs)| {
            let path = tab.history.current()?.clone();
            let view = tab.note_view().filter(|view| !view.reading)?.editor.view();
            let doc = docs.get_mut(&path)?;
            doc.buffer.activate_view(view);
            let text = doc.buffer.selected_text();
            (!text.trim().is_empty()).then_some((path, text))
        });
        match selection {
            Some((source, text)) => {
                self.dialog = Some(Dialog::Extract {
                    name: name_from_text(&text),
                    source,
                    text,
                });
            }
            None => self.error = Some("Select some text to extract first".to_owned()),
        }
    }

    /// Create note `name` beside `source` holding `text`, and replace the selection
    /// in the active editor with a link to it.
    pub(super) fn extract(&mut self, source: &VaultPath, name: &str, text: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(anyhow!("the note needs a name"));
        }
        let path = unique_path(&self.vault, source.parent(), name, "md")?;
        self.vault.create_note(&path, text)?;
        let link = self.vault.link_text(&path, source);
        // `insert_into_active` replaces the selection, and re-indexes the vault.
        self.insert_into_active(&link);
        Ok(())
    }

    /// Append note `from` to `into`, delete `from` and point its links at `into`.
    pub(super) fn merge(
        &mut self,
        ctx: &Context,
        from: &VaultPath,
        into: &VaultPath,
    ) -> Result<()> {
        // Both notes and every note linking to `from` change on disk: save edits first.
        self.save_all(false);
        self.vault.merge(from, into)?;
        self.forget(from);
        for (path, doc) in &mut self.docs {
            doc.sync_from_disk(&self.vault, path);
        }
        self.open_file(ctx, into, OpenIn::Current);
        Ok(())
    }

    /// Draw the template or merge chooser if one is open and act on the choice.
    pub(super) fn show_chooser(&mut self, ctx: &Context) {
        let Some(mut chooser) = self.chooser.take() else {
            return;
        };
        let index = self.vault.index();
        let (title, hint, candidates): (_, _, Vec<(&VaultPath, &str)>) = match &chooser.purpose {
            Purpose::Template => {
                let folder = self.modules.templates.folder.trim_matches('/');
                let notes = index.files().filter_map(|(_, path)| {
                    let relative = if folder.is_empty() {
                        path.as_str()
                    } else {
                        path.as_str().strip_prefix(folder)?.strip_prefix('/')?
                    };
                    Some((path, relative.strip_suffix(".md")?))
                });
                ("Insert template", "Find a template...", notes.collect())
            }
            Purpose::MergeInto(from) => {
                let notes = index
                    .files()
                    .filter(|(_, path)| path.is_markdown() && *path != from)
                    .map(|(_, path)| (path, path.as_str().trim_end_matches(".md")));
                (
                    "Merge into",
                    "Choose the note to merge into...",
                    notes.collect(),
                )
            }
        };
        let ranked = rank(
            candidates,
            |(_, label)| label,
            &chooser.list.query,
            MAX_ROWS,
        );
        let items: Vec<ListItem> = ranked
            .iter()
            .map(|((_, label), found)| ListItem {
                label: (*label).to_owned(),
                positions: found.positions.clone(),
                detail: None,
            })
            .collect();
        let outcome = show_list(ctx, title, hint, &mut chooser.list, &items);
        let chosen = match outcome {
            ListOutcome::Pending => {
                self.chooser = Some(chooser);
                return;
            }
            ListOutcome::Cancelled => return,
            ListOutcome::Chosen { index, .. } => match ranked.get(index) {
                Some(((path, _), _)) => (*path).clone(),
                None => return,
            },
        };
        match chooser.purpose {
            Purpose::Template => self.insert_template(&chosen),
            Purpose::MergeInto(from) => {
                self.dialog = Some(Dialog::Merge { from, into: chosen });
            }
        }
    }

    /// Insert the expanded template `path` at the active editor's cursor.
    fn insert_template(&mut self, path: &VaultPath) {
        let Some(active) = self.active_editor_path() else {
            return;
        };
        let text = self.template_text(path.as_str(), active.stem(), now());
        self.insert_into_active(&text);
    }

    /// Draw the module switches and their settings; saves them when they change.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw (the app's settings window)
    pub fn module_settings_ui(&mut self, ui: &mut Ui) {
        let modules = &mut self.modules;
        let mut changed = false;
        CollapsingHeader::new("Core modules").show(ui, |ui| {
            for module in Module::ALL {
                changed |= ui
                    .checkbox(modules.enabled_mut(module), module.label())
                    .changed();
                if !modules.enabled(module) {
                    continue;
                }
                ui.indent(module.label(), |ui| match module {
                    Module::DailyNotes => {
                        let daily = &mut modules.daily_notes;
                        changed |= series_settings(ui, &mut daily.series);
                        changed |= ui
                            .checkbox(&mut daily.open_on_startup, "Open on startup")
                            .changed();
                    }
                    Module::PeriodicNotes => {
                        ui.label("Weekly notes");
                        changed |= series_settings(ui, &mut modules.periodic_notes.weekly);
                        ui.label("Monthly notes");
                        changed |= series_settings(ui, &mut modules.periodic_notes.monthly);
                    }
                    Module::Templates => {
                        let templates = &mut modules.templates;
                        changed |= text_setting(ui, "Template folder", &mut templates.folder);
                        changed |= text_setting(ui, "Date format", &mut templates.date_format);
                        changed |= text_setting(ui, "Time format", &mut templates.time_format);
                    }
                    Module::UniqueNotes => {
                        changed |= series_settings(ui, &mut modules.unique_notes.series);
                    }
                    Module::FileRecovery => {
                        let recovery = &mut modules.file_recovery;
                        changed |= ui
                            .add(
                                DragValue::new(&mut recovery.interval_minutes)
                                    .range(0..=1440)
                                    .prefix("Snapshot interval: ")
                                    .suffix(" min"),
                            )
                            .changed();
                        changed |= ui
                            .add(
                                DragValue::new(&mut recovery.keep_days)
                                    .range(1..=3650)
                                    .prefix("Keep for: ")
                                    .suffix(" days"),
                            )
                            .changed();
                    }
                    Module::RandomNote
                    | Module::WordCount
                    | Module::SlashCommands
                    | Module::NoteComposer
                    | Module::FormatConverter
                    | Module::Bases
                    | Module::Canvas => {}
                });
            }
        });
        if changed && let Err(error) = self.modules.save(&self.vault) {
            self.error = Some(format!("Cannot save module settings: {error:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracted_names_come_from_the_first_line() {
        // Arrange
        let long = "x".repeat(80);
        let cases = ["\n## Plan: a/b?\nbody", "   \n", long.as_str()];

        // Act
        let names: Vec<String> = cases.iter().map(|text| name_from_text(text)).collect();

        // Assert
        assert_eq!(names[0], "Plan ab");
        assert_eq!(names[1], "Untitled");
        assert_eq!(names[2].chars().count(), EXTRACT_NAME_CHARS);
    }

    #[test]
    fn template_names_get_their_extension() {
        // Act
        let paths = [
            template_path("Templates/Daily"),
            template_path("/T/Daily.md"),
        ];

        // Assert
        let names: Vec<String> = paths
            .into_iter()
            .map(|path| path.expect("valid path").as_str().to_owned())
            .collect();
        assert_eq!(names, ["Templates/Daily.md", "T/Daily.md"]);
    }
}
