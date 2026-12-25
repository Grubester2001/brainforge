//! Word stats: an example BrainForge plugin.
//!
//! - Command "Count words in the vault" shows the total word count.
//! - Command "Write a word report" writes `Word report.md` (needs `vault-write`).
//! - A sidebar view shows the active note's words, its tags and the longest notes.
//! - `wordcount` code blocks are drawn as the number of words they contain.
//! - A settings page switches the status bar count on and off.
//! - `{{words}}` in a note shows as the note's word count in the reading view.

use brainforge_plugin_sdk::{
    Action, Button, Command, Element, Event, Guest, NoteInfo, NoteLink, Registration, Replacement,
    TextInput, Toggle, View, host,
};

/// Settings key: show the active note's word count in the status bar.
const SHOW_STATUS: &str = "show-status";
/// Settings key: where the report goes.
const REPORT_PATH: &str = "report-path";
/// Report path used until the user picks another.
const DEFAULT_REPORT: &str = "Word report.md";
/// Placeholder replaced by the note's word count in the reading view.
const WORDS_PLACEHOLDER: &str = "{{words}}";
/// Notes listed as the longest.
const LONGEST: usize = 3;

struct WordStats;

/// Metadata of every Markdown note, skipping notes that cannot be read.
fn notes() -> Result<Vec<NoteInfo>, String> {
    let files = host::list_files().map_err(|error| format!("cannot list files: {error:?}"))?;
    Ok(files
        .iter()
        .filter(|path| path.ends_with(".md"))
        .filter_map(|path| host::get_note_info(path).ok())
        .collect())
}

fn show_status() -> bool {
    host::get_setting(SHOW_STATUS).as_deref() != Some("false")
}

fn report_path() -> String {
    host::get_setting(REPORT_PATH).unwrap_or_else(|| DEFAULT_REPORT.to_owned())
}

/// Put the active note's word count in the status bar, or clear it.
fn update_status() {
    let text = match host::active_file() {
        Some(path) if show_status() => host::get_note_info(&path)
            .map(|info| format!("{} words", info.words))
            .unwrap_or_default(),
        _ => String::new(),
    };
    host::set_status(&text);
}

fn longest_notes(mut notes: Vec<NoteInfo>) -> Vec<NoteInfo> {
    // `Reverse` sorts the longest first.
    notes.sort_by_key(|info| std::cmp::Reverse(info.words));
    notes.truncate(LONGEST);
    notes
}

fn stats_view() -> Vec<Element> {
    let mut elements = vec![Element::Heading("Active note".into())];
    match host::active_file().map(|path| host::get_note_info(&path)) {
        Some(Ok(info)) => {
            elements.push(Element::Text(format!("{} words", info.words)));
            if !info.tags.is_empty() {
                elements.push(Element::Note(format!("Tags: {}", info.tags.join(", "))));
            }
        }
        Some(Err(error)) => elements.push(Element::Note(format!("Cannot read it: {error:?}"))),
        None => elements.push(Element::Note("No note is open.".into())),
    }
    elements.push(Element::Separator);
    elements.push(Element::Heading("Longest notes".into()));
    match notes() {
        Ok(notes) => elements.extend(longest_notes(notes).into_iter().map(|info| {
            Element::NoteLink(NoteLink {
                label: format!("{} ({} words)", info.path, info.words),
                path: info.path,
            })
        })),
        Err(error) => elements.push(Element::Note(error)),
    }
    elements.push(Element::Button(Button {
        id: "refresh".into(),
        label: "Refresh".into(),
    }));
    elements
}

fn settings_view() -> Vec<Element> {
    vec![
        Element::Toggle(Toggle {
            id: SHOW_STATUS.into(),
            label: "Show the word count in the status bar".into(),
            value: show_status(),
        }),
        Element::TextInput(TextInput {
            id: REPORT_PATH.into(),
            label: "Report note".into(),
            value: report_path(),
        }),
    ]
}

impl Guest for WordStats {
    fn activate() -> Registration {
        Registration {
            commands: vec![
                Command {
                    id: "count".into(),
                    name: "Word stats: Count words in the vault".into(),
                },
                Command {
                    id: "report".into(),
                    name: "Word stats: Write a word report".into(),
                },
            ],
            views: vec![View {
                id: "stats".into(),
                name: "Word stats".into(),
            }],
            code_block_languages: vec!["wordcount".into()],
            has_settings: true,
            markdown_processor: true,
        }
    }

    fn run_command(id: String) -> Result<(), String> {
        match id.as_str() {
            "count" => {
                let notes = notes()?;
                let words: u64 = notes.iter().map(|info| u64::from(info.words)).sum();
                host::notify(&format!("{words} words in {} notes", notes.len()));
                Ok(())
            }
            "report" => {
                let notes = longest_notes(notes()?);
                let lines: Vec<String> = notes
                    .iter()
                    .map(|info| format!("- [[{}]]: {} words", info.path, info.words))
                    .collect();
                let report = format!("# Longest notes\n\n{}\n", lines.join("\n"));
                host::write_file(&report_path(), &report)
                    .map_err(|error| format!("cannot write the report: {error:?}"))?;
                host::notify("Word report written");
                Ok(())
            }
            other => Err(format!("unknown command {other}")),
        }
    }

    fn render_view(id: String) -> Vec<Element> {
        match id.as_str() {
            "settings" => settings_view(),
            _ => stats_view(),
        }
    }

    fn on_action(action: Action) {
        match (action.element.as_str(), action.value) {
            (SHOW_STATUS | REPORT_PATH, Some(value)) => {
                host::set_setting(&action.element, &value);
                update_status();
            }
            ("refresh", _) => host::log(brainforge_plugin_sdk::Level::Debug, "refreshed"),
            _ => {}
        }
    }

    fn on_event(event: Event) {
        match event {
            Event::FileOpened(_) | Event::VaultReady => update_status(),
            Event::FileChanged(path) if host::active_file().as_deref() == Some(path.as_str()) => {
                update_status();
            }
            Event::FileChanged(_) => {}
        }
    }

    fn render_code_block(_language: String, source: String) -> Vec<Element> {
        vec![Element::Note(format!(
            "{} words",
            source.split_whitespace().count()
        ))]
    }

    fn process_markdown(path: String, source: String) -> Vec<Replacement> {
        // Skip the host call when the note has no placeholder.
        if !source.contains(WORDS_PLACEHOLDER) {
            return Vec::new();
        }
        let Ok(info) = host::get_note_info(&path) else {
            return Vec::new();
        };
        let count = info.words.to_string();
        source
            .match_indices(WORDS_PLACEHOLDER)
            .filter_map(|(start, matched)| {
                Some(Replacement {
                    // Notes over 4 GiB are not rewritten.
                    start: u32::try_from(start).ok()?,
                    end: u32::try_from(start + matched.len()).ok()?,
                    text: count.clone(),
                })
            })
            .collect()
    }
}

brainforge_plugin_sdk::export_plugin!(WordStats with_types_in brainforge_plugin_sdk);
