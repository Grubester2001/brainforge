//! The example plugins in `examples/plugins`, built for tests.
//!
//! The first call builds every example for `wasm32-wasip2` (into
//! `target/plugin-examples`); later calls reuse that build. Building needs the target:
//! `rustup target add wasm32-wasip2`. Examples in other languages ship their built
//! `plugin.wasm` and are copied as they are.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The repository root (this crate lives in `crates/brainforge-testkit`).
fn repository_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// Build the examples once per test process and return the folder holding the
/// `.wasm` files.
///
/// # Panics
///
/// Panics with cargo's output if the build fails (for example without the
/// `wasm32-wasip2` target), since no plugin test can run then.
fn built_examples() -> &'static Path {
    static OUTPUT: OnceLock<PathBuf> = OnceLock::new();
    OUTPUT.get_or_init(|| {
        let root = repository_root();
        let target_dir = root.join("target").join("plugin-examples");
        // `CARGO` is set by cargo for the tests it runs; it names the same toolchain.
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let output = Command::new(cargo)
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-wasip2",
                "--manifest-path",
            ])
            .arg(root.join("examples").join("plugins").join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target_dir)
            // The outer build's flags (such as `-D warnings` in CI) are meant for it.
            .env_remove("RUSTFLAGS")
            .output()
            .unwrap_or_else(|error| panic!("cannot run cargo to build the plugins: {error}"));
        assert!(
            output.status.success(),
            "building the example plugins failed (is the wasm32-wasip2 target installed?):\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        target_dir.join("wasm32-wasip2").join("release")
    })
}

/// Copy the example plugin `name` (its `plugin.toml` and component, as `plugin.wasm`)
/// into `<plugins>/<name>/`, building the Rust examples first if needed.
///
/// # Arguments
///
/// * `name` - Folder name in `examples/plugins`, also the plugin id
/// * `plugins` - Plugins folder to install into
///
/// # Returns
///
/// The installed plugin's folder
///
/// # Panics
///
/// Panics if the examples cannot be built or the files cannot be copied.
pub fn install_example(name: &str, plugins: &Path) -> PathBuf {
    let example = repository_root()
        .join("examples")
        .join("plugins")
        .join(name);
    let prebuilt = example.join("plugin.wasm");
    let wasm = if prebuilt.is_file() {
        prebuilt
    } else {
        built_examples().join(format!("{}.wasm", name.replace('-', "_")))
    };
    let folder = plugins.join(name);
    let copy = || -> std::io::Result<()> {
        fs::create_dir_all(&folder)?;
        fs::copy(example.join("plugin.toml"), folder.join("plugin.toml"))?;
        fs::copy(&wasm, folder.join("plugin.wasm"))?;
        Ok(())
    };
    copy().unwrap_or_else(|error| panic!("cannot install the {name} plugin: {error}"));
    folder
}
