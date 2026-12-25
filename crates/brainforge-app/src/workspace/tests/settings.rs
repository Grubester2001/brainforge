//! The vault's "Files and links" settings page.

use brainforge_core::AttachmentFolder;

use super::*;

/// The page alone, with the fixture vault plus `Archive/Old.md`.
fn page(fixture: &Fixture) -> Harness<'static, Workspace> {
    fs::create_dir(fixture.vault.path().join("Archive")).unwrap();
    fs::write(fixture.vault.path().join("Archive/Old.md"), "old").unwrap();
    let workspace = Workspace::open(fixture.vault.path(), None).unwrap();
    Harness::builder().build_ui_state(
        |ui, workspace: &mut Workspace| workspace.files_settings_ui(ui),
        workspace,
    )
}

#[test]
fn typed_folders_apply_when_the_field_is_left() {
    // Arrange
    let fixture = fixture();
    let mut harness = page(&fixture);
    harness.run();

    // Act
    let excluded = harness.get_by_role_and_label(Role::MultilineTextInput, "Excluded folders");
    excluded.focus();
    excluded.type_text("Archive");
    harness.run();
    let before_leaving = harness.state().vault_settings().excluded_folders().len();
    harness.key_press(egui::Key::Tab);
    harness.run();

    // Assert
    assert_eq!(before_leaving, 0);
    let settings = harness.state().vault_settings();
    assert_eq!(settings.excluded_folders(), [path("Archive")]);
    assert!(
        harness
            .state()
            .vault
            .index()
            .id(&path("Archive/Old.md"))
            .is_none()
    );
    let saved = read(&fixture, ".brainforge/settings.toml");
    assert!(saved.contains("Archive"), "{saved}");
}

#[test]
fn attachment_folder_choices_are_saved() {
    // Arrange
    let fixture = fixture();
    let mut harness = page(&fixture);
    harness.run();

    // Act
    harness.get_by_role(Role::ComboBox).click();
    harness.run();
    harness.get_by_label("Same folder as the note").click();
    harness.run();

    // Assert
    assert_eq!(
        harness.state().vault_settings().attachment_folder(),
        &AttachmentFolder::SameAsNote
    );
    assert!(read(&fixture, ".brainforge/settings.toml").contains("./"));
}
