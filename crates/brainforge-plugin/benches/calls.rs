//! Plugin costs: compiling and starting a plugin (paid once per plugin, on a
//! background thread), and one call into it with strings both ways (paid for every
//! command, view refresh, code block and note shown in reading view).

// `criterion_group!` expands to undocumented public functions.
#![allow(missing_docs)]

use std::collections::BTreeSet;
use std::hint::black_box;
use std::sync::Arc;

use brainforge_core::OsFs;
use brainforge_plugin::semver::Version;
use brainforge_plugin::{Permission, PluginRuntime, VaultAccess};
use brainforge_testkit::plugins::install_example;
use criterion::{Criterion, criterion_group, criterion_main};

fn plugin_calls(criterion: &mut Criterion) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let plugin_folder = install_example("word-stats", &folder.path().join("plugins"));
    let c_folder = install_example("note-count", &folder.path().join("plugins"));
    let note = "word ".repeat(1_000);
    let with_placeholders = format!("{note}{}", " {{words}}".repeat(10));
    std::fs::write(folder.path().join("Note.md"), &with_placeholders).expect("note written");
    let runtime = PluginRuntime::new(Version::new(0, 1, 0)).expect("runtime");
    let access = VaultAccess {
        fs: Arc::new(OsFs::new(folder.path())),
        excluded: Vec::new(),
    };
    let granted: BTreeSet<Permission> = Permission::ALL.into_iter().collect();

    criterion.bench_function("plugin: load word-stats", |bench| {
        bench.iter(|| {
            runtime
                .load(&plugin_folder, access.clone(), &granted)
                .expect("plugin loads")
        });
    });
    criterion.bench_function("plugin: load note-count (C)", |bench| {
        bench.iter(|| {
            runtime
                .load(&c_folder, access.clone(), &granted)
                .expect("plugin loads")
        });
    });
    let mut plugin = runtime
        .load(&plugin_folder, access, &granted)
        .expect("plugin loads");
    criterion.bench_function("plugin: render a code block", |bench| {
        bench.iter(|| {
            plugin
                .render_code_block("wordcount", black_box(&note))
                .expect("plugin answers")
        });
    });
    criterion.bench_function(
        "plugin: process a 1,000-word note (nothing to replace)",
        |bench| {
            bench.iter(|| {
                plugin
                    .process_markdown("Note.md", black_box(&note))
                    .expect("plugin answers")
            });
        },
    );
    criterion.bench_function(
        "plugin: process a 1,000-word note (10 replacements)",
        |bench| {
            bench.iter(|| {
                plugin
                    .process_markdown("Note.md", black_box(&with_placeholders))
                    .expect("plugin answers")
            });
        },
    );
    criterion.bench_function("plugin: render the settings view", |bench| {
        bench.iter(|| {
            plugin
                .render_view(black_box("settings"))
                .expect("plugin answers")
        });
    });
}

criterion_group!(benches, plugin_calls);
criterion_main!(benches);
