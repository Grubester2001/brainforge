//! The vault's plugins: which are installed, enabled and granted what, loading them in
//! the background, and passing commands, view actions and events to them.
//!
//! Plugins live in `<vault>/.brainforge/plugins/<id>/`; the switches and granted
//! permissions are saved in `<vault>/.brainforge/plugins.toml`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result, bail};
use brainforge_core::VaultPath;
use brainforge_plugin::api::{Action, Element, Event, Replacement};
use brainforge_plugin::semver::Version;
use brainforge_plugin::{
    Effect, MANIFEST_FILE, Manifest, Permission, Plugin, PluginError, PluginRuntime, VaultAccess,
};
use egui::Context;
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};
use crate::plugin_ui::{ElementResponse, show_elements};

/// Plugins folder inside the vault.
pub const PLUGINS_FOLDER: &str = ".brainforge/plugins";

/// Switches and permissions file inside the vault.
const SETTINGS_FILE: &str = ".brainforge/plugins.toml";

/// A plugin's saved settings, in its folder (kept when it is updated).
const DATA_FILE: &str = "data.json";

/// How long a plugin's message stays on screen, in seconds.
const NOTICE_SECONDS: f64 = 4.0;

/// The engine and host functions, set up once per app run (it takes a moment).
fn runtime() -> Result<&'static PluginRuntime, String> {
    static RUNTIME: OnceLock<Result<PluginRuntime, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let version =
                Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| error.to_string())?;
            PluginRuntime::new(version).map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(String::clone)
}

/// One plugin's switch and granted permissions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Switch {
    enabled: bool,
    granted: BTreeSet<Permission>,
}

/// `plugins.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Switches {
    plugins: BTreeMap<String, Switch>,
}

/// Where a plugin is in its life.
pub enum PluginState {
    /// Installed but switched off (or safe mode is on).
    Off,
    /// Being compiled and started in the background.
    Loading,
    /// Running.
    Running(Box<Plugin>),
    /// Could not load, or stopped; the reason.
    Failed(String),
}

/// A plugin found in the plugins folder.
pub struct Installed {
    /// The plugin's folder.
    pub folder: PathBuf,
    /// Its manifest, or why it could not be read.
    pub manifest: Result<Manifest, String>,
    /// Running, off or failed.
    pub state: PluginState,
    /// Rendered views by id, until something changes.
    views: HashMap<String, Arc<[Element]>>,
    /// Status bar text.
    status: String,
}

impl Installed {
    /// The plugin's id: its folder name.
    pub fn id(&self) -> &str {
        self.folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    }

    fn running(&mut self) -> Option<&mut Plugin> {
        match &mut self.state {
            PluginState::Running(plugin) => Some(plugin),
            _ => None,
        }
    }
}

/// A command a plugin added to the palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommand {
    /// The plugin's id.
    pub plugin: String,
    /// The command's id within the plugin.
    pub id: String,
    /// Name shown in the palette.
    pub name: String,
}

/// A sidebar view a plugin added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginView {
    /// The plugin's id.
    pub plugin: String,
    /// The view's id within the plugin.
    pub id: String,
    /// Title shown above the view.
    pub name: String,
}

/// Whether a plugin call may change what the plugin shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallKind {
    /// Drawing a view or code block, or rewriting a note: cached results stay valid.
    Render,
    /// A command, control change or event: everything the plugin drew is redrawn.
    Update,
}

/// Add `more` to the ordered, non-overlapping `merged`, dropping any that overlap.
fn merge_replacements(merged: &mut Vec<Replacement>, more: Vec<Replacement>) {
    if merged.is_empty() {
        *merged = more;
        return;
    }
    for replacement in more {
        // `partition_point` is a binary search: the first kept replacement that ends
        // after this one starts.
        let at = merged.partition_point(|kept| kept.end <= replacement.start);
        if merged
            .get(at)
            .is_none_or(|next| next.start >= replacement.end)
        {
            merged.insert(at, replacement);
        }
    }
}

/// A plugin load finished on the background thread.
type Loaded = (String, Result<Plugin, PluginError>);

/// The vault's plugins.
pub struct PluginManager {
    root: PathBuf,
    access: VaultAccess,
    switches: Switches,
    installed: Vec<Installed>,
    safe_mode: bool,
    loaded: (Sender<Loaded>, Receiver<Loaded>),
    commands: Vec<PluginCommand>,
    views: Vec<PluginView>,
    /// Code block languages and the plugin drawing each.
    languages: HashMap<String, String>,
    /// Drawn code blocks by a hash of language and text.
    code_blocks: HashMap<u64, Arc<[Element]>>,
    /// Running plugins that rewrite notes for the reading view, in id order.
    markdown_processors: Vec<String>,
    /// Bumped whenever plugin output may have changed, so callers can drop what they
    /// cached from it.
    generation: u64,
    /// Messages for the user and when they disappear (egui time; `None` until first
    /// shown).
    notices: Vec<(String, Option<f64>)>,
    active_file: Option<String>,
}

impl PluginManager {
    /// Find the vault's plugins and start loading the enabled ones (none in safe
    /// mode).
    ///
    /// # Arguments
    ///
    /// * `root` - Vault folder
    /// * `access` - The files plugins may reach
    /// * `safe_mode` - Keep every plugin off
    pub fn new(root: &Path, access: VaultAccess, safe_mode: bool) -> Self {
        let switches = fs::read_to_string(root.join(SETTINGS_FILE))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        let mut manager = Self {
            root: root.to_path_buf(),
            access,
            switches,
            installed: Vec::new(),
            safe_mode,
            loaded: channel(),
            commands: Vec::new(),
            views: Vec::new(),
            languages: HashMap::new(),
            code_blocks: HashMap::new(),
            markdown_processors: Vec::new(),
            generation: 0,
            notices: Vec::new(),
            active_file: None,
        };
        manager.rescan();
        manager
    }

    /// The plugins folder.
    pub fn folder(&self) -> PathBuf {
        self.root.join(PLUGINS_FOLDER)
    }

    /// Installed plugins, sorted by id.
    pub fn installed(&self) -> &[Installed] {
        &self.installed
    }

    /// True while safe mode keeps every plugin off.
    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// True if the plugin is switched on (it may still be off in safe mode).
    pub fn is_enabled(&self, id: &str) -> bool {
        self.switches
            .plugins
            .get(id)
            .is_some_and(|switch| switch.enabled)
    }

    /// True if the user granted `permission` to the plugin.
    pub fn is_granted(&self, id: &str, permission: Permission) -> bool {
        self.switches
            .plugins
            .get(id)
            .is_some_and(|switch| switch.granted.contains(&permission))
    }

    /// Commands of running plugins.
    pub fn commands(&self) -> &[PluginCommand] {
        &self.commands
    }

    /// Sidebar views of running plugins.
    pub fn views(&self) -> &[PluginView] {
        &self.views
    }

    /// Status bar texts of running plugins.
    pub fn statuses(&self) -> impl Iterator<Item = &str> {
        self.installed
            .iter()
            .map(|plugin| plugin.status.as_str())
            .filter(|status| !status.is_empty())
    }

    /// Messages still on screen at egui time `now`.
    pub fn notices(&mut self, now: f64) -> impl Iterator<Item = &str> {
        // A message gets its lifetime when it is first shown.
        for (_, expires) in &mut self.notices {
            expires.get_or_insert(now + NOTICE_SECONDS);
        }
        self.notices
            .retain(|(_, expires)| expires.is_some_and(|expires| expires > now));
        self.notices.iter().map(|(message, _)| message.as_str())
    }

    /// Show `message` to the user for a few seconds.
    pub fn notify(&mut self, message: String) {
        self.notices.push((message, None));
    }

    /// Read the plugins folder again, keeping running plugins that are still there,
    /// and start the enabled plugins that are not running.
    pub fn rescan(&mut self) {
        let mut folders: Vec<PathBuf> = fs::read_dir(self.folder())
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.join(MANIFEST_FILE).is_file())
            .collect();
        folders.sort();
        let mut old: HashMap<PathBuf, Installed> = self
            .installed
            .drain(..)
            .map(|plugin| (plugin.folder.clone(), plugin))
            .collect();
        self.installed = folders
            .into_iter()
            .map(|folder| {
                old.remove(&folder).unwrap_or_else(|| Installed {
                    manifest: Manifest::load(&folder).map_err(|error| error.to_string()),
                    folder,
                    state: PluginState::Off,
                    views: HashMap::new(),
                    status: String::new(),
                })
            })
            .collect();
        for index in 0..self.installed.len() {
            self.refresh_state(index);
        }
        self.rebuild();
    }

    /// Start or stop the plugin at `index` to match its switch and safe mode.
    fn refresh_state(&mut self, index: usize) {
        let id = self.installed[index].id().to_owned();
        let wanted = self.is_enabled(&id) && !self.safe_mode;
        let plugin = &mut self.installed[index];
        match (&plugin.state, wanted) {
            (PluginState::Off | PluginState::Failed(_), true) => self.start(index),
            (PluginState::Running(_) | PluginState::Loading, false) => {
                plugin.state = PluginState::Off;
                plugin.status.clear();
                plugin.views.clear();
            }
            _ => {}
        }
    }

    /// Load the plugin at `index` on a background thread.
    fn start(&mut self, index: usize) {
        let plugin = &mut self.installed[index];
        if let Err(error) = &plugin.manifest {
            plugin.state = PluginState::Failed(error.clone());
            return;
        }
        plugin.state = PluginState::Loading;
        let id = plugin.id().to_owned();
        let folder = plugin.folder.clone();
        let access = self.access.clone();
        let granted = self
            .switches
            .plugins
            .get(&id)
            .map(|switch| switch.granted.clone())
            .unwrap_or_default();
        let sender = self.loaded.0.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("plugin-{id}"))
            .spawn(move || {
                let result = runtime()
                    .map_err(PluginError::Load)
                    .and_then(|runtime| runtime.load(&folder, access, &granted));
                // The manager is gone if the vault closed meanwhile.
                let _ = sender.send((id, result));
            });
        if let Err(error) = spawned {
            plugin.state = PluginState::Failed(error.to_string());
        }
    }

    /// Take plugins that finished loading and tell them the vault is ready.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Repainted when a plugin has something new to show
    pub fn poll(&mut self, ctx: &Context) {
        let mut changed = false;
        while let Ok((id, result)) = self.loaded.1.try_recv() {
            let Some(index) = self.index(&id) else {
                continue;
            };
            let installed = &mut self.installed[index];
            // A plugin switched off while it loaded stays off.
            if !matches!(installed.state, PluginState::Loading) {
                continue;
            }
            installed.state = match result {
                Ok(mut plugin) => {
                    plugin.set_active_file(self.active_file.as_deref());
                    PluginState::Running(Box::new(plugin))
                }
                Err(error) => PluginState::Failed(error.to_string()),
            };
            self.call(index, CallKind::Update, |plugin| {
                plugin.on_event(&Event::VaultReady)
            });
            changed = true;
        }
        if changed {
            self.rebuild();
            ctx.request_repaint();
        }
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.installed.iter().position(|plugin| plugin.id() == id)
    }

    /// Drop everything drawn from plugin output.
    fn invalidate(&mut self) {
        for installed in &mut self.installed {
            installed.views.clear();
        }
        self.code_blocks.clear();
        self.generation += 1;
    }

    /// Call a running plugin and collect its messages; after an update call, or if the
    /// plugin stops (it is then marked failed), everything drawn is redrawn.
    fn call<R>(
        &mut self,
        index: usize,
        kind: CallKind,
        call: impl FnOnce(&mut Plugin) -> Result<R, PluginError>,
    ) -> Option<R> {
        let installed = &mut self.installed[index];
        let plugin = installed.running()?;
        let result = call(plugin);
        for effect in plugin.take_effects() {
            match effect {
                Effect::Notify(message) => self.notices.push((message, None)),
                Effect::Status(text) => installed.status = text,
            }
        }
        let value = match result {
            Ok(value) => Some(value),
            Err(PluginError::Command(message)) => {
                self.notices.push((message, None));
                None
            }
            Err(error @ PluginError::InvalidOutput(_)) => {
                self.notices
                    .push((format!("{}: {error}", installed.id()), None));
                None
            }
            Err(error) => {
                let reason = error.to_string();
                self.notices
                    .push((format!("{}: {reason}", installed.id()), None));
                installed.state = PluginState::Failed(reason);
                installed.status.clear();
                // `rebuild` redraws everything, so the plugin is not asked again.
                self.rebuild();
                return None;
            }
        };
        if kind == CallKind::Update {
            self.invalidate();
        }
        value
    }

    /// Collect commands, views and code block languages of running plugins.
    fn rebuild(&mut self) {
        self.commands.clear();
        self.views.clear();
        self.languages.clear();
        self.markdown_processors.clear();
        self.invalidate();
        for installed in &self.installed {
            let PluginState::Running(plugin) = &installed.state else {
                continue;
            };
            let id = installed.id();
            let registration = plugin.registration();
            self.commands
                .extend(registration.commands.iter().map(|command| PluginCommand {
                    plugin: id.to_owned(),
                    id: command.id.clone(),
                    name: command.name.clone(),
                }));
            self.views
                .extend(registration.views.iter().map(|view| PluginView {
                    plugin: id.to_owned(),
                    id: view.id.clone(),
                    name: view.name.clone(),
                }));
            for language in &registration.code_block_languages {
                self.languages
                    .entry(language.clone())
                    .or_insert_with(|| id.to_owned());
            }
            if registration.markdown_processor {
                self.markdown_processors.push(id.to_owned());
            }
        }
    }

    /// Run a plugin command.
    ///
    /// # Arguments
    ///
    /// * `command` - The command, as listed by [`PluginManager::commands`]
    pub fn run_command(&mut self, command: &PluginCommand) {
        if let Some(index) = self.index(&command.plugin) {
            self.call(index, CallKind::Update, |plugin| {
                plugin.run_command(&command.id)
            });
        }
    }

    /// The elements of a plugin's view (or its settings page, `settings`), rendered
    /// again only after something changed.
    ///
    /// # Arguments
    ///
    /// * `plugin` - Plugin id
    /// * `view` - View id
    pub fn view(&mut self, plugin: &str, view: &str) -> Arc<[Element]> {
        let Some(index) = self.index(plugin) else {
            return Arc::new([]);
        };
        if let Some(elements) = self.installed[index].views.get(view) {
            return Arc::clone(elements);
        }
        let elements: Arc<[Element]> = self
            .call(index, CallKind::Render, |plugin| plugin.render_view(view))
            .unwrap_or_default()
            .into();
        // `call` may have stopped the plugin; only a running plugin's view is kept.
        if let Some(installed) = self.installed.get_mut(index)
            && matches!(installed.state, PluginState::Running(_))
        {
            installed
                .views
                .insert(view.to_owned(), Arc::clone(&elements));
        }
        elements
    }

    /// Pass a control change in one of a plugin's views to it.
    ///
    /// # Arguments
    ///
    /// * `plugin` - Plugin id
    /// * `action` - The view, control and new value
    pub fn action(&mut self, plugin: &str, action: &Action) {
        if let Some(index) = self.index(plugin) {
            self.call(index, CallKind::Update, |running| running.on_action(action));
        }
    }

    /// Tell every running plugin something happened.
    ///
    /// # Arguments
    ///
    /// * `event` - What happened
    pub fn broadcast(&mut self, event: &Event) {
        for index in 0..self.installed.len() {
            self.call(index, CallKind::Update, |plugin| plugin.on_event(event));
        }
    }

    /// Note the active note; on a change, running plugins learn it and get a
    /// file-opened event.
    ///
    /// # Arguments
    ///
    /// * `path` - Vault path of the note in the active tab
    pub fn set_active_file(&mut self, path: Option<&str>) {
        if self.active_file.as_deref() == path {
            return;
        }
        self.active_file = path.map(str::to_owned);
        for installed in &mut self.installed {
            if let Some(plugin) = installed.running() {
                plugin.set_active_file(path);
            }
        }
        if let Some(path) = path {
            self.broadcast(&Event::FileOpened(path.to_owned()));
        }
    }

    /// True if a running plugin draws code blocks of `language`.
    pub fn draws_language(&self, language: &str) -> bool {
        self.languages.contains_key(language)
    }

    /// The elements drawn for a code block, if a running plugin handles its language.
    ///
    /// # Arguments
    ///
    /// * `language` - The block's language
    /// * `source` - The block's text
    pub fn code_block(&mut self, language: &str, source: &str) -> Option<Arc<[Element]>> {
        let plugin = self.languages.get(language)?.clone();
        let mut hasher = DefaultHasher::new();
        (language, source).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(elements) = self.code_blocks.get(&key) {
            return Some(Arc::clone(elements));
        }
        let index = self.index(&plugin)?;
        let elements: Arc<[Element]> = self
            .call(index, CallKind::Render, |running| {
                running.render_code_block(language, source)
            })?
            .into();
        self.code_blocks.insert(key, Arc::clone(&elements));
        Some(elements)
    }

    /// A number that changes whenever plugin output may have changed, or `None` if no
    /// running plugin rewrites notes; a note rewritten earlier at the same generation
    /// is still current.
    pub fn markdown_generation(&self) -> Option<u64> {
        (!self.markdown_processors.is_empty()).then_some(self.generation)
    }

    /// How the running plugins rewrite a note for the reading view.
    ///
    /// Every processor sees the note as written; a replacement overlapping one from an
    /// earlier plugin (in id order) is dropped.
    ///
    /// # Arguments
    ///
    /// * `path` - The note's vault path
    /// * `source` - The note's Markdown
    ///
    /// # Returns
    ///
    /// Replacements in increasing, non-overlapping order.
    pub fn process_markdown(&mut self, path: &str, source: &str) -> Vec<Replacement> {
        let mut merged: Vec<Replacement> = Vec::new();
        // `clone` the id list so `self.call` can borrow `self` mutably inside the loop.
        for id in self.markdown_processors.clone() {
            let Some(index) = self.index(&id) else {
                continue;
            };
            let Some(replacements) = self.call(index, CallKind::Render, |plugin| {
                plugin.process_markdown(path, source)
            }) else {
                continue;
            };
            merge_replacements(&mut merged, replacements);
        }
        merged
    }

    /// Switch a plugin on or off and save the choice.
    ///
    /// # Arguments
    ///
    /// * `id` - Plugin id
    /// * `enabled` - On or off
    ///
    /// # Errors
    ///
    /// Returns an error if the switches cannot be saved.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<()> {
        self.switches
            .plugins
            .entry(id.to_owned())
            .or_default()
            .enabled = enabled;
        self.save()?;
        if let Some(index) = self.index(id) {
            self.refresh_state(index);
            self.rebuild();
        }
        Ok(())
    }

    /// Grant or withdraw a permission and save the choice; a running plugin restarts
    /// so the change takes effect.
    ///
    /// # Arguments
    ///
    /// * `id` - Plugin id
    /// * `permission` - The permission
    /// * `granted` - Grant or withdraw
    ///
    /// # Errors
    ///
    /// Returns an error if the switches cannot be saved.
    pub fn set_granted(&mut self, id: &str, permission: Permission, granted: bool) -> Result<()> {
        let switch = self.switches.plugins.entry(id.to_owned()).or_default();
        if granted {
            switch.granted.insert(permission);
        } else {
            switch.granted.remove(&permission);
        }
        self.save()?;
        if let Some(index) = self.index(id)
            && matches!(self.installed[index].state, PluginState::Running(_))
        {
            self.installed[index].state = PluginState::Off;
            self.refresh_state(index);
            self.rebuild();
        }
        Ok(())
    }

    /// Use new vault access (the excluded folders changed); running plugins restart
    /// so they see the change.
    pub fn set_access(&mut self, access: VaultAccess) {
        self.access = access;
        for index in 0..self.installed.len() {
            if matches!(self.installed[index].state, PluginState::Running(_)) {
                self.installed[index].state = PluginState::Off;
                self.refresh_state(index);
            }
        }
        self.rebuild();
    }

    /// Turn safe mode on (every plugin off) or off (enabled plugins start).
    pub fn set_safe_mode(&mut self, safe_mode: bool) {
        if self.safe_mode == safe_mode {
            return;
        }
        self.safe_mode = safe_mode;
        for index in 0..self.installed.len() {
            self.refresh_state(index);
        }
        self.rebuild();
    }

    /// Copy the plugin in `source` into the plugins folder: a new plugin is off until
    /// switched on; a newer version of an installed plugin replaces it, keeping its
    /// switch, permissions and saved settings.
    ///
    /// # Arguments
    ///
    /// * `source` - A folder holding `plugin.toml` and the component
    ///
    /// # Returns
    ///
    /// The plugin's id
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest is invalid, the same or a newer version is
    /// installed, or the files cannot be copied.
    pub fn install(&mut self, source: &Path) -> Result<String> {
        let manifest = Manifest::load(source)?;
        let target = self.folder().join(&manifest.id);
        if target.exists() {
            let installed = self
                .index(&manifest.id)
                .and_then(|index| self.installed[index].manifest.as_ref().ok())
                .map(|installed| installed.version.clone());
            match installed {
                Some(version) if manifest.version > version => {
                    self.update(source, &manifest.id, &target)?;
                }
                Some(version) => bail!(
                    "{} {version} is already installed; only a newer version replaces it",
                    manifest.id
                ),
                None => bail!("a plugin with the id {} is already installed", manifest.id),
            }
        } else {
            copy_folder(source, &target)
                .with_context(|| format!("cannot copy the plugin into {}", target.display()))?;
        }
        self.rescan();
        Ok(manifest.id)
    }

    /// Replace the installed plugin `id` in `target` with the one in `source`.
    fn update(&mut self, source: &Path, id: &str, target: &Path) -> Result<()> {
        // The new files go next to the old ones first, so a failed copy leaves the
        // installed version untouched.
        let staging = target.with_extension("updating");
        if staging.exists() {
            fs::remove_dir_all(&staging)?;
        }
        copy_folder(source, &staging)
            .with_context(|| format!("cannot copy the plugin into {}", staging.display()))?;
        let data = target.join(DATA_FILE);
        if data.exists() {
            fs::copy(&data, staging.join(DATA_FILE))?;
        }
        // Forget the running old version before its folder goes away.
        if let Some(index) = self.index(id) {
            self.installed.remove(index);
        }
        retry_while_busy(|| fs::remove_dir_all(target))
            .with_context(|| format!("cannot remove the old version in {}", target.display()))?;
        retry_while_busy(|| fs::rename(&staging, target))
            .with_context(|| format!("cannot move the new version into {}", target.display()))?;
        Ok(())
    }

    /// Delete a plugin's folder and forget its switches.
    ///
    /// # Arguments
    ///
    /// * `id` - Plugin id
    ///
    /// # Errors
    ///
    /// Returns an error if the folder cannot be deleted or the switches saved.
    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        let index = self.index(id).context("the plugin is not installed")?;
        let folder = self.installed.remove(index).folder;
        fs::remove_dir_all(&folder)
            .with_context(|| format!("cannot delete {}", folder.display()))?;
        self.switches.plugins.remove(id);
        self.save()?;
        self.rebuild();
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let path = self.root.join(SETTINGS_FILE);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let text = toml::to_string_pretty(&self.switches)?;
        fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))
    }
}

/// Run a file operation again while it fails with "access denied", a few times over
/// about a second. On Windows a just-deleted folder, or a file a virus scanner is
/// reading, refuses renames for a moment; elsewhere the first try decides.
fn retry_while_busy<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const ATTEMPTS: u64 = 8;
    for attempt in 1..ATTEMPTS {
        match operation() {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(25 * attempt));
            }
            result => return result,
        }
    }
    operation()
}

/// Copy `source` and everything in it to `target` (which must not exist).
fn copy_folder(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

/// What the user did on the Plugins settings page that the app handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginPageRequest {
    /// Choose a plugin folder to install.
    Install,
    /// Open the plugins folder in the system's file manager.
    OpenFolder(PathBuf),
}

impl super::Workspace {
    /// Take loaded plugins and tell them about the active note.
    pub(super) fn poll_plugins(&mut self, ctx: &Context) {
        // `borrow_mut` (rather than `get_mut`) lets the active path stay borrowed from
        // the rest of `self` without copying it every frame.
        let mut plugins = self.plugins.borrow_mut();
        plugins.poll(ctx);
        plugins.set_active_file(self.active_path().map(VaultPath::as_str));
        for (id, download) in self.community.poll() {
            let installed = download.map_err(anyhow::Error::from).and_then(|folder| {
                let installed = plugins.install(&folder);
                // The checked copy is not needed once installed (or refused).
                if let Err(error) = fs::remove_dir_all(&folder) {
                    tracing::warn!(%error, "cannot remove the downloaded plugin");
                }
                installed
            });
            match installed {
                Ok(_) => plugins.notify(tf(
                    "Installed {id}. Switch it on in Settings > Plugins.",
                    &[("id", &id)],
                )),
                Err(error) => {
                    self.error = Some(format!("Cannot install {id}: {error:#}"));
                }
            }
        }
    }

    /// Draw plugins' messages in the bottom-right corner.
    pub(super) fn plugin_notices(&mut self, ctx: &Context) {
        let now = ctx.input(|input| input.time);
        let plugins = self.plugins.get_mut();
        let mut notices = plugins.notices(now).peekable();
        if notices.peek().is_none() {
            return;
        }
        egui::Area::new(egui::Id::unique("brainforge-plugin-notices"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -36.0))
            .show(ctx, |ui| {
                for notice in notices {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(notice);
                    });
                }
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// The right sidebar's Plugins tab: every plugin view, one section each.
    pub(super) fn plugins_view(&mut self, ui: &mut egui::Ui, actions: &mut Vec<super::Action>) {
        let plugins = self.plugins.get_mut();
        if plugins.views().is_empty() {
            ui.weak("No plugin adds a view.");
            return;
        }
        // Cloned because drawing a view calls into its plugin, which needs `plugins`
        // mutably; a few short names per frame.
        for view in plugins.views().to_vec() {
            egui::CollapsingHeader::new(&view.name)
                .id_salt(("brainforge-plugin-view", &view.plugin, &view.id))
                .default_open(true)
                .show(ui, |ui| {
                    let elements = plugins.view(&view.plugin, &view.id);
                    match show_elements(ui, &view.id, &elements, true) {
                        Some(ElementResponse::Action(action)) => {
                            plugins.action(&view.plugin, &action);
                        }
                        Some(ElementResponse::Open(path)) => {
                            if let Ok(path) = VaultPath::new(&path) {
                                actions.push(super::Action::Open {
                                    path,
                                    how: super::OpenIn::Current,
                                });
                            }
                        }
                        None => {}
                    }
                });
        }
    }

    /// Commands added by running plugins, for the command palette.
    ///
    /// A `Ref` is a borrow of the plugins checked at run time; drop it before calling
    /// anything that changes the workspace.
    pub fn plugin_commands(&self) -> std::cell::Ref<'_, [PluginCommand]> {
        std::cell::Ref::map(self.plugins.borrow(), PluginManager::commands)
    }

    /// Run a command a plugin added.
    ///
    /// # Arguments
    ///
    /// * `command` - One of [`super::Workspace::plugin_commands`]
    pub fn run_plugin_command(&mut self, command: &PluginCommand) {
        self.plugins.get_mut().run_command(command);
    }

    /// Start the enabled plugins, or with `safe_mode` keep every plugin off.
    pub fn set_plugin_safe_mode(&mut self, safe_mode: bool) {
        self.plugins.get_mut().set_safe_mode(safe_mode);
    }

    /// Install the plugin in `folder` (switched off) and report the outcome.
    ///
    /// # Arguments
    ///
    /// * `folder` - A folder holding `plugin.toml` and the component
    pub fn install_plugin(&mut self, folder: &Path) {
        if let Err(error) = self.plugins.get_mut().install(folder) {
            self.error = Some(format!("Cannot install the plugin: {error:#}"));
        }
    }

    /// The vault part of the Plugins settings page: each plugin with its switch,
    /// permissions, state and settings, and install and uninstall buttons.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw (the app's settings window)
    /// * `registry` - Address of the community plugin list
    ///
    /// # Returns
    ///
    /// A request for the app (pick a folder, open the folder), if one was made
    pub fn plugin_settings_ui(
        &mut self,
        ui: &mut egui::Ui,
        registry: &str,
    ) -> Option<PluginPageRequest> {
        let mut request = None;
        let plugins = self.plugins.get_mut();
        ui.horizontal(|ui| {
            if ui.button(t("Install from folder...")).clicked() {
                request = Some(PluginPageRequest::Install);
            }
            if ui.button(t("Open plugins folder")).clicked() {
                request = Some(PluginPageRequest::OpenFolder(plugins.folder()));
            }
            if ui.button(t("Reload")).clicked() {
                plugins.rescan();
            }
        });
        ui.add_space(6.0);
        if plugins.installed().is_empty() {
            ui.weak(t("No plugins are installed."));
        }
        let mut problem = None;
        let mut uninstall = None;
        let ids: Vec<String> = plugins
            .installed()
            .iter()
            .map(|installed| installed.id().to_owned())
            .collect();
        for id in &ids {
            ui.separator();
            if let Err(error) = plugin_entry(ui, plugins, id, &mut uninstall) {
                problem = Some(format!("{error:#}"));
            }
        }
        if let Some(id) = uninstall
            && let Err(error) = plugins.uninstall(&id)
        {
            problem = Some(format!("{error:#}"));
        }
        if problem.is_some() {
            self.error = problem;
        }
        ui.separator();
        egui::CollapsingHeader::new(t("Community plugins"))
            .default_open(true)
            .show(ui, |ui| {
                let downloads = self.root.join(super::community::DOWNLOADS_FOLDER);
                self.community
                    .ui(ui, registry, self.plugins.get_mut(), &downloads);
            });
        request
    }
}

/// One plugin on the settings page.
fn plugin_entry(
    ui: &mut egui::Ui,
    plugins: &mut PluginManager,
    id: &str,
    uninstall: &mut Option<String>,
) -> Result<()> {
    let Some(index) = plugins.index(id) else {
        return Ok(());
    };
    let installed = &plugins.installed()[index];
    let (title, manifest) = match &installed.manifest {
        Ok(manifest) => (
            format!("{} {}", manifest.name, manifest.version),
            Some(manifest.clone()),
        ),
        Err(_) => (id.to_owned(), None),
    };
    let state = match &installed.state {
        PluginState::Off if plugins.safe_mode() && plugins.is_enabled(id) => {
            Some(t("Off in safe mode").to_owned())
        }
        PluginState::Off => None,
        PluginState::Loading => Some(t("Loading...").to_owned()),
        PluginState::Running(_) => Some(t("Running").to_owned()),
        PluginState::Failed(reason) => Some(reason.clone()),
    };
    let has_settings = matches!(
        &installed.state,
        PluginState::Running(plugin) if plugin.registration().has_settings
    );
    let mut enabled = plugins.is_enabled(id);
    if ui.checkbox(&mut enabled, title).changed() {
        plugins.set_enabled(id, enabled)?;
    }
    ui.indent(("brainforge-plugin-entry", id), |ui| -> Result<()> {
        let Some(manifest) = manifest else {
            if let Err(error) = &plugins.installed()[index].manifest {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            return Ok(());
        };
        if !manifest.description.is_empty() {
            ui.label(&manifest.description);
        }
        if !manifest.author.is_empty() {
            ui.weak(tf("By {author}", &[("author", &manifest.author)]));
        }
        if let Some(state) = state {
            ui.weak(state);
        }
        for permission in manifest.permissions.iter().copied() {
            let mut granted = plugins.is_granted(id, permission);
            if ui
                .checkbox(&mut granted, t(permission.description()))
                .changed()
            {
                plugins.set_granted(id, permission, granted)?;
            }
        }
        if has_settings {
            egui::CollapsingHeader::new(t("Options"))
                .id_salt(("brainforge-plugin-options", id))
                .show(ui, |ui| {
                    let elements = plugins.view(id, "settings");
                    if let Some(ElementResponse::Action(action)) =
                        show_elements(ui, "settings", &elements, true)
                    {
                        plugins.action(id, &action);
                    }
                });
        }
        let confirm_id = ui.scope_id().with("confirm-uninstall");
        let confirming = ui.data(|data| data.get_temp::<bool>(confirm_id).unwrap_or(false));
        let label = if confirming {
            t("Really uninstall?")
        } else {
            t("Uninstall")
        };
        if ui.small_button(label).clicked() {
            if confirming {
                *uninstall = Some(id.to_owned());
            }
            ui.data_mut(|data| data.insert_temp(confirm_id, !confirming));
        }
        Ok(())
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_files_are_retried_and_other_errors_are_not() {
        let mut calls = 0;
        let result = retry_while_busy(|| {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                Ok(calls)
            }
        });
        assert_eq!(result.unwrap(), 3);

        let mut calls = 0;
        let result: io::Result<()> = retry_while_busy(|| {
            calls += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    fn replacement(start: u32, end: u32, text: &str) -> Replacement {
        Replacement {
            start,
            end,
            text: text.to_owned(),
        }
    }

    #[test]
    fn merged_replacements_stay_ordered_and_drop_overlaps() {
        let mut merged = Vec::new();
        merge_replacements(
            &mut merged,
            vec![replacement(2, 4, "a"), replacement(8, 9, "b")],
        );

        merge_replacements(
            &mut merged,
            vec![
                replacement(0, 1, "c"),
                replacement(3, 5, "overlap"),
                replacement(5, 8, "d"),
                replacement(10, 10, "e"),
            ],
        );

        let texts: Vec<&str> = merged.iter().map(|kept| kept.text.as_str()).collect();
        assert_eq!(texts, ["c", "a", "d", "b", "e"]);
    }
}
