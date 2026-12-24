//! Base tabs: tables of notes from `.base` files, sorting, opening rows, live updates,
//! and the module switch.

use egui::accesskit::Role;

use super::*;
use crate::modules::Module;

const BOOKS: &str = "filters: file.hasTag(\"book\")\nviews:\n  - name: Books\n    order: \
                     [file.basename, author]\n    sort:\n      - property: author\n";

/// The fixture vault plus two books and `Books.base`.
fn library() -> Fixture {
    let fixture = fixture();
    let folder = fixture.vault.path();
    fs::write(folder.join("Dune.md"), "---\nauthor: Herbert\n---\n#book\n").unwrap();
    fs::write(folder.join("Emma.md"), "---\nauthor: Austen\n---\n#book\n").unwrap();
    fs::write(folder.join("Books.base"), BOOKS).unwrap();
    fixture
}

/// Top edge of the table link labelled `label` (the file list has the name too).
fn top(harness: &Harness<'_, Workspace>, label: &str) -> f32 {
    harness
        .get_by_role_and_label(Role::Link, label)
        .rect()
        .top()
}

#[test]
fn base_tabs_list_sort_and_open_notes() {
    // Arrange
    let fixture = library();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Books.base");

    // Act
    let by_author = top(&harness, "Emma") < top(&harness, "Dune");
    harness.get_by_label("file.basename").click();
    harness.run();
    let by_name = top(&harness, "Dune") < top(&harness, "Emma");
    let author_shown = harness.query_by_label("Herbert").is_some();
    harness.get_by_role_and_label(Role::Link, "Dune").click();
    harness.run();

    // Assert
    assert!(by_author, "the view sorts by author");
    assert!(by_name, "a header click sorts by that column");
    assert!(author_shown);
    assert_eq!(harness.state().active_path().unwrap().as_str(), "Dune.md");
}

#[test]
fn base_tabs_follow_vault_and_file_changes() {
    // Arrange
    let fixture = library();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Books.base");
    harness.get_by_label("2 results");

    // Act
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .vault
        .create_note(&path("Ulysses.md"), "#book")
        .unwrap();
    harness.state_mut().invalidate(true);
    harness.run();
    let after_note = harness.query_by_label("3 results").is_some();
    fs::write(
        fixture.vault.path().join("Books.base"),
        BOOKS.replace("book", "nothing"),
    )
    .unwrap();
    harness.state_mut().invalidate(false);
    ctx.request_repaint();
    harness.run();

    // Assert
    assert!(after_note);
    harness.get_by_label("0 results");
}

#[test]
fn new_base_command_creates_and_opens_a_base() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());

    // Act
    run(&mut harness, Command::NewBase);

    // Assert
    assert_eq!(read(&fixture, "Untitled.base"), crate::bases::NEW_BASE);
    assert_eq!(
        harness.state().active_path().unwrap().as_str(),
        "Untitled.base"
    );
    harness.get_by_role_and_label(Role::Link, "Home.md");
    harness.get_by_role_and_label(Role::Link, "Other.md");
}

#[test]
fn disabled_bases_open_as_plain_files() {
    // Arrange
    let fixture = library();
    let mut harness = harness(&fixture, FakeClipboard::default());
    harness
        .state_mut()
        .modules
        .set_enabled(Module::Bases, false);

    // Act
    run(&mut harness, Command::NewBase);
    open(&mut harness, "Books.base");

    // Assert
    assert!(!fixture.vault.path().join("Untitled.base").exists());
    assert!(harness.query_by_label("2 results").is_none());
    let pane = harness.state().pane(harness.state().active_pane).unwrap();
    assert!(matches!(
        pane.tabs[pane.active].content,
        TabContent::File(_)
    ));
}
