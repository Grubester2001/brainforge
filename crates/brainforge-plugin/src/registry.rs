//! The community plugin registry: an index file in a Git repository listing plugins
//! and where to download them.
//!
//! The index is TOML:
//!
//! ```toml
//! [[plugins]]
//! id = "word-stats"
//! name = "Word stats"
//! version = "0.1.0"
//! author = "BrainForge"
//! description = "Counts words."
//! homepage = "https://example.com/word-stats"
//! manifest = "https://example.com/word-stats/0.1.0/plugin.toml"
//! wasm = "https://example.com/word-stats/0.1.0/plugin.wasm"
//! sha256 = "<hex SHA-256 of the wasm file>"
//! ```
//!
//! A download is checked before anything is written: the `plugin.toml` must have the
//! entry's id and version, and the component must have the entry's SHA-256.

use std::fs;
use std::path::Path;
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{Manifest, PluginError};

/// Largest index file accepted.
const INDEX_LIMIT: u64 = 4 << 20;
/// Largest `plugin.toml` accepted.
const MANIFEST_LIMIT: u64 = 64 << 10;
/// Largest component accepted.
const WASM_LIMIT: u64 = 64 << 20;
/// Longest a whole request may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Downloads files; the app uses [`HttpFetch`], tests a fake.
pub trait Fetch: Send + Sync {
    /// The contents of `url`.
    ///
    /// # Arguments
    ///
    /// * `url` - What to download
    /// * `limit` - Most bytes accepted
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Download`] if the file cannot be downloaded or is larger
    /// than `limit`.
    fn fetch(&self, url: &str, limit: u64) -> Result<Vec<u8>, PluginError>;
}

/// Downloads over HTTPS only, with a timeout.
#[derive(Debug, Clone)]
pub struct HttpFetch {
    agent: ureq::Agent,
}

impl Default for HttpFetch {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(Some(TIMEOUT))
            .user_agent(concat!("BrainForge/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self { agent }
    }
}

impl Fetch for HttpFetch {
    fn fetch(&self, url: &str, limit: u64) -> Result<Vec<u8>, PluginError> {
        let download_error = |error: ureq::Error| PluginError::Download(format!("{url}: {error}"));
        self.agent
            .get(url)
            .call()
            .map_err(download_error)?
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(download_error)
    }
}

/// A plugin listed in the registry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RegistryEntry {
    /// Plugin id; must match its `plugin.toml`.
    pub id: String,
    /// Name shown in the list.
    pub name: String,
    /// Latest version; must match its `plugin.toml`.
    pub version: Version,
    /// Who wrote it.
    #[serde(default)]
    pub author: String,
    /// One-line summary.
    #[serde(default)]
    pub description: String,
    /// Web page with the plugin's source and documentation.
    #[serde(default)]
    pub homepage: Option<String>,
    /// URL of the plugin's `plugin.toml`.
    pub manifest: String,
    /// URL of the plugin's component.
    pub wasm: String,
    /// Hex SHA-256 of the component.
    pub sha256: String,
}

/// The registry's list of plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Registry {
    /// Listed plugins, in the index's order.
    #[serde(default)]
    pub plugins: Vec<RegistryEntry>,
}

impl Registry {
    /// Read an index file.
    ///
    /// # Arguments
    ///
    /// * `text` - The index's TOML
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Download`] if the index is not valid.
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        toml::from_str(text)
            .map_err(|error| PluginError::Download(format!("invalid plugin list: {error}")))
    }

    /// Download and read the index at `url`.
    ///
    /// # Arguments
    ///
    /// * `fetch` - How to download
    /// * `url` - Where the index is
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Download`] if it cannot be downloaded or read.
    pub fn fetch(fetch: &dyn Fetch, url: &str) -> Result<Self, PluginError> {
        let bytes = fetch.fetch(url, INDEX_LIMIT)?;
        Self::parse(&utf8(bytes, url)?)
    }
}

impl RegistryEntry {
    /// Download the plugin and check it, then write it to `folder` (replacing what is
    /// there), ready to install.
    ///
    /// # Arguments
    ///
    /// * `fetch` - How to download
    /// * `folder` - Where the plugin's files go
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Download`] if a file cannot be downloaded or does not match
    /// the entry, [`PluginError::Manifest`] if its `plugin.toml` is invalid, or
    /// [`PluginError::Io`] if the files cannot be written.
    pub fn download(&self, fetch: &dyn Fetch, folder: &Path) -> Result<(), PluginError> {
        let manifest_text = utf8(fetch.fetch(&self.manifest, MANIFEST_LIMIT)?, &self.manifest)?;
        let manifest = Manifest::parse(&manifest_text)?;
        if manifest.id != self.id || manifest.version != self.version {
            return Err(PluginError::Download(format!(
                "the plugin list names {} {}, but its plugin.toml is {} {}",
                self.id, self.version, manifest.id, manifest.version
            )));
        }
        let wasm = fetch.fetch(&self.wasm, WASM_LIMIT)?;
        let digest = hex(&Sha256::digest(&wasm));
        if !digest.eq_ignore_ascii_case(self.sha256.trim()) {
            return Err(PluginError::Download(format!(
                "{} does not match its checksum",
                self.wasm
            )));
        }
        if folder.exists() {
            fs::remove_dir_all(folder).map_err(|error| PluginError::io(folder, error))?;
        }
        // `Manifest::parse` checked that `entry` stays inside the folder.
        let entry = folder.join(&manifest.entry);
        let write = |path: &Path, contents: &[u8]| -> Result<(), PluginError> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| PluginError::io(parent, error))?;
            }
            fs::write(path, contents).map_err(|error| PluginError::io(path, error))
        };
        write(&folder.join(crate::MANIFEST_FILE), manifest_text.as_bytes())?;
        write(&entry, &wasm)
    }
}

/// Downloaded bytes as text.
fn utf8(bytes: Vec<u8>, url: &str) -> Result<String, PluginError> {
    String::from_utf8(bytes).map_err(|_| PluginError::Download(format!("{url} is not text")))
}

/// Lowercase hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    // `fold` writes into one pre-sized String instead of allocating one per byte.
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            // Writing to a String cannot fail.
            let _ = write!(text, "{byte:02x}");
            text
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Serves fixed files by URL.
    struct FakeFetch(HashMap<&'static str, Vec<u8>>);

    impl Fetch for FakeFetch {
        fn fetch(&self, url: &str, limit: u64) -> Result<Vec<u8>, PluginError> {
            let bytes = self
                .0
                .get(url)
                .ok_or_else(|| PluginError::Download(format!("{url}: not found")))?;
            if bytes.len() as u64 > limit {
                return Err(PluginError::Download(format!("{url}: too large")));
            }
            Ok(bytes.clone())
        }
    }

    const INDEX: &str = r#"
        [[plugins]]
        id = "hello"
        name = "Hello"
        version = "1.2.0"
        manifest = "https://plugins.test/hello/plugin.toml"
        wasm = "https://plugins.test/hello/plugin.wasm"
        sha256 = "SHA"
    "#;
    const MANIFEST: &str = "id = \"hello\"\nname = \"Hello\"\nversion = \"1.2.0\"\napi = \"0.1\"\n";
    const WASM: &[u8] = b"\0asm component";

    fn fake(index: &str, manifest: &str) -> FakeFetch {
        let digest = hex(&Sha256::digest(WASM));
        FakeFetch(HashMap::from([
            (
                "https://plugins.test/index.toml",
                index.replace("SHA", &digest.to_uppercase()).into_bytes(),
            ),
            (
                "https://plugins.test/hello/plugin.toml",
                manifest.as_bytes().to_vec(),
            ),
            ("https://plugins.test/hello/plugin.wasm", WASM.to_vec()),
        ]))
    }

    #[test]
    #[ignore = "needs the network; run with `cargo test -- --ignored`"]
    fn https_downloads_work_and_plain_http_is_refused() {
        let fetch = HttpFetch::default();
        let url = "https://raw.githubusercontent.com/rust-lang/rust/HEAD/README.md";

        let readme = fetch.fetch(url, 1 << 20).unwrap();

        assert!(String::from_utf8(readme).unwrap().contains("Rust"));
        assert!(fetch.fetch("http://example.com/", 1 << 20).is_err());
        assert!(fetch.fetch(url, 16).is_err());
    }

    #[test]
    fn hex_is_lowercase_and_padded() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn listed_plugins_download_into_a_folder() {
        let fetch = fake(INDEX, MANIFEST);
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("hello");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("stale.txt"), "old").unwrap();

        let registry = Registry::fetch(&fetch, "https://plugins.test/index.toml").unwrap();
        registry.plugins[0].download(&fetch, &target).unwrap();

        assert_eq!(registry.plugins[0].version, Version::new(1, 2, 0));
        assert_eq!(registry.plugins[0].author, "");
        assert_eq!(fs::read(target.join("plugin.wasm")).unwrap(), WASM);
        assert_eq!(Manifest::load(&target).unwrap().id, "hello");
        assert!(!target.join("stale.txt").exists());
    }

    #[test]
    fn mismatched_downloads_are_refused_before_writing() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("hello");
        let other_version = MANIFEST.replace("1.2.0", "1.1.0");
        let bad_checksum = INDEX.replace("SHA", "00");
        for (index, manifest) in [
            (INDEX, other_version.as_str()),
            (bad_checksum.as_str(), MANIFEST),
        ] {
            let fetch = fake(index, manifest);
            let registry = Registry::fetch(&fetch, "https://plugins.test/index.toml").unwrap();

            let error = registry.plugins[0].download(&fetch, &target).unwrap_err();

            assert!(matches!(error, PluginError::Download(_)), "{error}");
            assert!(!target.exists());
        }
    }

    #[test]
    fn invalid_indexes_and_missing_files_are_errors() {
        let fetch = fake("plugins = 3", MANIFEST);

        assert!(Registry::fetch(&fetch, "https://plugins.test/index.toml").is_err());
        assert!(Registry::fetch(&fetch, "https://plugins.test/missing.toml").is_err());
        assert_eq!(Registry::parse("").unwrap(), Registry::default());
    }
}
