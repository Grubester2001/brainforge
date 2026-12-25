//! Export the active note to PDF or HTML. The workspace asks for an export; the app
//! asks the user where to save it (a native dialog) and hands the path back.

use std::path::Path;

use anyhow::{Context as _, Result};
use brainforge_core::VaultPath;
use brainforge_export::html::to_html;
use brainforge_export::pdf::to_pdf;

use super::Workspace;
use super::lookup::Lookup;
use super::util::display_name;

/// A file type notes export to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// A PDF document.
    Pdf,
    /// A standalone HTML page.
    Html,
}

impl ExportFormat {
    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Html => "html",
        }
    }

    /// Title of the save dialog.
    pub fn title(self) -> &'static str {
        match self {
            Self::Pdf => "Export to PDF",
            Self::Html => "Export to HTML",
        }
    }
}

/// A note waiting for the user to choose where its export goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRequest {
    /// The file type.
    pub format: ExportFormat,
    path: VaultPath,
}

impl ExportRequest {
    /// The suggested file name: the note's name with the format's extension.
    pub fn file_name(&self) -> String {
        format!("{}.{}", display_name(&self.path), self.format.extension())
    }
}

impl Workspace {
    /// Ask to export the active note (the app then asks where to save it).
    pub(super) fn request_export(&mut self, format: ExportFormat) {
        if let Some(path) = self.active_path().filter(|path| path.is_markdown()) {
            self.export_request = Some(ExportRequest {
                format,
                path: path.clone(),
            });
        }
    }

    /// The export waiting for a destination, if any (taken, so it is asked once).
    pub fn take_export_request(&mut self) -> Option<ExportRequest> {
        self.export_request.take()
    }

    /// Export a note to `destination`; failures show in the error banner.
    ///
    /// # Arguments
    ///
    /// * `request` - From [`Workspace::take_export_request`]
    /// * `destination` - The file to write
    pub fn export(&mut self, request: &ExportRequest, destination: &Path) {
        if let Err(error) = self.write_export(request, destination) {
            self.error = Some(format!("Cannot export {}: {error:#}", request.path));
        }
    }

    fn write_export(&self, request: &ExportRequest, destination: &Path) -> Result<()> {
        // The editor's text, unsaved edits included; the file for notes not open.
        let text = match self.docs.get(&request.path) {
            Some(doc) => doc.buffer.text(),
            None => self.vault.read_text(&request.path)?,
        };
        let lookup = Lookup {
            vault: &self.vault,
            root: &self.root,
            note: &request.path,
            names: &self.names,
            current_text: Some(&text),
            queries: &self.queries,
            modules: &self.modules,
            plugins: None,
        };
        let title = display_name(&request.path);
        let bytes = match request.format {
            ExportFormat::Pdf => to_pdf(title, &text, &lookup)?,
            ExportFormat::Html => to_html(title, &text, &lookup).into_bytes(),
        };
        std::fs::write(destination, bytes)
            .with_context(|| format!("cannot write {}", destination.display()))
    }
}
