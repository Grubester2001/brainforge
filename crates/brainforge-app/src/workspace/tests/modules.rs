//! Core module tests: each module's commands, and that a disabled module does nothing.

use chrono::Local;

use super::*;
use crate::editor::buffer::Selection;
use crate::modules::dates::format_date;
use crate::modules::{Module, month_start, week_start};

/// `format` applied to the current local time (what the modules call "now").
fn now_as(format: &str) -> String {
    format_date(format, Local::now().naive_local())
}

/// Markdown files in the vault folder (not in subfolders).
fn top_level_notes(fixture: &Fixture) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixture.vault.path())
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".md"))
        .collect();
    names.sort();
    names
}

/// Select chars `from..to` in the active editor.
fn select(workspace: &mut Workspace, from: usize, to: usize) {
    let (tab, docs) = workspace.active_note_tab().unwrap();
    let path = tab.history.current().cloned().unwrap();
    let view = tab.note_view().unwrap().editor.view();
    let doc = docs.get_mut(&path).unwrap();
    doc.buffer.activate_view(view);
    doc.buffer.set_selection(Selection::new(from, to));
}

#[test]
fn daily_note_is_created_from_its_template_once() {
    // Arrange
    let fixture = fixture();
    fs::create_dir(fixture.vault.path().join("Templates")).unwrap();
    fs::write(
        fixture.vault.path().join("Templates/Daily.md"),
        "# {{title}}\n\nYear {{date:YYYY}}\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    let daily = &mut harness.state_mut().modules.daily_notes.series;
    daily.folder = "Journal".to_owned();
    daily.template = "Templates/Daily".to_owned();
    let today = now_as("YYYY-MM-DD");
    let note = format!("Journal/{today}.md");

    // Act
    run(&mut harness, Command::DailyNote);
    let created = read(&fixture, &note);
    fs::write(fixture.vault.path().join(&note), "kept").unwrap();
    run(&mut harness, Command::DailyNote);

    // Assert
    assert_eq!(created, format!("# {today}\n\nYear {}\n", now_as("YYYY")));
    assert_eq!(harness.state().active_path().unwrap().as_str(), note);
    assert_eq!(read(&fixture, &note), "kept");
}

#[test]
fn previous_and_next_step_through_existing_daily_notes() {
    // Arrange
    let fixture = fixture();
    for day in ["2026-01-01", "2026-01-05", "2026-01-09"] {
        fs::write(fixture.vault.path().join(format!("{day}.md")), day).unwrap();
    }
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "2026-01-05.md");

    // Act
    run(&mut harness, Command::PreviousDailyNote);
    let previous = harness.state().active_path().cloned();
    run(&mut harness, Command::NextDailyNote);
    run(&mut harness, Command::NextDailyNote);
    let last = harness.state().active_path().cloned();
    run(&mut harness, Command::NextDailyNote);

    // Assert
    assert_eq!(previous, Some(path("2026-01-01.md")));
    assert_eq!(last, Some(path("2026-01-09.md")));
    assert_eq!(
        harness.state().error.as_deref(),
        Some("No later daily note")
    );
}

#[test]
fn weekly_and_monthly_notes_are_named_after_their_first_day() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.state_mut().modules.periodic_notes.enabled = true;
    let today = Local::now().naive_local();
    let week = format_date(
        "gggg-[W]ww",
        week_start(today.date()).and_time(today.time()),
    );
    let month = format_date("YYYY-MM", month_start(today.date()).and_time(today.time()));

    // Act
    run(&mut harness, Command::WeeklyNote);
    let weekly = harness.state().active_path().cloned();
    run(&mut harness, Command::MonthlyNote);

    // Assert
    assert_eq!(weekly, Some(path(&format!("{week}.md"))));
    assert_eq!(
        harness.state().active_path(),
        Some(&path(&format!("{month}.md")))
    );
}

#[test]
fn disabled_modules_ignore_their_commands() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Home.md");
    harness.state_mut().modules.daily_notes.enabled = false;
    let before = top_level_notes(&fixture);

    // Act: daily notes is off, and periodic, unique and random notes are off by default.
    for command in [
        Command::DailyNote,
        Command::WeeklyNote,
        Command::UniqueNote,
        Command::RandomNote,
    ] {
        run(&mut harness, command);
    }

    // Assert
    assert_eq!(top_level_notes(&fixture), before);
    assert_eq!(harness.state().active_path(), Some(&path("Home.md")));
    assert!(!harness.state().command_available(Command::DailyNote));
    assert!(harness.state().command_available(Command::InsertTemplate));
    assert!(!fixture.vault.path().join(".brainforge").exists());
}

#[test]
fn templates_and_dates_are_inserted_at_the_cursor() {
    // Arrange
    let fixture = fixture();
    fs::create_dir(fixture.vault.path().join("Templates")).unwrap();
    fs::write(
        fixture.vault.path().join("Templates/Meeting.md"),
        "Notes for {{title}} in {{date:YYYY}}\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.state_mut().modules.templates.folder = "Templates".to_owned();
    open(&mut harness, "Home.md");

    // Act
    run(&mut harness, Command::InsertTemplate);
    harness.get_by_label("Insert template").focus();
    harness.get_by_label("Insert template").type_text("meet");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    run(&mut harness, Command::InsertDate);

    // Assert
    let text = harness.state().active_text().unwrap();
    let today = now_as("YYYY-MM-DD");
    assert!(text.starts_with(&format!("Notes for Home in {}\n{today}", now_as("YYYY"))));
    assert!(!harness.state().modal_open());
}

#[test]
fn unique_notes_get_timestamps_and_numbers_when_taken() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    let unique = &mut harness.state_mut().modules.unique_notes;
    unique.enabled = true;
    unique.series.format = "[Zettel]".to_owned();

    // Act
    run(&mut harness, Command::UniqueNote);
    run(&mut harness, Command::UniqueNote);

    // Assert
    assert_eq!(
        top_level_notes(&fixture),
        ["Home.md", "Other.md", "Zettel 1.md", "Zettel.md"]
    );
    assert_eq!(harness.state().active_path(), Some(&path("Zettel 1.md")));
}

#[test]
fn random_note_opens_a_different_note() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.state_mut().modules.random_note.enabled = true;
    open(&mut harness, "Home.md");

    // Act
    run(&mut harness, Command::RandomNote);

    // Assert: Other.md is the only other note.
    assert_eq!(harness.state().active_path(), Some(&path("Other.md")));
}

#[test]
fn word_count_can_be_hidden() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Other.md");
    harness.get_by_label("6 words");

    // Act
    harness.state_mut().modules.word_count.enabled = false;
    harness.run();

    // Assert
    assert!(harness.query_by_label("6 words").is_none());
    harness.get_by_label("1 backlinks");
}

#[test]
fn slash_commands_run_the_chosen_command_only_when_enabled() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Other.md");

    // Act: off by default, so `/` is plain text and Enter a new line.
    type_into_editor(&mut harness, "/insert current date");
    harness.key_press(Key::Enter);
    harness.run();
    let while_off = harness.state().active_text().unwrap();
    harness.state_mut().modules.slash_commands.enabled = true;
    select(harness.state_mut(), 0, while_off.chars().count());
    type_into_editor(&mut harness, "/insert current date");
    harness.key_press(Key::Enter);
    harness.run();

    // Assert
    assert!(while_off.starts_with("/insert current date\n"));
    assert_eq!(harness.state().active_text().unwrap(), now_as("YYYY-MM-DD"));
}

#[test]
fn merging_appends_the_note_and_redirects_its_links() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Other.md");

    // Act
    run(&mut harness, Command::MergeNote);
    harness.get_by_label("Merge into").focus();
    harness.get_by_label("Merge into").type_text("home");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.get_by_label("Merge").click();
    harness.run();

    // Assert
    assert!(!fixture.vault.path().join("Other.md").exists());
    let home = read(&fixture, "Home.md");
    assert!(home.contains("See [[Home]]"), "{home:?}");
    assert!(home.ends_with("# Other\n\nBack to [[Home]] #project\n"));
    assert_eq!(harness.state().active_path(), Some(&path("Home.md")));
    assert_eq!(harness.state().active_text().unwrap(), home);
}

#[test]
fn extracting_a_selection_moves_it_to_a_linked_note() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Home.md");
    let text = harness.state().active_text().unwrap();
    let start = text.find("## Later").unwrap();
    select(harness.state_mut(), start, text.len());

    // Act
    run(&mut harness, Command::ExtractSelection);
    harness.get_by_label("Extract");
    harness.key_press(Key::Enter);
    harness.run();

    // Assert
    assert_eq!(read(&fixture, "Later.md"), "## Later\n");
    let home = harness.state().active_text().unwrap();
    assert!(home.ends_with("- [ ] task\n\n[[Later]]"), "{home:?}");
}

#[test]
fn daily_note_opens_on_startup_when_asked() {
    // Arrange
    let fixture = fixture();
    let mut settings = ModuleSettings::default();
    settings.daily_notes.open_on_startup = true;
    fs::create_dir(fixture.vault.path().join(".brainforge")).unwrap();
    fs::write(
        fixture.vault.path().join(".brainforge/modules.toml"),
        toml::to_string(&settings).unwrap(),
    )
    .unwrap();

    // Act
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.run();

    // Assert
    let note = format!("{}.md", now_as("YYYY-MM-DD"));
    assert_eq!(harness.state().active_path(), Some(&path(&note)));
}

#[test]
fn module_switches_are_saved_from_the_settings_panel() {
    // Arrange
    let fixture = fixture();
    let workspace = Workspace::open(fixture.vault.path(), None).unwrap();
    let mut harness = Harness::builder().build_ui_state(
        |ui, workspace: &mut Workspace| workspace.module_settings_ui(ui),
        workspace,
    );
    harness.get_by_label("Core modules").click();
    harness.run();

    // Act
    harness.get_by_label("Random note").click();
    harness.run();

    // Assert
    assert!(harness.state().modules.random_note.enabled);
    let saved = ModuleSettings::load(&harness.state().vault).unwrap();
    assert!(saved.random_note.enabled);
    assert_eq!(saved, harness.state().modules);
}

/// Keep the workspace's snapshots in `folder`, one per save.
fn record_snapshots(workspace: &mut Workspace, folder: &std::path::Path) {
    workspace.modules.file_recovery.interval_minutes = 0;
    workspace.recovery = Some(super::super::recovery::Recovery::open(
        folder,
        &workspace.modules.file_recovery,
    ));
}

#[test]
fn saves_keep_snapshots_that_can_be_restored() {
    // Arrange
    let fixture = fixture();
    let snapshots = tempfile::tempdir().unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    record_snapshots(harness.state_mut(), snapshots.path());
    open(&mut harness, "Other.md");
    let original = read(&fixture, "Other.md");

    // Act
    type_into_editor(&mut harness, "X");
    run(&mut harness, Command::Save);
    type_into_editor(&mut harness, "Y");
    run(&mut harness, Command::Save);
    run(&mut harness, Command::FileRecovery);
    harness.get_by_label("Snapshots of Other");
    let first = harness.get_by_label("Restore").rect();
    harness.run();
    // The dialog keeps its size from frame to frame.
    assert_eq!(harness.get_by_label("Restore").rect(), first);
    harness.get_by_label("Restore").click();
    harness.run();

    // Assert: the newest snapshot is the file as the second save found it.
    let store = crate::recovery::SnapshotStore::new(snapshots.path());
    assert_eq!(store.list(&path("Other.md")).unwrap().len(), 2);
    assert_eq!(
        harness.state().active_text().unwrap(),
        format!("X{original}")
    );
    assert!(!harness.state().modal_open());
    run(&mut harness, Command::Undo);
    assert_eq!(
        harness.state().active_text().unwrap(),
        format!("XY{original}")
    );
}

#[test]
fn snapshots_wait_for_the_interval_and_stop_when_disabled() {
    // Arrange
    let fixture = fixture();
    let snapshots = tempfile::tempdir().unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    record_snapshots(harness.state_mut(), snapshots.path());
    harness.state_mut().modules.file_recovery.interval_minutes = 5;
    open(&mut harness, "Other.md");
    let store = crate::recovery::SnapshotStore::new(snapshots.path());

    // Act
    type_into_editor(&mut harness, "X");
    run(&mut harness, Command::Save);
    type_into_editor(&mut harness, "Y");
    run(&mut harness, Command::Save);
    let within_interval = store.list(&path("Other.md")).unwrap().len();
    harness.state_mut().modules.file_recovery.enabled = false;
    open(&mut harness, "Home.md");
    type_into_editor(&mut harness, "Z");
    run(&mut harness, Command::Save);
    run(&mut harness, Command::FileRecovery);

    // Assert
    assert_eq!(within_interval, 1);
    assert!(store.list(&path("Home.md")).unwrap().is_empty());
    assert!(!harness.state().modal_open());
}

#[test]
fn converter_previews_then_rewrites_notes_and_keeps_snapshots() {
    // Arrange
    let fixture = fixture();
    let snapshots = tempfile::tempdir().unwrap();
    fs::write(
        fixture.vault.path().join("Roam.md"),
        "{{[[TODO]]}} read ^^this^^ [home](Home.md) `::code::`\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    record_snapshots(harness.state_mut(), snapshots.path());
    harness
        .state_mut()
        .modules
        .set_enabled(Module::FormatConverter, true);
    open(&mut harness, "Roam.md");

    // Act
    run(&mut harness, Command::FormatConverter);
    harness.get_by_label("Preview").click();
    harness.run();
    harness.get_by_label("1 notes, 3 changes");
    let untouched = read(&fixture, "Roam.md");
    harness.get_by_label("Convert").click();
    harness.run();
    harness.get_by_label("Converted 1 notes");
    harness.get_by_label("Close").click();
    harness.run();

    // Assert
    let expected = "- [ ] read ==this== [[Home|home]] `::code::`\n";
    assert_eq!(
        untouched,
        "{{[[TODO]]}} read ^^this^^ [home](Home.md) `::code::`\n"
    );
    assert_eq!(read(&fixture, "Roam.md"), expected);
    assert_eq!(harness.state().active_text().unwrap(), expected);
    let store = crate::recovery::SnapshotStore::new(snapshots.path());
    let kept = store.list(&path("Roam.md")).unwrap();
    assert_eq!(store.read(&kept[0]).unwrap(), untouched);
    assert!(!harness.state().modal_open());
}

#[test]
fn converter_is_off_by_default() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());

    // Act
    run(&mut harness, Command::FormatConverter);

    // Assert
    assert!(!harness.state().command_available(Command::FormatConverter));
    assert!(!harness.state().modal_open());
}
