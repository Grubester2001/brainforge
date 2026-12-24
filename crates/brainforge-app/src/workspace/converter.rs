//! The format converter dialog: choose conversions, preview how many notes change,
//! and rewrite them. Each note's old text is kept as a file recovery snapshot.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use brainforge_core::{Vault, VaultPath};
use egui::{Context, Id, Modal, ScrollArea};
use rayon::prelude::*;

use super::Workspace;
use crate::modules::converter::{Conversions, Converted, LinkLookup, convert};

/// Most changed notes listed in the preview.
const PREVIEW_ROWS: usize = 200;

/// A note the converter would change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    path: VaultPath,
    old: String,
    new: Converted,
}

/// The open converter dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converter {
    conversions: Conversions,
    /// Changes found by "Preview" (cleared when a choice changes).
    preview: Option<Vec<Change>>,
    /// Notes rewritten by the last "Convert".
    converted: Option<usize>,
}

impl Default for Converter {
    fn default() -> Self {
        Self {
            conversions: Conversions {
                highlights: true,
                roam_tasks: true,
                roam_tags: true,
                markdown_links: true,
                zettelkasten: true,
            },
            preview: None,
            converted: None,
        }
    }
}

/// Link lookups for the notes of one vault, for links written in `source`.
struct VaultLinks<'a> {
    vault: &'a Vault,
    source: &'a VaultPath,
    /// Zettelkasten ID to the one note named `ID title` (`None`: several are).
    zettels: &'a HashMap<&'a str, Option<&'a VaultPath>>,
}

impl LinkLookup for VaultLinks<'_> {
    fn wikilink_target(&self, destination: &str) -> Option<String> {
        let index = self.vault.index();
        let path = index.path(index.resolve(destination, self.source)?)?;
        Some(self.vault.wikilink_path(path, self.source))
    }

    fn zettel_name(&self, id: &str) -> Option<String> {
        // A note named just the ID is what the link means already.
        if self.vault.index().resolve(id, self.source).is_some() {
            return None;
        }
        let path = (*self.zettels.get(id)?)?;
        Some(self.vault.wikilink_path(path, self.source))
    }
}

/// Every note named `<digits> <title>`, by its digits; an ID shared by several notes
/// maps to `None`, since a link to it cannot be told apart.
fn zettel_ids<'a>(notes: &[&'a VaultPath]) -> HashMap<&'a str, Option<&'a VaultPath>> {
    let mut ids = HashMap::new();
    for &path in notes {
        let Some((id, title)) = path.stem().split_once(' ') else {
            continue;
        };
        if title.trim().is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        match ids.entry(id) {
            Entry::Vacant(entry) => {
                entry.insert(Some(path));
            }
            Entry::Occupied(mut entry) => {
                entry.insert(None);
            }
        }
    }
    ids
}

/// The notes of `vault` that `conversions` would change, in path order.
fn plan(vault: &Vault, conversions: Conversions) -> Vec<Change> {
    let mut notes: Vec<&VaultPath> = vault
        .index()
        .files()
        .map(|(_, path)| path)
        .filter(|path| path.is_markdown())
        .collect();
    notes.sort_unstable();
    let zettels = zettel_ids(&notes);
    // `par_iter` spreads the notes over all cores; parsing dominates the cost, and
    // `collect` keeps the input order.
    notes
        .par_iter()
        .filter_map(|&path| {
            let old = vault.read_text(path).ok()?;
            let links = VaultLinks {
                vault,
                source: path,
                zettels: &zettels,
            };
            let new = convert(&old, conversions, &links)?;
            Some(Change {
                path: path.clone(),
                old,
                new,
            })
        })
        .collect()
}

impl Workspace {
    /// Open the format converter.
    pub(super) fn open_converter(&mut self) {
        self.converter = Some(Converter::default());
    }

    /// Rewrite the notes of `changes`, keeping each old text as a snapshot.
    ///
    /// # Returns
    ///
    /// How many notes were rewritten
    fn apply_conversion(&mut self, changes: &[Change]) -> usize {
        let mut written = 0;
        for change in changes {
            self.keep_snapshot(&change.path, &change.old);
            match self.vault.write_note(&change.path, &change.new.text) {
                Ok(_) => written += 1,
                Err(error) => {
                    self.error = Some(format!("Cannot convert {}: {error}", change.path));
                }
            }
        }
        for (path, doc) in &mut self.docs {
            doc.sync_from_disk(&self.vault, path);
        }
        self.invalidate(true);
        written
    }

    /// Draw the converter if open. "Preview" and "Convert" save open notes first, so
    /// the converter reads what the editor shows.
    pub(super) fn show_converter(&mut self, ctx: &Context) {
        let Some(mut converter) = self.converter.take() else {
            return;
        };
        let (mut preview, mut run, mut close) = (false, false, false);
        let modal = Modal::new(Id::unique("brainforge-format-converter")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading("Format converter");
            let choices = &mut converter.conversions;
            let mut changed = ui
                .checkbox(
                    &mut choices.highlights,
                    "Bear ::highlights:: and Roam ^^highlights^^",
                )
                .changed();
            changed |= ui
                .checkbox(
                    &mut choices.roam_tasks,
                    "Roam {{[[TODO]]}} and {{[[DONE]]}} tasks",
                )
                .changed();
            changed |= ui
                .checkbox(&mut choices.roam_tags, "Roam #[[multi word]] tags")
                .changed();
            changed |= ui
                .checkbox(&mut choices.markdown_links, "Markdown links to vault files")
                .changed();
            changed |= ui
                .checkbox(
                    &mut choices.zettelkasten,
                    "Zettelkasten [[ID]] links to [[ID Title]]",
                )
                .changed();
            if changed {
                converter.preview = None;
            }
            if let Some(changes) = &converter.preview {
                let total: usize = changes.iter().map(|change| change.new.changes).sum();
                ui.label(format!("{} notes, {total} changes", changes.len()));
                ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    for change in changes.iter().take(PREVIEW_ROWS) {
                        ui.label(format!("{} ({})", change.path, change.new.changes));
                    }
                });
            }
            if let Some(count) = converter.converted {
                ui.label(format!("Converted {count} notes"));
            }
            ui.horizontal(|ui| {
                preview = ui.button("Preview").clicked();
                run = ui
                    .add_enabled(converter.conversions.any(), egui::Button::new("Convert"))
                    .clicked();
                close = ui.button("Close").clicked();
            });
        });
        if preview || run {
            self.save_all(false);
            let changes = plan(&self.vault, converter.conversions);
            if run {
                converter.converted = Some(self.apply_conversion(&changes));
                converter.preview = None;
            } else {
                converter.preview = Some(changes);
                converter.converted = None;
            }
        }
        if !close && !modal.should_close() {
            self.converter = Some(converter);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zettel_ids_skip_shared_and_untitled_ids() {
        // Arrange
        let paths: Vec<VaultPath> = [
            "2020 Idea.md",
            "2021 A.md",
            "2021 B.md",
            "2022.md",
            "x y.md",
        ]
        .iter()
        .map(|name| VaultPath::new(name).expect("valid path"))
        .collect();
        let notes: Vec<&VaultPath> = paths.iter().collect();

        // Act
        let ids = zettel_ids(&notes);

        // Assert
        assert_eq!(ids.get("2020"), Some(&Some(&paths[0])));
        assert_eq!(ids.get("2021"), Some(&None));
        assert_eq!(ids.len(), 2);
    }
}
