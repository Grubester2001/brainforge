//! The tab of a `.base` file: its views as tables of files, a view switcher, column
//! sorting by clicking a header, and editing the base's YAML in place.

use anyhow::Result;
use brainforge_core::{Vault, VaultPath};
use egui::{Align, Button, Layout, RichText, ScrollArea, TextEdit, Ui};
use egui_extras::{Column, TableBuilder};

use super::util::{unique_path, write_vault_file};
use super::{OpenIn, Workspace};
use crate::bases::{Base, NEW_BASE, Row, ordered, today};

/// Height of one table row, in points.
const ROW_HEIGHT: f32 = 22.0;
/// Starting width of a column, in points.
const COLUMN_WIDTH: f32 = 180.0;

/// What a click in a base tab asks the workspace to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseAction {
    /// Open a row's file (in a new tab with Ctrl).
    Open(VaultPath, OpenIn),
    /// Write the edited YAML to the `.base` file.
    Save(String),
}

/// A header sort chosen by clicking: column and direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeaderSort {
    column: usize,
    descending: bool,
}

/// The state of a base tab.
#[derive(Debug)]
pub struct BaseView {
    /// The parsed file, or why it cannot be used.
    base: Result<Base, String>,
    /// The file's text as last read or saved.
    source: String,
    view: usize,
    sort: Option<HeaderSort>,
    rows: Vec<Row>,
    /// Row indices in display order (the header sort applied).
    order: Vec<usize>,
    /// Vault generation the rows were computed at (`None`: not yet).
    generation: Option<u64>,
    /// The YAML being edited, while editing.
    editing: Option<String>,
}

impl BaseView {
    /// A view of the base file holding `source`.
    pub fn new(source: String) -> Self {
        Self {
            base: Base::parse(&source).map_err(|error| error.to_string()),
            source,
            view: 0,
            sort: None,
            rows: Vec::new(),
            order: Vec::new(),
            generation: None,
            editing: None,
        }
    }

    /// Replace the file's text (after a save or a change on disk).
    fn reload(&mut self, source: String) {
        if source != self.source {
            let view = self.view;
            *self = Self::new(source);
            self.view = view;
        }
    }

    /// Recompute the rows if the vault changed since they were computed.
    fn refresh(&mut self, vault: &Vault, path: &VaultPath, generation: u64) {
        if self.generation == Some(generation) {
            return;
        }
        // The file itself may have changed on disk; edits in progress are kept.
        if self.editing.is_none()
            && let Ok(source) = vault.read_text(path)
        {
            self.reload(source);
        }
        self.generation = Some(generation);
        self.rows = match &self.base {
            Ok(base) => base.rows(self.view, vault, &today()),
            Err(_) => Vec::new(),
        };
        self.apply_sort();
    }

    /// Put the rows in header-sort order (or the view's own order).
    fn apply_sort(&mut self) {
        self.order = (0..self.rows.len()).collect();
        if let Some(HeaderSort { column, descending }) = self.sort {
            let rows = &self.rows;
            // A stable sort: rows that tie keep the view's order.
            self.order.sort_by(|&left, &right| {
                match (rows[left].cells.get(column), rows[right].cells.get(column)) {
                    (Some(left), Some(right)) => ordered(left, right, descending),
                    _ => std::cmp::Ordering::Equal,
                }
            });
        }
    }

    /// Show view `view` (an index into the base's views).
    fn select_view(&mut self, view: usize) {
        self.view = view;
        self.sort = None;
        self.generation = None;
    }

    /// Click on column `column`'s header: ascending, then descending, then unsorted.
    fn click_header(&mut self, column: usize) {
        self.sort = match self.sort {
            Some(HeaderSort {
                column: sorted,
                descending: false,
            }) if sorted == column => Some(HeaderSort {
                column,
                descending: true,
            }),
            Some(HeaderSort { column: sorted, .. }) if sorted == column => None,
            _ => Some(HeaderSort {
                column,
                descending: false,
            }),
        };
        self.apply_sort();
    }

    /// Draw the tab.
    ///
    /// # Arguments
    ///
    /// * `ui` - Where to draw
    /// * `vault` - Files and metadata for the rows
    /// * `path` - The `.base` file
    /// * `generation` - The vault's change counter; rows are recomputed when it moves
    /// * `tab_id` - Keeps each tab's table state apart
    ///
    /// # Returns
    ///
    /// What the user asked for, if anything
    pub fn show(
        &mut self,
        ui: &mut Ui,
        vault: &Vault,
        path: &VaultPath,
        generation: u64,
        tab_id: u64,
    ) -> Option<BaseAction> {
        self.refresh(vault, path, generation);
        if self.editing.is_some() {
            return self.show_editor(ui);
        }
        let mut action = None;
        let mut chosen_view = None;
        ui.horizontal(|ui| {
            if let Ok(base) = &self.base
                && base.views().len() > 1
            {
                for (index, view) in base.views().iter().enumerate() {
                    if ui
                        .selectable_label(index == self.view, &view.name)
                        .clicked()
                    {
                        chosen_view = Some(index);
                    }
                }
                ui.separator();
            }
            ui.weak(format!("{} results", self.rows.len()));
            if ui.button("Edit").clicked() {
                self.editing = Some(self.source.clone());
            }
        });
        if let Some(view) = chosen_view {
            self.select_view(view);
            return None;
        }
        let base = match &self.base {
            Ok(base) => base,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
        };
        let view = base.views().get(self.view)?;
        let mut clicked_header = None;
        let column_count = view.columns.len();
        let mut table = TableBuilder::new(ui)
            .id_salt(("brainforge-base", tab_id))
            .striped(true)
            .resizable(true)
            .auto_shrink(false)
            .cell_layout(Layout::left_to_right(Align::Center));
        for index in 0..column_count {
            table = table.column(if index + 1 == column_count {
                Column::remainder().at_least(60.0).clip(true)
            } else {
                Column::initial(COLUMN_WIDTH).at_least(40.0).clip(true)
            });
        }
        table
            .header(ROW_HEIGHT, |mut header| {
                for (index, column) in view.columns.iter().enumerate() {
                    header.col(|ui| {
                        let arrow = match self.sort {
                            Some(sort) if sort.column == index && sort.descending => " v",
                            Some(sort) if sort.column == index => " ^",
                            _ => "",
                        };
                        let title =
                            RichText::new(format!("{}{arrow}", base.label(column))).strong();
                        if ui.add(Button::new(title).frame(false)).clicked() {
                            clicked_header = Some(index);
                        }
                    });
                }
            })
            // `rows` lays out only the rows in view, so large tables stay fast.
            .body(|body| {
                body.rows(ROW_HEIGHT, self.order.len(), |mut table_row| {
                    let Some(row) = self.order.get(table_row.index()).map(|&at| &self.rows[at])
                    else {
                        return;
                    };
                    for (index, cell) in row.cells.iter().enumerate() {
                        table_row.col(|ui| {
                            let text = cell.to_string();
                            if index > 0 {
                                ui.label(text);
                                return;
                            }
                            let text = if text.is_empty() {
                                row.path.as_str().to_owned()
                            } else {
                                text
                            };
                            let link = ui.link(text);
                            if link.clicked() {
                                let how = if ui.input(|input| input.modifiers.command) {
                                    OpenIn::NewTab
                                } else {
                                    OpenIn::Current
                                };
                                action = Some(BaseAction::Open(row.path.clone(), how));
                            }
                        });
                    }
                });
            });
        if let Some(column) = clicked_header {
            self.click_header(column);
        }
        action
    }

    /// Draw the YAML editor with Save and Cancel.
    fn show_editor(&mut self, ui: &mut Ui) -> Option<BaseAction> {
        let Some(text) = &mut self.editing else {
            return None;
        };
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            save = ui.button("Save").clicked();
            cancel = ui.button("Cancel").clicked();
        });
        if let Err(error) = Base::parse(text) {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                TextEdit::multiline(text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(20),
            );
        });
        if cancel {
            self.editing = None;
            return None;
        }
        if save {
            let text = self.editing.take()?;
            self.reload(text.clone());
            self.generation = None;
            return Some(BaseAction::Save(text));
        }
        None
    }
}

impl Workspace {
    /// Create `Untitled.base` (numbered if taken) listing every note, and open it.
    pub(super) fn create_base(&mut self, ctx: &egui::Context) {
        let created = unique_path(&self.vault, "", "Untitled", "base").and_then(|path| {
            self.vault.create_file(&path, NEW_BASE.as_bytes())?;
            Ok(path)
        });
        match created {
            Ok(path) => {
                self.invalidate(true);
                self.open_file(ctx, &path, OpenIn::Current);
            }
            Err(error) => self.error = Some(format!("Cannot create a base: {error:#}")),
        }
    }

    /// Write a base's edited YAML.
    pub(super) fn save_base(&mut self, path: &VaultPath, text: &str) {
        let written: Result<()> = write_vault_file(&self.vault, path, text.as_bytes());
        match written {
            Ok(()) => self.invalidate(false),
            Err(error) => self.error = Some(format!("Cannot save {path}: {error:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_clicks_cycle_through_sort_directions() {
        // Arrange
        let mut view = BaseView::new(String::new());

        // Act
        view.click_header(1);
        let ascending = view.sort;
        view.click_header(1);
        let descending = view.sort;
        view.click_header(1);
        let cleared = view.sort;
        view.click_header(0);

        // Assert
        assert_eq!(
            ascending.map(|sort| (sort.column, sort.descending)),
            Some((1, false))
        );
        assert_eq!(
            descending.map(|sort| (sort.column, sort.descending)),
            Some((1, true))
        );
        assert_eq!(cleared, None);
        assert_eq!(view.sort.map(|sort| sort.column), Some(0));
    }

    #[test]
    fn invalid_bases_keep_their_error() {
        let view = BaseView::new("views: 3".to_owned());
        assert!(view.base.is_err());
    }
}
