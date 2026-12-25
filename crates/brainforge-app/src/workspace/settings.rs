//! The vault's "Files and links" settings page: where attachments go, how new links
//! are written, and which folders are left out of the vault.
//!
//! These belong to the vault and are saved in `.brainforge/settings.toml`.

use brainforge_core::{AttachmentFolder, LinkFormat, VaultPath, VaultSettings};
use egui::{ComboBox, TextEdit, Ui};

use super::Workspace;

/// Text being typed into the page's fields; applied when a field loses focus.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilesDraft {
    /// Folder name of a subfolder or fixed attachment folder.
    attachment_name: String,
    /// Excluded folders, one per line.
    excluded: String,
}

impl FilesDraft {
    fn of(settings: &VaultSettings) -> Self {
        let attachment_name = match settings.attachment_folder() {
            AttachmentFolder::SubfolderOfNote(name) => name.clone(),
            AttachmentFolder::Folder(folder) => folder.to_string(),
            AttachmentFolder::VaultRoot | AttachmentFolder::SameAsNote => String::new(),
        };
        let excluded = settings
            .excluded_folders()
            .iter()
            .map(VaultPath::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            attachment_name,
            excluded,
        }
    }
}

/// The kinds of attachment folder, in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachmentKind {
    VaultRoot,
    SameAsNote,
    SubfolderOfNote,
    Folder,
}

impl AttachmentKind {
    const ALL: [Self; 4] = [
        Self::VaultRoot,
        Self::SameAsNote,
        Self::SubfolderOfNote,
        Self::Folder,
    ];

    fn of(folder: &AttachmentFolder) -> Self {
        match folder {
            AttachmentFolder::VaultRoot => Self::VaultRoot,
            AttachmentFolder::SameAsNote => Self::SameAsNote,
            AttachmentFolder::SubfolderOfNote(_) => Self::SubfolderOfNote,
            AttachmentFolder::Folder(_) => Self::Folder,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::VaultRoot => "Vault folder",
            Self::SameAsNote => "Same folder as the note",
            Self::SubfolderOfNote => "In a subfolder of the note's folder",
            Self::Folder => "In the folder below",
        }
    }

    /// The setting for this kind with folder `name` (where the kind has one).
    fn folder(self, name: &str) -> AttachmentFolder {
        let name = name.trim().trim_matches('/');
        match self {
            Self::VaultRoot => AttachmentFolder::VaultRoot,
            Self::SameAsNote => AttachmentFolder::SameAsNote,
            Self::SubfolderOfNote if name.is_empty() => AttachmentFolder::SameAsNote,
            Self::SubfolderOfNote => AttachmentFolder::SubfolderOfNote(name.to_owned()),
            Self::Folder => {
                VaultPath::new(name).map_or(AttachmentFolder::VaultRoot, AttachmentFolder::Folder)
            }
        }
    }
}

/// The name of a link format in the settings page.
fn link_format_label(format: LinkFormat) -> &'static str {
    match format {
        LinkFormat::Shortest => "Shortest path when possible",
        LinkFormat::Relative => "Relative path to the note",
        LinkFormat::Absolute => "Absolute path in the vault",
    }
}

/// Excluded folders typed one per line; blank and invalid lines are skipped.
fn excluded_folders(text: &str) -> Vec<VaultPath> {
    text.lines()
        .map(|line| line.trim().trim_matches('/'))
        .filter(|line| !line.is_empty())
        .filter_map(|line| VaultPath::new(line).ok())
        .collect()
}

impl Workspace {
    /// Draw the vault's "Files and links" settings; changes are saved at once.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw (the settings window)
    pub fn files_settings_ui(&mut self, ui: &mut Ui) {
        let current = self.vault.settings().clone();
        let mut draft = self
            .files_draft
            .take()
            .unwrap_or_else(|| FilesDraft::of(&current));
        let mut changed = current.clone();

        let heading = ui.strong("Default location for new attachments");
        let kind = AttachmentKind::of(current.attachment_folder());
        let mut chosen = kind;
        ComboBox::from_id_salt("brainforge-attachment-folder")
            .selected_text(kind.label())
            .show_ui(ui, |ui| {
                for option in AttachmentKind::ALL {
                    ui.selectable_value(&mut chosen, option, option.label());
                }
            })
            .response
            .labelled_by(heading.id);
        if matches!(
            chosen,
            AttachmentKind::SubfolderOfNote | AttachmentKind::Folder
        ) {
            let field = ui.add(
                TextEdit::singleline(&mut draft.attachment_name)
                    .hint_text("Folder name, e.g. attachments"),
            );
            if chosen != kind || field.lost_focus() {
                changed.set_attachment_folder(chosen.folder(&draft.attachment_name));
            }
        } else if chosen != kind {
            changed.set_attachment_folder(chosen.folder(""));
        }

        ui.add_space(8.0);
        ui.strong("New link format");
        let mut format = current.link_format();
        for option in [
            LinkFormat::Shortest,
            LinkFormat::Relative,
            LinkFormat::Absolute,
        ] {
            ui.radio_value(&mut format, option, link_format_label(option));
        }
        changed.set_link_format(format);
        let mut wikilinks = !current.use_markdown_links();
        ui.checkbox(&mut wikilinks, "Use [[Wikilinks]]")
            .on_hover_text("Off: new links are written as [text](path.md)");
        changed.set_use_markdown_links(!wikilinks);

        ui.add_space(8.0);
        let excluded_heading = ui.strong("Excluded folders");
        ui.weak("One folder per line. Their files stay out of search, the graph and links.");
        let field = ui
            .add(
                TextEdit::multiline(&mut draft.excluded)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(excluded_heading.id);
        if field.lost_focus() {
            changed.set_excluded_folders(excluded_folders(&draft.excluded));
        }

        if changed != current {
            match self.vault.set_settings(changed) {
                Ok(()) => {
                    self.invalidate(true);
                    self.plugins
                        .get_mut()
                        .set_access(super::plugin_access(&self.vault, &self.root));
                    draft = FilesDraft::of(self.vault.settings());
                }
                Err(error) => self.error = Some(format!("Cannot save vault settings: {error}")),
            }
        }
        self.files_draft = Some(draft);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_kinds_build_their_settings() {
        assert_eq!(
            AttachmentKind::SubfolderOfNote.folder(" /assets/ "),
            AttachmentFolder::SubfolderOfNote("assets".to_owned())
        );
        assert_eq!(
            AttachmentKind::SubfolderOfNote.folder(""),
            AttachmentFolder::SameAsNote
        );
        assert_eq!(
            AttachmentKind::Folder.folder("Files/Images"),
            AttachmentFolder::Folder(VaultPath::new("Files/Images").expect("valid path"))
        );
        assert!(
            AttachmentKind::ALL
                .iter()
                .all(|kind| AttachmentKind::of(&kind.folder("x")) == *kind
                    || *kind == AttachmentKind::VaultRoot)
        );
    }

    #[test]
    fn excluded_folders_skip_blank_lines() {
        let folders = excluded_folders("Archive\n\n /Private/ \n");
        let names: Vec<&str> = folders.iter().map(VaultPath::as_str).collect();
        assert_eq!(names, ["Archive", "Private"]);
    }
}
