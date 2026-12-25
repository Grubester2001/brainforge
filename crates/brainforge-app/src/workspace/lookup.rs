//! Vault lookups the editor and reading view need: autocomplete, embeds, note text and
//! embedded search results.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use brainforge_core::{Vault, VaultFs, VaultPath};
use brainforge_export::{Image, ImageFormat, Resolver};
use brainforge_markdown::parse_document;
use brainforge_plugin::api::Element;

use super::plugins::PluginManager;
use super::util::split_target;
use crate::commands::Command;
use crate::editor::{CompletionKind, CompletionSource, EmbedResolver};
use crate::fuzzy::rank;
use crate::media::file_uri;
use crate::modules::ModuleSettings;
use crate::reading::{ReadingResolver, section};
use crate::search::{QueryBlock, QueryBlocks};

/// Autocomplete candidates, built once per vault change.
#[derive(Debug, Default)]
pub struct Names {
    /// What `[[` inserts for each file: its name if unique, else its path.
    notes: Vec<String>,
    /// Every tag in the vault, without `#`.
    tags: Vec<String>,
}

impl Names {
    /// Collect link names and tags from the vault's index.
    pub fn build(vault: &Vault) -> Self {
        let index = vault.index();
        let mut tags = BTreeSet::new();
        let notes = index
            .files()
            .map(|(id, path)| {
                if let Some(metadata) = index.metadata(id) {
                    tags.extend(metadata.tags().iter().map(|tag| tag.as_str()));
                }
                match (index.is_name_unique(id), path.is_markdown()) {
                    (true, true) => path.stem().to_owned(),
                    (true, false) => path.file_name().to_owned(),
                    (false, true) => path.as_str().trim_end_matches(".md").to_owned(),
                    (false, false) => path.as_str().to_owned(),
                }
            })
            .collect();
        let tags = tags.into_iter().map(str::to_owned).collect();
        Self { notes, tags }
    }
}

/// Lookups on behalf of one note.
#[derive(Clone, Copy)]
pub struct Lookup<'a> {
    /// The vault.
    pub vault: &'a Vault,
    /// The vault folder.
    pub root: &'a Path,
    /// The note links are resolved from.
    pub note: &'a VaultPath,
    /// Lazily built autocomplete names.
    pub names: &'a OnceCell<Names>,
    /// The note's own text, for `![[#Heading]]` self-embeds.
    pub current_text: Option<&'a str>,
    /// Results of embedded `query` blocks.
    pub queries: &'a QueryBlocks,
    /// Which modules are on (slash commands, and the commands they offer).
    pub modules: &'a ModuleSettings,
    /// Plugins that draw code blocks (`None` where plugins do not draw, e.g. exports).
    pub plugins: Option<&'a RefCell<PluginManager>>,
}

impl Lookup<'_> {
    fn resolve(&self, target: &str) -> Option<&VaultPath> {
        let index = self.vault.index();
        index.path(index.resolve(split_target(target).0, self.note)?)
    }
}

impl CompletionSource for Lookup<'_> {
    fn complete(&self, kind: CompletionKind, query: &str, limit: usize) -> Vec<String> {
        let candidates = match kind {
            CompletionKind::Command => {
                if !self.modules.slash_commands.enabled {
                    return Vec::new();
                }
                let available = Command::ALL
                    .iter()
                    .filter(|command| !command.is_app_command() && self.modules.allows(**command));
                return rank(available, |command| command.name(), query, limit)
                    .into_iter()
                    .map(|(command, _)| command.name().to_owned())
                    .collect();
            }
            CompletionKind::Note => &self.names.get_or_init(|| Names::build(self.vault)).notes,
            CompletionKind::Tag => &self.names.get_or_init(|| Names::build(self.vault)).tags,
        };
        rank(candidates.iter(), |name| name.as_str(), query, limit)
            .into_iter()
            .map(|(name, _)| name.clone())
            .collect()
    }
}

impl EmbedResolver for Lookup<'_> {
    fn image_uri(&self, target: &str) -> Option<String> {
        self.resolve(target)
            .map(|path| file_uri(&path.to_fs_path(self.root)))
    }
}

impl ReadingResolver for Lookup<'_> {
    fn image_uri(&self, target: &str) -> Option<String> {
        EmbedResolver::image_uri(self, target)
    }

    fn note_text(&self, target: &str) -> Option<String> {
        if target.is_empty() {
            return self.current_text.map(str::to_owned);
        }
        self.vault.read_text(self.resolve(target)?).ok()
    }

    fn query(&self, ctx: &egui::Context, source: &str) -> QueryBlock {
        self.queries.get(ctx, source)
    }

    fn plugin_block(&self, language: &str, source: &str) -> Option<Arc<[Element]>> {
        let plugins = self.plugins?;
        // Checked with a shared borrow first, so blocks no plugin draws cost no more.
        if !plugins.borrow().draws_language(language) {
            return None;
        }
        plugins.borrow_mut().code_block(language, source)
    }
}

impl Resolver for Lookup<'_> {
    fn image(&self, target: &str) -> Option<Image> {
        let path = self.resolve(target)?;
        let (_, extension) = path.file_name().rsplit_once('.')?;
        Some(Image {
            format: ImageFormat::from_extension(extension)?,
            bytes: self.vault.fs().read(path).ok()?,
        })
    }

    fn note(&self, target: &str) -> Option<String> {
        let (name, subpath) = split_target(target);
        let text = if name.is_empty() {
            self.current_text?.to_owned()
        } else {
            self.vault.read_text(self.resolve(name)?).ok()?
        };
        if subpath.is_none() {
            return Some(text);
        }
        // A section is a run of consecutive blocks: cut its source out of the note.
        let document = parse_document(&text);
        let blocks = section(document.blocks(), subpath.as_ref());
        let start = blocks.first()?.span().start;
        let end = blocks.last()?.span().end;
        text.get(start..end).map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn completes_notes_and_tags_fuzzily() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Home.md"), "#project/active").unwrap();
        fs::write(folder.path().join("Other.md"), "[[Home]]").unwrap();
        fs::create_dir(folder.path().join("sub")).unwrap();
        fs::write(folder.path().join("sub/Other.md"), "").unwrap();
        let vault = Vault::open(folder.path(), None).unwrap();
        let note = VaultPath::new("Home.md").unwrap();
        let names = OnceCell::new();
        let modules = ModuleSettings::default();
        let mut slash = ModuleSettings::default();
        slash.slash_commands.enabled = true;
        let mut slash_without_daily = slash.clone();
        slash_without_daily.daily_notes.enabled = false;
        let service = crate::search::SearchService::start(folder.path(), None).unwrap();
        let queries = QueryBlocks::new(service.handle().clone());
        let lookup = Lookup {
            vault: &vault,
            root: folder.path(),
            note: &note,
            names: &names,
            current_text: Some("self"),
            queries: &queries,
            modules: &modules,
            plugins: None,
        };

        assert_eq!(lookup.complete(CompletionKind::Note, "hme", 8), ["Home"]);
        assert_eq!(
            lookup.complete(CompletionKind::Note, "oth", 8),
            ["Other", "sub/Other"]
        );
        assert_eq!(
            lookup.complete(CompletionKind::Tag, "pa", 8),
            ["project/active"]
        );
        assert_eq!(lookup.note_text("").as_deref(), Some("self"));
        assert_eq!(lookup.note_text("Other#x").as_deref(), Some("[[Home]]"));
        assert!(EmbedResolver::image_uri(&lookup, "missing.png").is_none());
        assert!(
            lookup
                .complete(CompletionKind::Command, "daily", 8)
                .is_empty()
        );

        let lookup = Lookup {
            modules: &slash,
            ..lookup
        };
        let daily = lookup.complete(CompletionKind::Command, "today daily", 8);
        assert_eq!(
            daily.first().map(String::as_str),
            Some("Open today's daily note")
        );
        let lookup = Lookup {
            modules: &slash_without_daily,
            ..lookup
        };
        assert!(
            !lookup
                .complete(CompletionKind::Command, "today daily", 8)
                .iter()
                .any(|name| name == "Open today's daily note")
        );
    }
}
