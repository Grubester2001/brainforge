//! The functions the app provides to plugins, and the per-plugin state behind them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use brainforge_core::{VaultFs, VaultPath};
use brainforge_markdown::extract_metadata;
use wasmtime::StoreLimits;
use wasmtime::component::ResourceTable;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use crate::Permission;

/// Bindings generated from `wit/brainforge.wit`.
pub(crate) mod bindings {
    // The generated code has no doc comments of its own beyond the WIT ones.
    #![allow(missing_docs)]
    wasmtime::component::bindgen!({
        world: "plugin",
        path: "wit",
        additional_derives: [PartialEq],
    });
}

use bindings::brainforge::plugin::host::Host;
use bindings::brainforge::plugin::types::{Error, Level, NoteInfo};

/// Something a plugin asked the app to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A short message for the user.
    Notify(String),
    /// New status bar text (empty to remove it).
    Status(String),
}

/// The vault a plugin works on.
#[derive(Clone)]
pub struct VaultAccess {
    /// Files of the vault.
    pub fs: Arc<dyn VaultFs>,
    /// Folders excluded from the vault; plugins neither see nor change them.
    pub excluded: Vec<VaultPath>,
}

/// Everything a plugin's store holds besides the plugin itself.
pub(crate) struct HostState {
    wasi: WasiCtx,
    table: ResourceTable,
    pub(crate) limits: StoreLimits,
    plugin_id: String,
    vault: VaultAccess,
    granted: BTreeSet<Permission>,
    active_file: Option<String>,
    pub(crate) settings: BTreeMap<String, String>,
    pub(crate) settings_changed: bool,
    pub(crate) effects: Vec<Effect>,
}

impl HostState {
    pub(crate) fn new(
        plugin_id: String,
        vault: VaultAccess,
        granted: BTreeSet<Permission>,
        settings: BTreeMap<String, String>,
        limits: StoreLimits,
    ) -> Self {
        Self {
            // No preopened folders, environment variables, arguments or network:
            // WASI gives a plugin only what the Rust standard library needs to start.
            wasi: WasiCtx::builder().build(),
            table: ResourceTable::new(),
            limits,
            plugin_id,
            vault,
            granted,
            active_file: None,
            settings,
            settings_changed: false,
            effects: Vec::new(),
        }
    }

    pub(crate) fn set_active_file(&mut self, path: Option<String>) {
        self.active_file = path;
    }

    /// Fail unless the plugin was granted `permission`.
    fn require(&self, permission: Permission) -> Result<(), Error> {
        if self.granted.contains(&permission) {
            Ok(())
        } else {
            Err(Error::PermissionDenied)
        }
    }

    /// `text` as a path the plugin may use: valid, visible and not excluded.
    fn vault_path(&self, text: &str) -> Result<VaultPath, Error> {
        let path = VaultPath::new(text).map_err(|_| Error::InvalidPath)?;
        let hidden = path.as_str().split('/').any(|part| part.starts_with('.'));
        let excluded = self
            .vault
            .excluded
            .iter()
            .any(|folder| path.starts_with(folder));
        if hidden || excluded {
            return Err(Error::InvalidPath);
        }
        Ok(path)
    }

    fn read_text(&self, path: &VaultPath) -> Result<String, Error> {
        let bytes = self.vault.fs.read(path).map_err(io_error)?;
        String::from_utf8(bytes).map_err(|_| Error::Io("the file is not UTF-8 text".to_owned()))
    }
}

fn io_error(error: std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => Error::NotFound,
        _ => Error::Io(error.to_string()),
    }
}

/// Words (runs of non-whitespace) in a note, leaving out its frontmatter and fences.
fn body_words(text: &str, frontmatter: Option<&str>) -> u32 {
    let all = text.split_whitespace().count();
    let header = frontmatter.map_or(0, |yaml| yaml.split_whitespace().count() + 2);
    u32::try_from(all.saturating_sub(header)).unwrap_or(u32::MAX)
}

/// Raw frontmatter YAML as JSON text; `{}` if there is none or it is not valid.
fn frontmatter_json(yaml: Option<&str>) -> String {
    yaml.and_then(|yaml| serde_yaml_ng::from_str::<serde_json::Value>(yaml).ok())
        .filter(serde_json::Value::is_object)
        .map_or_else(|| "{}".to_owned(), |value| value.to_string())
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl bindings::brainforge::plugin::types::Host for HostState {}

impl Host for HostState {
    fn log(&mut self, level: Level, message: String) {
        let plugin = self.plugin_id.as_str();
        match level {
            Level::Debug => tracing::debug!(plugin, "{message}"),
            Level::Info => tracing::info!(plugin, "{message}"),
            Level::Warn => tracing::warn!(plugin, "{message}"),
            Level::Error => tracing::error!(plugin, "{message}"),
        }
    }

    fn notify(&mut self, message: String) {
        self.effects.push(Effect::Notify(message));
    }

    fn set_status(&mut self, text: String) {
        self.effects.push(Effect::Status(text));
    }

    fn active_file(&mut self) -> Option<String> {
        self.active_file.clone()
    }

    fn list_files(&mut self) -> Result<Vec<String>, Error> {
        self.require(Permission::VaultRead)?;
        let entries = self
            .vault
            .fs
            .list_files(None, &self.vault.excluded)
            .map_err(io_error)?;
        Ok(entries
            .into_iter()
            .map(|entry| entry.path.as_str().to_owned())
            .collect())
    }

    fn read_file(&mut self, path: String) -> Result<String, Error> {
        self.require(Permission::VaultRead)?;
        let path = self.vault_path(&path)?;
        self.read_text(&path)
    }

    fn get_note_info(&mut self, path: String) -> Result<NoteInfo, Error> {
        self.require(Permission::VaultRead)?;
        let vault_path = self.vault_path(&path)?;
        let text = self.read_text(&vault_path)?;
        let metadata = extract_metadata(&text);
        Ok(NoteInfo {
            words: body_words(&text, metadata.frontmatter()),
            frontmatter: frontmatter_json(metadata.frontmatter()),
            tags: metadata
                .tags()
                .iter()
                .map(|tag| tag.as_str().to_owned())
                .collect(),
            links: metadata
                .links()
                .iter()
                .map(|link| link.target().to_owned())
                .collect(),
            path,
        })
    }

    fn write_file(&mut self, path: String, contents: String) -> Result<(), Error> {
        self.require(Permission::VaultWrite)?;
        let path = self.vault_path(&path)?;
        let parent = path.parent();
        if !parent.is_empty() {
            let folder = VaultPath::new(parent).map_err(|_| Error::InvalidPath)?;
            self.vault.fs.create_dir_all(&folder).map_err(io_error)?;
        }
        self.vault
            .fs
            .write_atomic(&path, contents.as_bytes())
            .map_err(io_error)
    }

    fn get_setting(&mut self, key: String) -> Option<String> {
        self.settings.get(&key).cloned()
    }

    fn set_setting(&mut self, key: String, value: String) {
        if self.settings.get(&key) != Some(&value) {
            self.settings.insert(key, value);
            self.settings_changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use brainforge_core::OsFs;

    use super::*;

    fn state(folder: &std::path::Path, granted: &[Permission]) -> HostState {
        HostState::new(
            "test".to_owned(),
            VaultAccess {
                fs: Arc::new(OsFs::new(folder)),
                excluded: vec![VaultPath::new("Private").unwrap()],
            },
            granted.iter().copied().collect(),
            BTreeMap::new(),
            StoreLimits::default(),
        )
    }

    #[test]
    fn vault_functions_need_their_permission() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.md"), "hello").unwrap();
        let mut none = state(folder.path(), &[]);
        let mut reader = state(folder.path(), &[Permission::VaultRead]);

        assert_eq!(none.list_files(), Err(Error::PermissionDenied));
        assert_eq!(none.read_file("a.md".into()), Err(Error::PermissionDenied));
        assert_eq!(reader.read_file("a.md".into()), Ok("hello".to_owned()));
        assert_eq!(
            reader.write_file("b.md".into(), "x".into()),
            Err(Error::PermissionDenied)
        );
        assert!(!folder.path().join("b.md").exists());
    }

    #[test]
    fn hidden_excluded_and_escaping_paths_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = state(folder.path(), &Permission::ALL);

        for path in [
            "../outside.md",
            "/etc/passwd",
            ".brainforge/plugins/x/plugin.toml",
            "Notes/.hidden.md",
            "Private/secret.md",
        ] {
            assert_eq!(
                host.read_file(path.into()),
                Err(Error::InvalidPath),
                "{path}"
            );
            assert_eq!(
                host.write_file(path.into(), String::new()),
                Err(Error::InvalidPath),
                "{path}"
            );
        }
        assert_eq!(host.read_file("missing.md".into()), Err(Error::NotFound));
    }

    #[test]
    fn writes_create_folders_and_listing_skips_excluded_ones() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("Private")).unwrap();
        std::fs::write(folder.path().join("Private/secret.md"), "x").unwrap();
        let mut host = state(folder.path(), &Permission::ALL);

        host.write_file("New/Folder/note.md".into(), "text".into())
            .unwrap();

        assert_eq!(host.list_files().unwrap(), ["New/Folder/note.md"]);
    }

    #[test]
    fn note_info_reports_metadata_and_body_words() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("a.md"),
            "---\nstatus: draft\ntags: [x]\n---\nOne two #three [[Other]]\n",
        )
        .unwrap();
        let mut host = state(folder.path(), &[Permission::VaultRead]);

        let info = host.get_note_info("a.md".into()).unwrap();

        assert_eq!(info.words, 4);
        assert_eq!(info.tags, ["x", "three"]);
        assert_eq!(info.links, ["Other"]);
        let frontmatter: serde_json::Value = serde_json::from_str(&info.frontmatter).unwrap();
        assert_eq!(frontmatter["status"], "draft");
        assert_eq!(frontmatter_json(Some("- not a map")), "{}");
    }

    #[test]
    fn settings_and_effects_are_collected() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = state(folder.path(), &[]);

        host.set_setting("k".into(), "v".into());
        host.notify("hi".into());
        host.set_status("3 words".into());

        assert!(host.settings_changed);
        assert_eq!(host.get_setting("k".into()).as_deref(), Some("v"));
        assert_eq!(
            host.effects,
            [
                Effect::Notify("hi".into()),
                Effect::Status("3 words".into())
            ]
        );
    }
}
