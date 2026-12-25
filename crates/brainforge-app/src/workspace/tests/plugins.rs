//! Plugins in the workspace: the settings page, commands, the sidebar view, the status
//! bar, code blocks and safe mode, with the `word-stats` example plugin.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use brainforge_plugin::{Fetch, PluginError};
use brainforge_testkit::plugins::install_example;
use sha2::{Digest, Sha256};

use super::super::community::{Community, DOWNLOADS_FOLDER};

use super::*;

/// Address of the fake community plugin list.
const REGISTRY: &str = "https://plugins.test/index.toml";

/// The fixture vault with `word-stats` installed and, if `enabled`, switched on with
/// both permissions.
fn with_word_stats(enabled: bool) -> Fixture {
    let fixture = fixture();
    let vault = fixture.vault.path();
    install_example("word-stats", &vault.join(PLUGINS_FOLDER));
    if enabled {
        fs::write(
            vault.join(".brainforge/plugins.toml"),
            "[plugins.word-stats]\nenabled = true\ngranted = [\"vault-read\", \"vault-write\"]\n",
        )
        .unwrap();
    }
    fixture
}

/// Step the harness until `done` holds, failing after a few seconds (plugins compile
/// and downloads run on background threads).
fn run_until(
    harness: &mut Harness<'_, Workspace>,
    done: impl Fn(&mut Harness<'_, Workspace>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(harness) {
        assert!(Instant::now() < deadline, "the plugin never got there");
        std::thread::sleep(Duration::from_millis(20));
        // One frame at a time: spinners repaint until the work is done.
        harness.step();
    }
}

fn running(harness: &mut Harness<'_, Workspace>) -> bool {
    !harness.state().plugin_commands().is_empty()
}

/// The Plugins settings page alone.
fn page(fixture: &Fixture) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::open(fixture.vault.path(), None).unwrap();
    workspace.set_plugin_safe_mode(false);
    Harness::builder().with_max_steps(16).build_ui_state(
        |ui, workspace: &mut Workspace| {
            workspace.poll_plugins(ui.ctx());
            workspace.plugin_settings_ui(ui, REGISTRY);
        },
        workspace,
    )
}

/// Serves fixed files by URL in place of the network.
struct FakeFetch(HashMap<String, Vec<u8>>);

impl Fetch for FakeFetch {
    fn fetch(&self, url: &str, _limit: u64) -> Result<Vec<u8>, PluginError> {
        self.0
            .get(url)
            .cloned()
            .ok_or_else(|| PluginError::Download(format!("{url}: not found")))
    }
}

/// A plugin list offering `note-count` (served from the example) and `word-stats`.
fn community_list() -> FakeFetch {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/note-count");
    let wasm = fs::read(example.join("plugin.wasm")).unwrap();
    let sha256: String = Sha256::digest(&wasm)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let index = format!(
        r#"
        [[plugins]]
        id = "note-count"
        name = "Note count"
        version = "0.1.0"
        author = "BrainForge"
        description = "Counts notes."
        manifest = "https://plugins.test/note-count/plugin.toml"
        wasm = "https://plugins.test/note-count/plugin.wasm"
        sha256 = "{sha256}"

        [[plugins]]
        id = "word-stats"
        name = "Word stats"
        version = "0.1.0"
        manifest = "https://plugins.test/word-stats/plugin.toml"
        wasm = "https://plugins.test/word-stats/plugin.wasm"
        sha256 = "00"
        "#
    );
    FakeFetch(HashMap::from([
        (REGISTRY.to_owned(), index.into_bytes()),
        (
            "https://plugins.test/note-count/plugin.toml".to_owned(),
            fs::read(example.join("plugin.toml")).unwrap(),
        ),
        (
            "https://plugins.test/note-count/plugin.wasm".to_owned(),
            wasm,
        ),
    ]))
}

#[test]
fn community_plugins_are_listed_and_installed_switched_off() {
    // Arrange
    let fixture = with_word_stats(false);
    let mut harness = page(&fixture);
    harness.state_mut().community = Community::new(Arc::new(community_list()));
    harness.run();

    // Act
    harness.get_by_label("Browse community plugins").click();
    run_until(&mut harness, |harness| {
        harness.query_by_label("Counts notes.").is_some()
    });
    // word-stats is installed already, so note-count has the only Install button.
    harness.get_by_label("Install").click();
    run_until(&mut harness, |harness| {
        harness
            .state()
            .plugins
            .borrow()
            .installed()
            .iter()
            .any(|installed| installed.id() == "note-count")
    });
    harness.run();

    // Assert: both listed plugins now show as installed, and note-count joined the
    // installed list (with its own author line) switched off.
    assert_eq!(harness.query_all_by_label("Installed").count(), 2);
    assert_eq!(harness.query_all_by_label("By BrainForge").count(), 3);
    let vault = fixture.vault.path();
    assert!(
        vault
            .join(".brainforge/plugins/note-count/plugin.wasm")
            .is_file()
    );
    assert!(!vault.join(DOWNLOADS_FOLDER).join("note-count").exists());
    assert!(!harness.state().plugins.borrow().is_enabled("note-count"));
}

#[test]
fn a_plugin_list_that_cannot_be_loaded_can_be_tried_again() {
    // Arrange
    let fixture = fixture();
    let mut harness = page(&fixture);
    harness.state_mut().community = Community::new(Arc::new(FakeFetch(HashMap::new())));
    harness.run();

    // Act
    harness.get_by_label("Browse community plugins").click();
    run_until(&mut harness, |harness| {
        harness.query_by_label("Try again").is_some()
    });

    // Assert
    assert!(
        harness
            .query_by_label_contains("index.toml: not found")
            .is_some()
    );
}

#[test]
fn switching_a_plugin_on_and_granting_permissions_is_saved() {
    // Arrange
    let fixture = with_word_stats(false);
    let mut harness = page(&fixture);
    harness.run();

    // Act
    harness.get_by_label("Word stats 0.1.0").click();
    harness.run();
    harness
        .get_by_label("Read the files and notes in this vault")
        .click();
    harness.run();
    run_until(&mut harness, |harness| {
        harness.query_by_label("Running").is_some()
    });

    // Assert
    let saved = read(&fixture, ".brainforge/plugins.toml");
    assert!(saved.contains("enabled = true"), "{saved}");
    assert!(saved.contains("vault-read"), "{saved}");
    assert!(!saved.contains("vault-write"), "{saved}");
    harness.get_by_label("Counts words in the active note and the whole vault.");
}

#[test]
fn plugin_options_are_drawn_and_sent_to_the_plugin() {
    // Arrange
    let fixture = with_word_stats(true);
    let mut harness = page(&fixture);
    run_until(&mut harness, |harness| {
        harness.query_by_label("Options").is_some()
    });

    // Act
    harness.get_by_label("Options").click();
    harness.run();
    harness
        .get_by_label("Show the word count in the status bar")
        .click();
    harness.run();

    // Assert
    let data = read(&fixture, ".brainforge/plugins/word-stats/data.json");
    assert!(data.contains("\"show-status\": \"false\""), "{data}");
}

#[test]
fn uninstalling_asks_first_and_then_deletes_the_plugin() {
    // Arrange
    let fixture = with_word_stats(true);
    let mut harness = page(&fixture);
    harness.run();

    // Act
    harness.get_by_label("Uninstall").click();
    harness.run();
    let still_there = fixture
        .vault
        .path()
        .join(".brainforge/plugins/word-stats")
        .exists();
    harness.get_by_label("Really uninstall?").click();
    harness.run();

    // Assert
    assert!(still_there);
    assert!(
        !fixture
            .vault
            .path()
            .join(".brainforge/plugins/word-stats")
            .exists()
    );
    harness.get_by_label("No plugins are installed.");
}

#[test]
fn plugins_install_from_a_folder_switched_off() {
    // Arrange
    let fixture = fixture();
    let source = tempfile::tempdir().unwrap();
    let plugin = install_example("word-stats", source.path());
    let mut workspace = Workspace::open(fixture.vault.path(), None).unwrap();

    // Act
    workspace.install_plugin(&plugin);
    workspace.install_plugin(&plugin);

    // Assert
    assert!(
        fixture
            .vault
            .path()
            .join(".brainforge/plugins/word-stats/plugin.wasm")
            .exists()
    );
    assert!(
        workspace
            .error
            .as_deref()
            .is_some_and(|error| error.contains("already"))
    );
    assert!(!workspace.plugins.get_mut().is_enabled("word-stats"));
}

#[test]
fn newer_versions_replace_the_installed_plugin_and_keep_its_data() {
    // Arrange
    let fixture = with_word_stats(true);
    let installed = fixture.vault.path().join(".brainforge/plugins/word-stats");
    fs::write(installed.join("data.json"), "{\"show-status\": \"false\"}").unwrap();
    let source = tempfile::tempdir().unwrap();
    let newer = install_example("word-stats", source.path());
    let manifest = newer.join("plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace("version = \"0.1.0\"", "version = \"0.2.0\""),
    )
    .unwrap();
    let mut workspace = Workspace::open(fixture.vault.path(), None).unwrap();

    // Act
    workspace.install_plugin(&newer);

    // Assert
    assert_eq!(workspace.error, None);
    let plugins = workspace.plugins.get_mut();
    let version = plugins.installed()[0]
        .manifest
        .as_ref()
        .unwrap()
        .version
        .to_string();
    assert_eq!(version, "0.2.0");
    assert!(plugins.is_enabled("word-stats"));
    assert!(
        fs::read_to_string(installed.join("data.json"))
            .unwrap()
            .contains("false")
    );
    assert!(!installed.with_extension("updating").exists());
}

#[test]
fn commands_views_status_and_code_blocks_come_from_the_plugin() {
    // Arrange
    let fixture = with_word_stats(true);
    fs::write(
        fixture.vault.path().join("Code.md"),
        "Intro\n\n```wordcount\none two three\n```\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.state_mut().set_plugin_safe_mode(false);
    run_until(&mut harness, running);

    // Act: a command, then the sidebar view and status bar for an open note.
    let command = harness.state().plugin_commands()[0].clone();
    harness.state_mut().run_plugin_command(&command);
    harness.run();
    open(&mut harness, "Code.md");
    run(&mut harness, Command::ToggleReadingView);

    // Assert
    assert!(
        harness
            .query_by_label_contains("words in 3 notes")
            .is_some()
    );
    harness.get_by_label("Plugins").click();
    harness.run();
    harness.get_by_label("Word stats");
    harness.get_by_label("Longest notes");
    // The code block, drawn by the plugin.
    harness.get_by_label("3 words");
    // The note's six words (fences included): in the plugin's view, its status bar
    // text, and the word count module's own count.
    assert_eq!(harness.query_all_by_label("6 words").count(), 3);
}

#[test]
fn markdown_processors_rewrite_the_reading_view_but_not_the_note() {
    // Arrange
    let fixture = with_word_stats(true);
    fs::write(
        fixture.vault.path().join("Count.md"),
        "Total {{words}} here\n\n- [ ] task\n\n```wordcount\na b\n```\n\n```wordcount\nc\n```\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness.state_mut().set_plugin_safe_mode(false);
    run_until(&mut harness, running);

    // Act
    open(&mut harness, "Count.md");
    run(&mut harness, Command::ToggleReadingView);
    harness.get_by_role(Role::CheckBox).click();
    harness.run();
    let generation = harness.state().plugins.borrow().markdown_generation();
    harness.run();
    harness.run();

    // Assert: drawing code blocks and rewriting the note left the caches alone.
    assert_eq!(
        harness.state().plugins.borrow().markdown_generation(),
        generation
    );
    harness.get_by_label("2 words");
    harness.get_by_label("1 words");
    // The placeholder shows as a number, and the task box after it still
    // toggles the right character of the unchanged note.
    assert!(harness.query_by_label_contains("{{words}}").is_none());
    assert!(harness.query_by_label_contains("Total 14 here").is_some());
    assert!(
        harness
            .state()
            .active_text()
            .unwrap()
            .starts_with("Total {{words}} here\n\n- [x] task\n")
    );
}

#[test]
fn safe_mode_keeps_plugins_off() {
    // Arrange
    let fixture = with_word_stats(true);
    let mut harness = harness(&fixture, FakeClipboard::default());

    // Act: the workspace starts in safe mode until told otherwise.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(10));
        harness.run();
    }

    // Assert
    assert!(harness.state().plugin_commands().is_empty());
    assert!(harness.query_by_label("Plugins").is_none());
}
