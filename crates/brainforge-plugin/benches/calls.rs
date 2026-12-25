//! Plugin costs: compiling and starting a plugin (paid once per plugin, on a
//! background thread), and one call into it with strings both ways (paid for every
//! command, view refresh and code block).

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
    let mut plugin = runtime
        .load(&plugin_folder, access, &granted)
        .expect("plugin loads");
    let source = "word ".repeat(1_000);
    criterion.bench_function("plugin: render a code block", |bench| {
        bench.iter(|| {
            plugin
                .render_code_block("wordcount", black_box(&source))
                .expect("plugin answers")
        });
    });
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
