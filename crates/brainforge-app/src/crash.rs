//! Crash handling: when BrainForge panics, a hook writes a crash report and saves every
//! unsaved note to file recovery; the next start tells the user where both went.
//!
//! The hook cannot reach the app's state (it runs on whichever thread panicked, maybe in
//! the middle of drawing), so the workspace hands over its unsaved notes with [`track`]
//! whenever they change. Ropes are shared, not copied, so that costs almost nothing.

use std::backtrace::Backtrace;
use std::fs;
use std::io;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

use brainforge_core::VaultPath;
use ropey::Rope;

use crate::recovery::SnapshotStore;

/// File in the reports folder naming the report the user has not been told about.
const PENDING_FILE: &str = "crash-pending";

/// Unsaved notes of the open vault and the snapshot store they go to on a crash.
#[derive(Debug)]
struct Unsaved {
    store: SnapshotStore,
    notes: Vec<(VaultPath, Rope)>,
}

/// What the hook saves. A `static` is one value for the whole process, like a module
/// global in Python; the `Mutex` makes it safe to reach from any thread.
static UNSAVED: Mutex<Option<Unsaved>> = Mutex::new(None);

/// Install the panic hook. It runs before the default hook, which still prints the
/// panic.
///
/// # Arguments
///
/// * `reports` - Folder for crash reports (created when needed)
pub fn install(reports: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let saved = save_unsaved();
        match write_report(&reports, &report(info, saved)) {
            Ok(path) => tracing::error!(report = %path.display(), "BrainForge crashed"),
            Err(error) => tracing::error!(%error, "BrainForge crashed; no report written"),
        }
        previous(info);
    }));
}

/// Hand over the notes to save if the app crashes, replacing the earlier ones.
///
/// # Arguments
///
/// * `store` - Where they are saved; `None` (no snapshot store) saves nothing
/// * `notes` - Each unsaved note's path and text
pub fn track(store: Option<&SnapshotStore>, notes: Vec<(VaultPath, Rope)>) {
    let unsaved = store.map(|store| Unsaved {
        store: store.clone(),
        notes,
    });
    // A panic elsewhere while the lock was held leaves it "poisoned"; the data is still
    // usable, so take it anyway.
    *UNSAVED.lock().unwrap_or_else(PoisonError::into_inner) = unsaved;
}

/// Save the tracked notes as snapshots; how many were saved.
fn save_unsaved() -> usize {
    let guard = match UNSAVED.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        // This thread panicked while holding the lock; waiting would hang forever.
        Err(TryLockError::WouldBlock) => return 0,
    };
    let Some(unsaved) = guard.as_ref() else {
        return 0;
    };
    let now = SystemTime::now();
    unsaved
        .notes
        .iter()
        .filter(|(path, text)| {
            unsaved
                .store
                .save(path, &text.to_string(), now)
                .is_ok_and(|saved| saved)
        })
        .count()
}

/// The text of a crash report. It holds no note text or paths.
fn report(info: &PanicHookInfo<'_>, saved: usize) -> String {
    let thread = std::thread::current();
    format!(
        "BrainForge {version} crashed\n\
         OS: {os} {arch}\n\
         Thread: {thread}\n\
         Message: {message}\n\
         Location: {location}\n\
         Unsaved notes saved to file recovery: {saved}\n\
         \n\
         Backtrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        thread = thread.name().unwrap_or("unnamed"),
        message = info.payload_as_str().unwrap_or("(no message)"),
        location = info
            .location()
            .map_or_else(|| "unknown".to_owned(), ToString::to_string),
        // `force_capture` ignores `RUST_BACKTRACE`: a report is only useful with it.
        backtrace = Backtrace::force_capture(),
    )
}

/// Write `text` as a new report in `folder` and mark it as not yet shown.
pub(crate) fn write_report(folder: &Path, text: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let name = format!("crash-{millis}.txt");
    let path = folder.join(&name);
    fs::write(&path, text)?;
    fs::write(folder.join(PENDING_FILE), name)?;
    Ok(path)
}

/// The report of a crash the user has not been told about, forgetting it.
///
/// # Arguments
///
/// * `folder` - The crash reports folder
///
/// # Returns
///
/// The report's path, if a crash happened since the last call and its report exists
pub fn take_pending(folder: &Path) -> Option<PathBuf> {
    let marker = folder.join(PENDING_FILE);
    let name = fs::read_to_string(&marker).ok()?;
    if let Err(error) = fs::remove_file(&marker) {
        tracing::warn!(%error, "cannot clear the crash marker");
    }
    // Only a bare file name is accepted, so the marker cannot point elsewhere.
    let path = folder.join(Path::new(name.trim()).file_name()?);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_pending_once() {
        let folder = tempfile::tempdir().unwrap();

        let path = write_report(folder.path(), "boom").unwrap();

        assert_eq!(take_pending(folder.path()), Some(path.clone()));
        assert_eq!(take_pending(folder.path()), None);
        assert_eq!(fs::read_to_string(path).unwrap(), "boom");
    }

    #[test]
    fn a_marker_cannot_point_outside_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let reports = folder.path().join("reports");
        fs::create_dir_all(&reports).unwrap();
        fs::write(folder.path().join("secret.txt"), "x").unwrap();

        fs::write(reports.join(PENDING_FILE), "../secret.txt").unwrap();

        assert_eq!(take_pending(&reports), None);
    }
}
