//! Sandboxed WebAssembly plugins for BrainForge.
//!
//! A plugin is a folder holding a [`Manifest`] (`plugin.toml`) and a WebAssembly
//! component built for the `plugin` world in `wit/brainforge.wit`. [`PluginRuntime`]
//! compiles and starts plugins; each [`Plugin`] runs in its own store with:
//!
//! - no file system, network or environment access through WASI,
//! - vault access only through host functions, and only with the permissions the user
//!   granted,
//! - a memory limit and a fuel (instruction) budget for every call, so a plugin that
//!   loops forever or allocates without end is stopped and disabled instead of
//!   freezing the app.
//!
//! Calls are synchronous: the app calls a plugin, the plugin calls back into host
//! functions (the `host` interface of the WIT file), and messages for the user
//! ([`Effect`]s) are collected for the app to show afterwards.

mod host;
mod manifest;
mod registry;
mod runtime;

use std::path::Path;

pub use host::{Effect, VaultAccess};
pub use manifest::{API_VERSION, MANIFEST_FILE, Manifest, Permission};
pub use registry::{Fetch, HttpFetch, Registry, RegistryEntry};
pub use runtime::{Plugin, PluginRuntime};
/// Versions of apps, plugins and the plugin API.
pub use semver;

/// Types of the plugin API, generated from `wit/brainforge.wit`.
pub mod api {
    pub use crate::host::bindings::brainforge::plugin::types::{
        Action, Button, Command, Element, Event, NoteLink, Registration, Replacement, TextInput,
        Toggle, View,
    };
}

/// Why a plugin could not be loaded or run.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// A plugin file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: String,
        /// The underlying error.
        source: std::io::Error,
    },
    /// `plugin.toml` is malformed or invalid.
    #[error("invalid plugin.toml: {0}")]
    Manifest(String),
    /// The plugin was built for another plugin API or a newer app.
    #[error("incompatible plugin: {0}")]
    Incompatible(String),
    /// The component could not be compiled or started.
    #[error("cannot load the plugin: {0}")]
    Load(String),
    /// The plugin trapped, ran out of fuel or memory, or failed in an earlier call
    /// (after which it stays stopped).
    #[error("the plugin stopped: {0}")]
    Crashed(String),
    /// A command of the plugin reported a failure.
    #[error("{0}")]
    Command(String),
    /// The plugin returned something the app cannot use, such as replacements out of
    /// order; the plugin keeps running.
    #[error("the plugin returned invalid output: {0}")]
    InvalidOutput(String),
    /// The community plugin list or a plugin could not be downloaded, or did not match
    /// what the list says.
    #[error("download failed: {0}")]
    Download(String),
}

impl PluginError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            source,
        }
    }
}
