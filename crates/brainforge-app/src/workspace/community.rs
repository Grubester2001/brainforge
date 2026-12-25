//! Browsing the community plugin registry and downloading plugins from it.
//!
//! The list and the downloads come in on background threads; finished downloads are
//! installed by the workspace like a plugin installed from a folder.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use brainforge_plugin::{Fetch, HttpFetch, PluginError, Registry, RegistryEntry};
use egui::{Context, TextEdit, Ui};

use super::plugins::PluginManager;
use crate::i18n::{t, tf};

/// Where downloads are checked before they are installed (beside, not in, the plugins
/// folder, so a half-written plugin is never loaded).
pub const DOWNLOADS_FOLDER: &str = ".brainforge/plugin-downloads";

/// The state of the plugin list.
#[derive(Debug, Default)]
enum Listing {
    /// Not asked for yet.
    #[default]
    Idle,
    Loading,
    Ready(Registry),
    Failed(String),
}

/// Work a background thread finished.
enum Finished {
    Listed(Result<Registry, PluginError>),
    Downloaded {
        id: String,
        result: Result<PathBuf, PluginError>,
    },
}

/// A download that finished: the plugin id and the folder holding the checked plugin.
pub type Download = (String, Result<PathBuf, PluginError>);

/// The community plugin browser.
pub struct Community {
    fetch: Arc<dyn Fetch>,
    listing: Listing,
    /// Ids of plugins being downloaded.
    downloading: BTreeSet<String>,
    finished: (Sender<Finished>, Receiver<Finished>),
    filter: String,
}

impl Default for Community {
    fn default() -> Self {
        Self::new(Arc::new(HttpFetch::default()))
    }
}

impl Community {
    /// A browser that downloads with `fetch`.
    ///
    /// # Arguments
    ///
    /// * `fetch` - How to download (HTTPS in the app, a fake in tests)
    pub fn new(fetch: Arc<dyn Fetch>) -> Self {
        Self {
            fetch,
            listing: Listing::Idle,
            downloading: BTreeSet::new(),
            finished: channel(),
            filter: String::new(),
        }
    }

    /// Run `work` on a background thread and repaint when it is done.
    fn spawn(&self, ctx: &Context, work: impl FnOnce(&dyn Fetch) -> Finished + Send + 'static) {
        // Each thread gets its own handles: `Arc::clone` shares the downloader, and a
        // cloned `Sender` (unlike a Python queue, a channel end is moved into the thread).
        let fetch = Arc::clone(&self.fetch);
        let sender = self.finished.0.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // The receiver only goes away with the workspace; nothing is left to tell.
            let _ = sender.send(work(fetch.as_ref()));
            ctx.request_repaint();
        });
    }

    /// Start downloading the plugin list.
    fn load(&mut self, ctx: &Context, url: &str) {
        self.listing = Listing::Loading;
        let url = url.to_owned();
        self.spawn(ctx, move |fetch| {
            Finished::Listed(Registry::fetch(fetch, &url))
        });
    }

    /// Start downloading `entry` into `<downloads>/<id>`.
    fn download(&mut self, ctx: &Context, entry: &RegistryEntry, downloads: &Path) {
        self.downloading.insert(entry.id.clone());
        let entry = entry.clone();
        let folder = downloads.join(&entry.id);
        self.spawn(ctx, move |fetch| Finished::Downloaded {
            result: entry.download(fetch, &folder).map(|()| folder),
            id: entry.id,
        });
    }

    /// Take the list and downloads that finished.
    ///
    /// # Returns
    ///
    /// The finished downloads, to install
    pub fn poll(&mut self) -> Vec<Download> {
        let mut downloads = Vec::new();
        while let Ok(finished) = self.finished.1.try_recv() {
            match finished {
                Finished::Listed(Ok(registry)) => self.listing = Listing::Ready(registry),
                Finished::Listed(Err(error)) => self.listing = Listing::Failed(error.to_string()),
                Finished::Downloaded { id, result } => {
                    self.downloading.remove(&id);
                    downloads.push((id, result));
                }
            }
        }
        downloads
    }

    /// The community section of the Plugins settings page.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw
    /// * `url` - The plugin list's address
    /// * `plugins` - The vault's plugins, to show which are installed
    /// * `downloads` - Folder downloads go to
    pub fn ui(&mut self, ui: &mut Ui, url: &str, plugins: &PluginManager, downloads: &Path) {
        let ctx = ui.ctx().clone();
        match &self.listing {
            Listing::Idle => {
                if ui.button(t("Browse community plugins")).clicked() {
                    self.load(&ctx, url);
                }
                return;
            }
            Listing::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("Loading the plugin list..."));
                });
                return;
            }
            Listing::Failed(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
                if ui.button(t("Try again")).clicked() {
                    self.load(&ctx, url);
                }
                return;
            }
            Listing::Ready(_) => {}
        }
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.filter).hint_text(t("Filter")));
            if ui.button(t("Reload list")).clicked() {
                self.load(&ctx, url);
            }
        });
        let Listing::Ready(registry) = &self.listing else {
            return;
        };
        let filter = self.filter.to_lowercase();
        let mut chosen = None;
        let mut shown = 0;
        for entry in registry
            .plugins
            .iter()
            .filter(|entry| matches(entry, &filter))
        {
            shown += 1;
            ui.separator();
            if entry_ui(ui, entry, plugins, self.downloading.contains(&entry.id)) {
                chosen = Some(entry.clone());
            }
        }
        if shown == 0 {
            ui.weak(t("No plugins match."));
        }
        if let Some(entry) = chosen {
            self.download(&ctx, &entry, downloads);
        }
    }
}

/// True if `filter` (lowercase) is empty or in the entry's name, author or description.
fn matches(entry: &RegistryEntry, filter: &str) -> bool {
    filter.is_empty()
        || [&entry.name, &entry.author, &entry.description]
            .iter()
            .any(|text| text.to_lowercase().contains(filter))
}

/// One listed plugin with its install button; true if the button was clicked.
fn entry_ui(ui: &mut Ui, entry: &RegistryEntry, plugins: &PluginManager, busy: bool) -> bool {
    let installed = plugins
        .installed()
        .iter()
        .find(|installed| installed.id() == entry.id)
        .and_then(|installed| installed.manifest.as_ref().ok())
        .map(|manifest| &manifest.version);
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.strong(format!("{} {}", entry.name, entry.version));
        if busy {
            ui.spinner();
            ui.weak(t("Downloading..."));
            return;
        }
        match installed {
            None => clicked = ui.button(t("Install")).clicked(),
            Some(version) if *version < entry.version => {
                let version = entry.version.to_string();
                clicked = ui
                    .button(tf("Update to {version}", &[("version", &version)]))
                    .clicked();
            }
            Some(_) => {
                ui.weak(t("Installed"));
            }
        }
    });
    if !entry.author.is_empty() {
        ui.weak(tf("By {author}", &[("author", &entry.author)]));
    }
    if !entry.description.is_empty() {
        ui.label(&entry.description);
    }
    if let Some(homepage) = &entry.homepage {
        ui.hyperlink(homepage);
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_searches_name_author_and_description() {
        let entry = RegistryEntry {
            id: "a".into(),
            name: "Word Stats".into(),
            version: brainforge_plugin::semver::Version::new(1, 0, 0),
            author: "Ada".into(),
            description: "Counts things".into(),
            homepage: None,
            manifest: String::new(),
            wasm: String::new(),
            sha256: String::new(),
        };

        assert!(matches(&entry, ""));
        assert!(matches(&entry, "word"));
        assert!(matches(&entry, "ada"));
        assert!(matches(&entry, "things"));
        assert!(!matches(&entry, "graph"));
    }
}
