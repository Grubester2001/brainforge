//! Loading and calling the example plugins: what they add, what they may do, and how
//! the sandbox stops them.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use brainforge_core::OsFs;
use brainforge_plugin::api::{Action, Element, Event, Replacement};
use brainforge_plugin::{
    Effect, MANIFEST_FILE, Permission, Plugin, PluginError, PluginRuntime, VaultAccess,
};
use brainforge_testkit::plugins::install_example;
use semver::Version;

fn runtime() -> PluginRuntime {
    PluginRuntime::new(Version::new(0, 1, 0)).expect("the runtime starts")
}

/// A vault with two notes and a file just outside it.
fn vault() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let vault = folder.path().join("vault");
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(vault.join("Notes"))?;
        fs::write(vault.join("Notes/Long.md"), "one two three four #tag\n")?;
        fs::write(vault.join("Short.md"), "one two\n")?;
        fs::write(folder.path().join("outside.md"), "secret")
    };
    write().expect("the test vault is written");
    folder
}

fn access(folder: &Path) -> VaultAccess {
    VaultAccess {
        fs: Arc::new(OsFs::new(folder.join("vault"))),
        excluded: Vec::new(),
    }
}

fn load(name: &str, folder: &Path, granted: &[Permission]) -> Plugin {
    let plugin_folder = install_example(name, &folder.join("plugins"));
    runtime()
        .load(
            &plugin_folder,
            access(folder),
            &granted.iter().copied().collect::<BTreeSet<_>>(),
        )
        .expect("the plugin loads")
}

#[test]
fn word_stats_registers_commands_views_and_code_blocks() {
    let folder = vault();

    let plugin = load("word-stats", folder.path(), &Permission::ALL);

    let registration = plugin.registration();
    let commands: Vec<&str> = registration
        .commands
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(commands, ["count", "report"]);
    assert_eq!(registration.views[0].id, "stats");
    assert_eq!(registration.code_block_languages, ["wordcount"]);
    assert!(registration.has_settings);
    assert!(registration.markdown_processor);
    assert_eq!(plugin.manifest().id, "word-stats");
}

#[test]
fn commands_read_and_write_the_vault_with_permission() {
    let folder = vault();
    let mut plugin = load("word-stats", folder.path(), &Permission::ALL);

    plugin.run_command("count").unwrap();
    plugin.run_command("report").unwrap();

    assert_eq!(
        plugin.take_effects(),
        [
            Effect::Notify("7 words in 2 notes".into()),
            Effect::Notify("Word report written".into())
        ]
    );
    let report = fs::read_to_string(folder.path().join("vault/Word report.md")).unwrap();
    assert!(report.contains("- [[Notes/Long.md]]: 5 words"), "{report}");
}

#[test]
fn views_settings_events_and_code_blocks_work() {
    let folder = vault();
    let mut plugin = load("word-stats", folder.path(), &[Permission::VaultRead]);
    plugin.set_active_file(Some("Short.md"));

    let view = plugin.render_view("stats").unwrap();
    plugin
        .on_action(&Action {
            view: "settings".into(),
            element: "show-status".into(),
            value: Some("false".into()),
        })
        .unwrap();
    plugin
        .on_event(&Event::FileOpened("Short.md".into()))
        .unwrap();
    let block = plugin.render_code_block("wordcount", "a b c").unwrap();

    assert_eq!(view[1], Element::Text("2 words".into()));
    assert!(view.iter().any(|element| matches!(
        element,
        Element::NoteLink(link) if link.path == "Notes/Long.md"
    )));
    assert_eq!(block, [Element::Note("3 words".into())]);
    // The status is cleared because the setting was switched off, and the setting
    // was saved in the plugin's folder.
    assert_eq!(
        plugin.take_effects(),
        [Effect::Status(String::new()), Effect::Status(String::new())]
    );
    let data = fs::read_to_string(folder.path().join("plugins/word-stats/data.json")).unwrap();
    assert!(data.contains("\"show-status\": \"false\""), "{data}");
}

#[test]
fn markdown_processors_rewrite_placeholders() {
    let folder = vault();
    let mut plugin = load("word-stats", folder.path(), &[Permission::VaultRead]);

    let rewritten = plugin
        .process_markdown("Short.md", "x {{words}} y {{words}}")
        .unwrap();
    let untouched = plugin.process_markdown("Short.md", "plain").unwrap();

    let count = |start, end| Replacement {
        start,
        end,
        text: "2".into(),
    };
    assert_eq!(rewritten, [count(2, 11), count(14, 23)]);
    assert!(untouched.is_empty());
}

#[test]
fn a_plugin_written_in_c_adds_a_command_and_a_view_within_its_permissions() {
    let folder = vault();
    // Granting everything does not add vault-write, which the manifest does not ask for.
    let mut plugin = load("note-count", folder.path(), &Permission::ALL);
    plugin.set_active_file(Some("Short.md"));

    let registration = plugin.registration().clone();
    plugin.run_command("count").unwrap();
    let view = plugin.render_view("active").unwrap();
    let refused = plugin.run_command("try-write").unwrap_err();

    assert_eq!(registration.commands[0].name, "Note count: Count notes");
    assert_eq!(registration.views[0].name, "Note count");
    assert_eq!(
        plugin.take_effects(),
        [Effect::Notify("2 notes in the vault".into())]
    );
    assert_eq!(
        view,
        [
            Element::Heading("Hello from C".into()),
            Element::Text("Short.md".into())
        ]
    );
    assert!(
        matches!(&refused, PluginError::Command(message) if message.contains("vault-write")),
        "{refused}"
    );
    assert!(!folder.path().join("vault/From C.md").exists());
}

#[test]
fn ungranted_permissions_are_refused() {
    let folder = vault();
    let mut plugin = load("word-stats", folder.path(), &[Permission::VaultRead]);

    let error = plugin.run_command("report").unwrap_err();

    assert!(
        matches!(&error, PluginError::Command(message) if message.contains("PermissionDenied")),
        "{error}"
    );
    assert!(!folder.path().join("vault/Word report.md").exists());
}

#[test]
fn the_sandbox_refuses_escapes_and_system_files() {
    let folder = vault();
    // The probe asks only for vault-read; granting more does not add vault-write.
    let mut plugin = load("sandbox-probe", folder.path(), &Permission::ALL);

    for command in ["escape", "write", "system-files"] {
        plugin
            .run_command(command)
            .unwrap_or_else(|error| panic!("{command}: {error}"));
    }
    assert!(!folder.path().join("vault/probe.md").exists());
}

#[test]
fn reading_without_permission_is_refused() {
    let folder = vault();
    let mut plugin = load("sandbox-probe", folder.path(), &[]);

    plugin.run_command("list").unwrap();
}

#[test]
fn endless_loops_and_memory_hogs_are_stopped() {
    let folder = vault();
    let mut spinner = load("sandbox-probe", folder.path(), &[]);
    let mut hog = load("sandbox-probe", folder.path(), &[]);

    let spun = spinner.run_command("spin").unwrap_err();
    let hogged = hog.run_command("hog").unwrap_err();

    assert!(
        matches!(&spun, PluginError::Crashed(reason) if reason.contains("processing time")),
        "{spun}"
    );
    assert!(matches!(hogged, PluginError::Crashed(_)), "{hogged}");
    // A stopped plugin stays stopped.
    assert!(matches!(
        spinner.run_command("escape"),
        Err(PluginError::Crashed(_))
    ));
    assert!(spinner.crashed().is_some());
}

#[test]
fn incompatible_and_broken_plugins_are_not_loaded() {
    let folder = vault();
    let plugin_folder = install_example("word-stats", &folder.path().join("plugins"));
    let manifest = plugin_folder.join(MANIFEST_FILE);
    let text = fs::read_to_string(&manifest).unwrap();

    fs::write(&manifest, text.replace("api = \"0.1\"", "api = \"9.0\"")).unwrap();
    let incompatible = runtime().load(&plugin_folder, access(folder.path()), &BTreeSet::new());
    fs::write(&manifest, &text).unwrap();
    fs::write(plugin_folder.join("plugin.wasm"), b"not wasm").unwrap();
    let broken = runtime().load(&plugin_folder, access(folder.path()), &BTreeSet::new());

    assert!(matches!(incompatible, Err(PluginError::Incompatible(_))));
    assert!(matches!(broken, Err(PluginError::Load(_))));
}
