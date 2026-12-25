//! File recovery in the workspace: a snapshot of a note's file before a save replaces
//! it (at most one per interval), and a dialog to view and restore snapshots.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use brainforge_core::VaultPath;
use chrono::{DateTime, Local};
use egui::{Align, Context, Id, Label, Layout, Modal, RichText, ScrollArea, vec2};

use super::Workspace;
use super::util::display_name;
use crate::modules::FileRecovery;
use crate::recovery::{Snapshot, SnapshotStore};

/// Seconds in a day.
const DAY: u64 = 86_400;
/// Height of the snapshot list and preview.
const PANE_HEIGHT: f32 = 420.0;

/// The vault's snapshot store and when each note was last snapshotted this session.
#[derive(Debug)]
pub struct Recovery {
    store: SnapshotStore,
    last: HashMap<VaultPath, Instant>,
}

impl Recovery {
    /// Snapshots kept in `folder`; with `settings` on, old ones are deleted in the
    /// background.
    pub fn open(folder: &Path, settings: &FileRecovery) -> Self {
        let store = SnapshotStore::new(folder);
        if settings.enabled {
            let pruner = store.clone();
            let keep = Duration::from_secs(u64::from(settings.keep_days) * DAY);
            // A plain thread: pruning is disk-bound and must not hold up opening.
            std::thread::spawn(move || {
                let cutoff = SystemTime::now()
                    .checked_sub(keep)
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                if let Err(error) = pruner.prune(cutoff) {
                    tracing::warn!(%error, "cannot prune old snapshots");
                }
            });
        }
        Self {
            store,
            last: HashMap::new(),
        }
    }

    /// The vault's snapshot store.
    pub fn store(&self) -> &SnapshotStore {
        &self.store
    }
}

/// The open snapshot dialog of one note.
#[derive(Debug, Clone)]
pub struct History {
    path: VaultPath,
    snapshots: Vec<Snapshot>,
    selected: usize,
    /// Text of the selected snapshot.
    preview: String,
}

/// A snapshot time as local date and time.
fn local_time(time: SystemTime) -> String {
    DateTime::<Local>::from(time)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

impl Workspace {
    /// Snapshot the file `path` before it is saved over, unless it was snapshotted
    /// within the module's interval.
    pub(super) fn snapshot_before_save(&mut self, path: &VaultPath) {
        let settings = self.modules.file_recovery;
        let Some(recovery) = self.recovery.as_ref().filter(|_| settings.enabled) else {
            return;
        };
        let interval = Duration::from_secs(u64::from(settings.interval_minutes) * 60);
        let recent = recovery
            .last
            .get(path)
            .is_some_and(|taken| taken.elapsed() < interval);
        if recent {
            return;
        }
        // A new note has no file yet: nothing to lose.
        if let Ok(text) = self.vault.read_text(path) {
            self.keep_snapshot(path, &text);
        }
    }

    /// Snapshot `text` as the current state of `path` now, whatever the interval (when
    /// file recovery is on).
    pub(super) fn keep_snapshot(&mut self, path: &VaultPath, text: &str) {
        let Some(recovery) = self
            .recovery
            .as_mut()
            .filter(|_| self.modules.file_recovery.enabled)
        else {
            return;
        };
        match recovery.store.save(path, text, SystemTime::now()) {
            Ok(_) => {
                recovery.last.insert(path.clone(), Instant::now());
            }
            Err(error) => tracing::warn!(%error, "cannot save a snapshot"),
        }
    }

    /// Open the snapshot dialog for the active note.
    pub(super) fn open_history(&mut self) {
        let Some(path) = self
            .active_path()
            .filter(|path| path.is_markdown())
            .cloned()
        else {
            return;
        };
        let Some(recovery) = &self.recovery else {
            self.error = Some("File recovery needs a cache folder".to_owned());
            return;
        };
        let listed = recovery.store.list(&path).and_then(|snapshots| {
            let preview = match snapshots.first() {
                Some(first) => recovery.store.read(first)?,
                None => String::new(),
            };
            Ok((snapshots, preview))
        });
        match listed {
            Ok((snapshots, _)) if snapshots.is_empty() => {
                self.error = Some(format!("No snapshots of {}", display_name(&path)));
            }
            Ok((snapshots, preview)) => {
                self.history = Some(History {
                    path,
                    snapshots,
                    selected: 0,
                    preview,
                });
            }
            Err(error) => self.error = Some(format!("Cannot read snapshots: {error}")),
        }
    }

    /// Draw the snapshot dialog if open; "Restore" puts the snapshot's text in the
    /// note's editor as one undoable edit.
    pub(super) fn show_history(&mut self, ctx: &Context) {
        let Some(mut history) = self.history.take() else {
            return;
        };
        let (mut chosen, mut restore, mut close) = (None, false, false);
        let modal = Modal::new(Id::unique("brainforge-file-recovery")).show(ctx, |ui| {
            ui.set_width(760.0);
            ui.heading(format!("Snapshots of {}", display_name(&history.path)));
            // A fixed-size region: the separator and panes stretch to the available
            // height, which in a modal would otherwise grow from frame to frame.
            let size = vec2(ui.available_width(), PANE_HEIGHT);
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Min), |ui| {
                ScrollArea::vertical()
                    .id_salt("brainforge-snapshot-list")
                    .max_height(PANE_HEIGHT)
                    .show(ui, |ui| {
                        ui.set_width(170.0);
                        for (index, snapshot) in history.snapshots.iter().enumerate() {
                            let label = local_time(snapshot.time);
                            if ui
                                .selectable_label(index == history.selected, label)
                                .clicked()
                            {
                                chosen = Some(index);
                            }
                        }
                    });
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("brainforge-snapshot-text")
                    .max_height(PANE_HEIGHT)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(&history.preview).monospace()).wrap());
                    });
            });
            ui.horizontal(|ui| {
                restore = ui.button("Restore").clicked();
                close = ui.button("Close").clicked();
            });
        });
        if let Some(index) = chosen
            && let Some(snapshot) = history.snapshots.get(index)
        {
            match self
                .recovery
                .as_ref()
                .map(|recovery| recovery.store.read(snapshot))
            {
                Some(Ok(text)) => {
                    history.selected = index;
                    history.preview = text;
                }
                Some(Err(error)) => self.error = Some(format!("Cannot read snapshot: {error}")),
                None => {}
            }
        }
        if restore {
            match self.docs.get_mut(&history.path) {
                Some(doc) => {
                    doc.buffer.replace_all(&history.preview);
                    doc.touch();
                }
                None => self.error = Some(format!("{} is not open", history.path)),
            }
            return;
        }
        if !close && !modal.should_close() {
            self.history = Some(history);
        }
    }
}
