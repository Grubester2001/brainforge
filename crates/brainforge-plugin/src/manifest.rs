//! `plugin.toml`: who a plugin is, which API it was built for, and what it may do.
//!
//! ```toml
//! id = "word-stats"
//! name = "Word stats"
//! version = "1.2.0"
//! api = "0.1"                  # plugin API versions it works with (semver range)
//! min-app-version = "0.1.0"    # optional
//! description = "Counts words." # optional
//! author = "Someone"           # optional
//! permissions = ["vault-read"] # optional
//! entry = "plugin.wasm"        # optional, the default
//! ```

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::PluginError;

/// Version of the plugin API in `wit/brainforge.wit`. A change that breaks plugins
/// raises it in a way their `api` range no longer matches.
pub const API_VERSION: Version = Version::new(0, 1, 0);

/// Name of the manifest file in a plugin's folder.
pub const MANIFEST_FILE: &str = "plugin.toml";

/// Something a plugin may do beyond drawing its own views and commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// List and read files, and read note metadata.
    VaultRead,
    /// Create and replace files.
    VaultWrite,
}

impl Permission {
    /// Every permission, in display order.
    pub const ALL: [Self; 2] = [Self::VaultRead, Self::VaultWrite];

    /// What the permission allows, for the plugin settings.
    pub fn description(self) -> &'static str {
        match self {
            Self::VaultRead => "Read the files and notes in this vault",
            Self::VaultWrite => "Create and change files in this vault",
        }
    }
}

/// A parsed `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Manifest {
    /// Unique id: lowercase letters, digits and `-`. Also the plugin's folder name.
    pub id: String,
    /// Name shown in the app.
    pub name: String,
    /// The plugin's own version.
    pub version: Version,
    /// Plugin API versions the plugin works with.
    pub api: VersionReq,
    /// Oldest BrainForge version the plugin runs on.
    #[serde(default)]
    pub min_app_version: Option<Version>,
    /// One-line summary.
    #[serde(default)]
    pub description: String,
    /// Who wrote the plugin.
    #[serde(default)]
    pub author: String,
    /// What the plugin asks to be allowed to do.
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    /// The component file, relative to the plugin's folder.
    #[serde(default = "default_entry")]
    pub entry: String,
}

fn default_entry() -> String {
    "plugin.wasm".to_owned()
}

impl Manifest {
    /// Read and validate `plugin.toml` in `folder`.
    ///
    /// # Arguments
    ///
    /// * `folder` - The plugin's folder
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Io`] if the file cannot be read, [`PluginError::Manifest`]
    /// if it is not a valid manifest.
    pub fn load(folder: &Path) -> Result<Self, PluginError> {
        let path = folder.join(MANIFEST_FILE);
        let text = fs::read_to_string(&path).map_err(|error| PluginError::io(&path, error))?;
        Self::parse(&text)
    }

    /// Parse and validate manifest text.
    ///
    /// # Arguments
    ///
    /// * `text` - Contents of a `plugin.toml`
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Manifest`] if the TOML is malformed, a field is unknown or
    /// missing, the id is not lowercase letters, digits and `-`, or the entry leaves the
    /// plugin's folder.
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        let manifest: Self =
            toml::from_str(text).map_err(|error| PluginError::Manifest(error.to_string()))?;
        let valid_id = !manifest.id.is_empty()
            && manifest
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !valid_id {
            return Err(PluginError::Manifest(format!(
                "id \"{}\" must be lowercase letters, digits and -",
                manifest.id
            )));
        }
        let entry = Path::new(&manifest.entry);
        let inside = entry
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
        if manifest.entry.is_empty() || !inside {
            return Err(PluginError::Manifest(format!(
                "entry \"{}\" must be a file inside the plugin folder",
                manifest.entry
            )));
        }
        Ok(manifest)
    }

    /// Check that the plugin can run on this app.
    ///
    /// # Arguments
    ///
    /// * `app_version` - The running BrainForge version
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Incompatible`] if the plugin needs another plugin API or
    /// a newer app.
    pub fn check_compatible(&self, app_version: &Version) -> Result<(), PluginError> {
        if !self.api.matches(&API_VERSION) {
            return Err(PluginError::Incompatible(format!(
                "needs plugin API {}, this app has {API_VERSION}",
                self.api
            )));
        }
        match &self.min_app_version {
            Some(required) if required > app_version => Err(PluginError::Incompatible(format!(
                "needs BrainForge {required} or newer, this is {app_version}"
            ))),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "id = \"word-stats\"\nname = \"Word stats\"\nversion = \"1.0.0\"\n\
                         api = \"0.1\"\npermissions = [\"vault-read\"]\n";

    #[test]
    fn valid_manifests_get_defaults() {
        let manifest = Manifest::parse(VALID).unwrap();

        assert_eq!(manifest.entry, "plugin.wasm");
        assert_eq!(
            manifest.permissions.into_iter().collect::<Vec<_>>(),
            [Permission::VaultRead]
        );
        assert!(manifest.min_app_version.is_none());
    }

    #[test]
    fn bad_ids_entries_and_fields_are_rejected() {
        for text in [
            VALID.replace("word-stats", "Word Stats"),
            VALID.replace("word-stats", "../evil"),
            format!("{VALID}entry = \"../outside.wasm\"\n"),
            format!("{VALID}entry = \"/abs.wasm\"\n"),
            format!("{VALID}unknown = 1\n"),
            VALID.replace("name = \"Word stats\"\n", ""),
        ] {
            assert!(
                matches!(Manifest::parse(&text), Err(PluginError::Manifest(_))),
                "accepted {text}"
            );
        }
    }

    #[test]
    fn api_range_and_app_version_are_checked() {
        let app = Version::new(0, 1, 0);
        let manifest = Manifest::parse(VALID).unwrap();
        assert!(manifest.check_compatible(&app).is_ok());

        let future_api = Manifest::parse(&VALID.replace("\"0.1\"", "\"0.2\"")).unwrap();
        let newer_app = Manifest::parse(&format!("{VALID}min-app-version = \"0.3.0\"\n")).unwrap();

        assert!(matches!(
            future_api.check_compatible(&app),
            Err(PluginError::Incompatible(message)) if message.contains("plugin API")
        ));
        assert!(matches!(
            newer_app.check_compatible(&app),
            Err(PluginError::Incompatible(message)) if message.contains("0.3.0")
        ));
    }
}
