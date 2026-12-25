//! The crash handler, in its own test process because the panic hook is global.

use std::fs;

use brainforge_app::crash;
use brainforge_app::recovery::SnapshotStore;
use brainforge_core::VaultPath;
use ropey::Rope;

#[test]
fn a_panic_writes_a_report_and_saves_unsaved_notes() {
    // Arrange
    let folder = tempfile::tempdir().expect("a temporary folder");
    let reports = folder.path().join("reports");
    let store = SnapshotStore::new(folder.path().join("snapshots"));
    let note = VaultPath::new("Notes/Draft.md").expect("a valid path");
    crash::install(reports.clone());
    crash::track(
        Some(&store),
        vec![(note.clone(), Rope::from_str("unsaved words"))],
    );

    // Act: `catch_unwind` stops the panic, like `try`/`except` around a raise; the
    // hook has run by then.
    let result = std::panic::catch_unwind(|| panic!("something broke"));

    // Assert
    assert!(result.is_err());
    let report = crash::take_pending(&reports).expect("a pending report");
    let text = fs::read_to_string(report).expect("the report is readable");
    assert!(text.contains("Message: something broke"), "{text}");
    assert!(
        text.contains("Unsaved notes saved to file recovery: 1"),
        "{text}"
    );
    assert!(!text.contains("unsaved words"), "no note text in reports");
    let snapshots = store.list(&note).expect("snapshots are listed");
    assert_eq!(
        store.read(&snapshots[0]).expect("the snapshot is readable"),
        "unsaved words"
    );
    assert_eq!(crash::take_pending(&reports), None);
}
