//! File recovery: snapshots of notes kept outside the vault, so text lost to an edit
//! (or to another program) can be brought back.
//!
//! Each note has a folder named after a hash of its vault path, holding one
//! `<milliseconds since 1970>.md` file per snapshot. The store lives beside the metadata
//! cache, never in the vault, so sync tools do not copy it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use brainforge_core::VaultPath;

/// Extension of snapshot files.
const SNAPSHOT_EXTENSION: &str = "md";

/// One saved version of a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// When it was taken.
    pub time: SystemTime,
    file: PathBuf,
}

/// Snapshots of every note of one vault.
#[derive(Debug, Clone)]
pub struct SnapshotStore {
    folder: PathBuf,
}

/// FNV-1a: a tiny hash that, unlike `std`'s `DefaultHasher`, is the same in every Rust
/// version, so folder names stay valid across upgrades.
fn stable_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Milliseconds since 1970 (0 for clocks set before it).
fn millis(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

impl SnapshotStore {
    /// A store in `folder` (created when the first snapshot is saved).
    ///
    /// # Arguments
    ///
    /// * `folder` - Where snapshots are kept, outside the vault
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// The folder holding the snapshots of `path`.
    fn note_folder(&self, path: &VaultPath) -> PathBuf {
        self.folder
            .join(format!("{:016x}", stable_hash(path.as_str())))
    }

    /// Save `text` as a snapshot of `path` taken at `time`, unless it equals the latest
    /// snapshot.
    ///
    /// # Arguments
    ///
    /// * `path` - The note
    /// * `text` - Its text
    /// * `time` - When the snapshot is taken
    ///
    /// # Returns
    ///
    /// True if a snapshot was written
    ///
    /// # Errors
    ///
    /// Returns an error if the store cannot be read or written.
    pub fn save(&self, path: &VaultPath, text: &str, time: SystemTime) -> io::Result<bool> {
        if let Some(latest) = self.list(path)?.first()
            && self.read(latest)? == text
        {
            return Ok(false);
        }
        let folder = self.note_folder(path);
        fs::create_dir_all(&folder)?;
        let file = folder.join(format!("{}.{SNAPSHOT_EXTENSION}", millis(time)));
        fs::write(file, text)?;
        Ok(true)
    }

    /// Snapshots of `path`, newest first.
    ///
    /// # Arguments
    ///
    /// * `path` - The note
    ///
    /// # Errors
    ///
    /// Returns an error if the note's snapshot folder exists but cannot be read.
    pub fn list(&self, path: &VaultPath) -> io::Result<Vec<Snapshot>> {
        let mut snapshots = snapshots_in(&self.note_folder(path))?;
        snapshots.sort_unstable_by_key(|snapshot| std::cmp::Reverse(snapshot.time));
        Ok(snapshots)
    }

    /// The text of a snapshot.
    ///
    /// # Arguments
    ///
    /// * `snapshot` - One of [`SnapshotStore::list`]'s snapshots
    ///
    /// # Errors
    ///
    /// Returns an error if the snapshot file cannot be read.
    pub fn read(&self, snapshot: &Snapshot) -> io::Result<String> {
        fs::read_to_string(&snapshot.file)
    }

    /// Delete snapshots taken before `cutoff`, and note folders left empty.
    ///
    /// # Arguments
    ///
    /// * `cutoff` - Snapshots older than this go
    ///
    /// # Returns
    ///
    /// How many snapshots were deleted
    ///
    /// # Errors
    ///
    /// Returns an error if the store cannot be read or a file cannot be deleted.
    pub fn prune(&self, cutoff: SystemTime) -> io::Result<usize> {
        let folders = match fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut deleted = 0;
        for folder in folders {
            let folder = folder?.path();
            let snapshots = snapshots_in(&folder)?;
            for snapshot in snapshots.iter().filter(|snapshot| snapshot.time < cutoff) {
                fs::remove_file(&snapshot.file)?;
                deleted += 1;
            }
            if !snapshots.is_empty() && snapshots.iter().all(|snapshot| snapshot.time < cutoff) {
                // Ignore failure: another file (not a snapshot) may still be there.
                let _ = fs::remove_dir(&folder);
            }
        }
        Ok(deleted)
    }
}

/// The snapshot files in one note folder, in no order ([] if it does not exist).
fn snapshots_in(folder: &Path) -> io::Result<Vec<Snapshot>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut snapshots = Vec::new();
    for entry in entries {
        let file = entry?.path();
        let stamp = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| {
                file.extension()
                    .is_some_and(|ext| ext == SNAPSHOT_EXTENSION)
            })
            .and_then(|stem| stem.parse::<u64>().ok());
        if let Some(stamp) = stamp {
            snapshots.push(Snapshot {
                time: UNIX_EPOCH + Duration::from_millis(stamp),
                file,
            });
        }
    }
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn snapshots_are_listed_newest_first_and_skip_repeats() {
        // Arrange
        let folder = tempfile::tempdir().expect("temp dir");
        let store = SnapshotStore::new(folder.path());
        let note = VaultPath::new("Notes/A.md").expect("valid path");
        let other = VaultPath::new("B.md").expect("valid path");

        // Act
        let written = [
            store.save(&note, "one", at(10)).expect("save"),
            store.save(&note, "two", at(20)).expect("save"),
            store.save(&note, "two", at(30)).expect("save"),
            store.save(&other, "other", at(40)).expect("save"),
        ];
        let listed = store.list(&note).expect("list");

        // Assert
        assert_eq!(written, [true, true, false, true]);
        let times: Vec<SystemTime> = listed.iter().map(|snapshot| snapshot.time).collect();
        assert_eq!(times, [at(20), at(10)]);
        assert_eq!(store.read(&listed[0]).expect("read"), "two");
    }

    #[test]
    fn pruning_deletes_old_snapshots_and_empty_folders() {
        // Arrange
        let folder = tempfile::tempdir().expect("temp dir");
        let store = SnapshotStore::new(folder.path());
        let old = VaultPath::new("Old.md").expect("valid path");
        let mixed = VaultPath::new("Mixed.md").expect("valid path");
        store.save(&old, "gone", at(10)).expect("save");
        store.save(&mixed, "gone", at(10)).expect("save");
        store.save(&mixed, "kept", at(100)).expect("save");

        // Act
        let deleted = store.prune(at(50)).expect("prune");

        // Assert
        assert_eq!(deleted, 2);
        assert!(store.list(&old).expect("list").is_empty());
        assert!(!store.note_folder(&old).exists());
        assert_eq!(store.list(&mixed).expect("list").len(), 1);
        assert_eq!(
            SnapshotStore::new(folder.path().join("none"))
                .prune(at(50))
                .ok(),
            Some(0)
        );
    }

    #[test]
    fn folder_names_do_not_change_between_versions() {
        assert_eq!(stable_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(stable_hash("a"), 0xaf63_dc4c_8601_ec8c);
    }
}
