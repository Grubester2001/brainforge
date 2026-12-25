//! Compiling, starting and calling plugins.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimitsBuilder, Trap};

use crate::api::{Action, Element, Event, Registration, Replacement};
use crate::host::bindings::exports::brainforge::plugin::guest::Guest;
use crate::host::{HostState, bindings};
use crate::{Effect, Manifest, Permission, PluginError, VaultAccess};

/// Fuel (roughly, WebAssembly instructions) one call may use: about a second of work.
const FUEL_PER_CALL: u64 = 2_000_000_000;

/// Most linear memory one plugin may use.
const MEMORY_LIMIT: usize = 64 << 20;

/// The plugin's saved settings, in its folder.
const DATA_FILE: &str = "data.json";

/// Compiles and starts plugins. One runtime serves every plugin of the app.
pub struct PluginRuntime {
    engine: Engine,
    linker: Linker<HostState>,
    app_version: Version,
}

impl PluginRuntime {
    /// Set up the WebAssembly engine and the functions plugins may import.
    ///
    /// # Arguments
    ///
    /// * `app_version` - The running BrainForge version, for compatibility checks
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Load`] if the engine cannot be configured on this machine.
    pub fn new(app_version: Version) -> Result<Self, PluginError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(load_error)?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(load_error)?;
        // `HasSelf<HostState>` says the host functions are implemented on the store's
        // data itself, which the closure hands out.
        bindings::Plugin::add_to_linker::<HostState, HasSelf<HostState>>(&mut linker, |state| {
            state
        })
        .map_err(load_error)?;
        Ok(Self {
            engine,
            linker,
            app_version,
        })
    }

    /// Load the plugin in `folder`: check its manifest, compile and start its
    /// component, and call its `activate`.
    ///
    /// # Arguments
    ///
    /// * `folder` - The plugin's folder
    /// * `vault` - The vault the plugin works on
    /// * `granted` - Permissions the user granted; only those the manifest asks for
    ///   take effect
    ///
    /// # Errors
    ///
    /// Returns the manifest's errors, [`PluginError::Incompatible`],
    /// [`PluginError::Io`] if the component cannot be read, or [`PluginError::Load`]
    /// if it cannot be compiled, started or activated.
    pub fn load(
        &self,
        folder: &Path,
        vault: VaultAccess,
        granted: &BTreeSet<Permission>,
    ) -> Result<Plugin, PluginError> {
        let manifest = Manifest::load(folder)?;
        manifest.check_compatible(&self.app_version)?;
        let entry = folder.join(&manifest.entry);
        let bytes = fs::read(&entry).map_err(|error| PluginError::io(&entry, error))?;
        let component = Component::new(&self.engine, &bytes).map_err(load_error)?;
        let granted = manifest
            .permissions
            .intersection(granted)
            .copied()
            .collect();
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_LIMIT)
            .trap_on_grow_failure(true)
            .build();
        let state = HostState::new(
            manifest.id.clone(),
            vault,
            granted,
            read_settings(folder),
            limits,
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(FUEL_PER_CALL).map_err(load_error)?;
        let bindings = bindings::Plugin::instantiate(&mut store, &component, &self.linker)
            .map_err(load_error)?;
        let registration = bindings
            .brainforge_plugin_guest()
            .call_activate(&mut store)
            .map_err(|error| PluginError::Load(describe(&error)))?;
        Ok(Plugin {
            manifest,
            folder: folder.to_path_buf(),
            store,
            bindings,
            registration,
            crashed: None,
        })
    }
}

fn load_error(error: wasmtime::Error) -> PluginError {
    PluginError::Load(describe(&error))
}

/// A readable reason for a failed call.
fn describe(error: &wasmtime::Error) -> String {
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => "it used too much processing time".to_owned(),
        Some(Trap::AllocationTooLarge) => "it used too much memory".to_owned(),
        _ => format!("{error:#}"),
    }
}

/// Check that replacements are in order, do not overlap and cut `source` on char boundaries.
fn check_replacements(replacements: &[Replacement], source: &str) -> Result<(), PluginError> {
    // `fold` threads the end of the previous replacement through the loop, like a running
    // variable in a Python `for`; `try_fold` stops at the first `Err`.
    replacements
        .iter()
        .try_fold(0, |previous_end, replacement| {
            // `as usize` widens the WIT `u32`; it never truncates on 32- or 64-bit targets.
            let (start, end) = (replacement.start as usize, replacement.end as usize);
            if start < previous_end || end < start {
                return Err(PluginError::InvalidOutput(format!(
                    "replacement {start}..{end} is out of order"
                )));
            }
            // `is_char_boundary` is also false past the end of the text.
            if !source.is_char_boundary(start) || !source.is_char_boundary(end) {
                return Err(PluginError::InvalidOutput(format!(
                    "replacement {start}..{end} does not fit the note"
                )));
            }
            Ok(end)
        })?;
    Ok(())
}

/// Settings saved by the plugin earlier; none if the file is missing or invalid.
fn read_settings(folder: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(folder.join(DATA_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A started plugin.
pub struct Plugin {
    manifest: Manifest,
    folder: PathBuf,
    store: Store<HostState>,
    bindings: bindings::Plugin,
    registration: Registration,
    /// Why the plugin stopped; a stopped plugin is never called again.
    crashed: Option<String>,
}

impl Plugin {
    /// The plugin's manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// What the plugin added when it was activated.
    pub fn registration(&self) -> &Registration {
        &self.registration
    }

    /// Why the plugin stopped, if it did.
    pub fn crashed(&self) -> Option<&str> {
        self.crashed.as_deref()
    }

    /// Tell the plugin which note is in the active tab.
    ///
    /// # Arguments
    ///
    /// * `path` - Vault path of the active note, if any
    pub fn set_active_file(&mut self, path: Option<&str>) {
        self.store
            .data_mut()
            .set_active_file(path.map(str::to_owned));
    }

    /// Messages for the user collected since the last call.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.store.data_mut().effects)
    }

    /// Run one of the plugin's commands.
    ///
    /// # Arguments
    ///
    /// * `id` - Command id from the registration
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Command`] if the command reports a failure, or
    /// [`PluginError::Crashed`] if the plugin stopped.
    pub fn run_command(&mut self, id: &str) -> Result<(), PluginError> {
        self.call(|guest, store| guest.call_run_command(store, id))?
            .map_err(PluginError::Command)
    }

    /// The elements of a view, or of the settings page (`settings`).
    ///
    /// # Arguments
    ///
    /// * `id` - View id from the registration
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Crashed`] if the plugin stopped.
    pub fn render_view(&mut self, id: &str) -> Result<Vec<Element>, PluginError> {
        self.call(|guest, store| guest.call_render_view(store, id))
    }

    /// Tell the plugin a control in one of its views was used.
    ///
    /// # Arguments
    ///
    /// * `action` - The view, control and new value
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Crashed`] if the plugin stopped.
    pub fn on_action(&mut self, action: &Action) -> Result<(), PluginError> {
        self.call(|guest, store| guest.call_on_action(store, action))
    }

    /// Tell the plugin something happened in the app.
    ///
    /// # Arguments
    ///
    /// * `event` - What happened
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Crashed`] if the plugin stopped.
    pub fn on_event(&mut self, event: &Event) -> Result<(), PluginError> {
        self.call(|guest, store| guest.call_on_event(store, event))
    }

    /// The elements drawn in place of a fenced code block.
    ///
    /// # Arguments
    ///
    /// * `language` - One of the registered code block languages
    /// * `source` - The block's text
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Crashed`] if the plugin stopped.
    pub fn render_code_block(
        &mut self,
        language: &str,
        source: &str,
    ) -> Result<Vec<Element>, PluginError> {
        self.call(|guest, store| guest.call_render_code_block(store, language, source))
    }

    /// The plugin's rewrites of a note for the reading view.
    ///
    /// # Arguments
    ///
    /// * `path` - The note's vault path
    /// * `source` - The note's Markdown
    ///
    /// # Returns
    ///
    /// Replacements in increasing, non-overlapping order, each on char boundaries of
    /// `source`.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::Crashed`] if the plugin stopped, or
    /// [`PluginError::InvalidOutput`] if a replacement breaks those rules.
    pub fn process_markdown(
        &mut self,
        path: &str,
        source: &str,
    ) -> Result<Vec<Replacement>, PluginError> {
        let replacements =
            self.call(|guest, store| guest.call_process_markdown(store, path, source))?;
        check_replacements(&replacements, source)?;
        Ok(replacements)
    }

    /// Call into the plugin with a fresh fuel budget; a failure stops the plugin.
    fn call<R>(
        &mut self,
        call: impl FnOnce(&Guest, &mut Store<HostState>) -> wasmtime::Result<R>,
    ) -> Result<R, PluginError> {
        if let Some(reason) = &self.crashed {
            return Err(PluginError::Crashed(reason.clone()));
        }
        let result = self
            .store
            .set_fuel(FUEL_PER_CALL)
            .and_then(|()| call(self.bindings.brainforge_plugin_guest(), &mut self.store));
        self.save_settings();
        result.map_err(|error| {
            let reason = describe(&error);
            tracing::warn!(plugin = %self.manifest.id, %reason, "plugin stopped");
            self.crashed = Some(reason.clone());
            PluginError::Crashed(reason)
        })
    }

    /// Write the plugin's settings to its folder if a call changed them.
    fn save_settings(&mut self) {
        let state = self.store.data_mut();
        if !std::mem::take(&mut state.settings_changed) {
            return;
        }
        let path = self.folder.join(DATA_FILE);
        let written = serde_json::to_string_pretty(&state.settings)
            .map_err(std::io::Error::other)
            .and_then(|text| fs::write(&path, text));
        if let Err(error) = written {
            tracing::warn!(file = %path.display(), %error, "cannot save plugin settings");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replacement(start: u32, end: u32) -> Replacement {
        Replacement {
            start,
            end,
            text: String::new(),
        }
    }

    #[test]
    fn replacements_must_be_ordered_and_fit_the_note() {
        let source = "a\u{e9}bc";
        assert!(check_replacements(&[replacement(0, 1), replacement(3, 5)], source).is_ok());
        assert!(check_replacements(&[replacement(5, 5)], source).is_ok());
        assert!(check_replacements(&[replacement(3, 4), replacement(0, 1)], source).is_err());
        assert!(check_replacements(&[replacement(2, 1)], source).is_err());
        assert!(check_replacements(&[replacement(0, 2)], source).is_err());
        assert!(check_replacements(&[replacement(4, 6)], source).is_err());
    }
}
