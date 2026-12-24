//! Exporting notes to PDF and HTML.

use super::*;

#[test]
fn notes_export_with_unsaved_edits_and_embeds() {
    // Arrange
    let fixture = fixture();
    fs::write(
        fixture.vault.path().join("Embeds.md"),
        "Intro\n\n![[Other]]\n\n![[Home#Later]]\n",
    )
    .unwrap();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Embeds.md");
    type_into_editor(&mut harness, "Unsaved ");
    let out = tempfile::tempdir().unwrap();

    // Act
    run(&mut harness, Command::ExportHtml);
    let html_request = harness.state_mut().take_export_request().unwrap();
    harness
        .state_mut()
        .export(&html_request, &out.path().join("Embeds.html"));
    run(&mut harness, Command::ExportPdf);
    let pdf_request = harness.state_mut().take_export_request().unwrap();
    harness
        .state_mut()
        .export(&pdf_request, &out.path().join("Embeds.pdf"));

    // Assert
    assert_eq!(html_request.file_name(), "Embeds.html");
    assert_eq!(pdf_request.file_name(), "Embeds.pdf");
    assert!(harness.state_mut().take_export_request().is_none());
    let html = fs::read_to_string(out.path().join("Embeds.html")).unwrap();
    assert!(html.contains("<p>Unsaved Intro</p>"), "{html}");
    assert!(html.contains("Back to <span class=\"internal-link\">Home</span>"));
    assert!(html.contains(">Later</h2>"));
    assert!(
        !html.contains("<li class=\"task\">"),
        "only the embedded section"
    );
    let pdf = fs::read(out.path().join("Embeds.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    assert!(harness.state().error.is_none());
}

#[test]
fn export_failures_are_reported() {
    // Arrange
    let fixture = fixture();
    let mut harness = harness(&fixture, FakeClipboard::default());
    open(&mut harness, "Home.md");
    run(&mut harness, Command::ExportHtml);
    let request = harness.state_mut().take_export_request().unwrap();
    let missing = fixture.vault.path().join("no such folder").join("x.html");

    // Act
    harness.state_mut().export(&request, &missing);

    // Assert
    let error = harness.state().error.clone().unwrap_or_default();
    assert!(error.starts_with("Cannot export Home.md"), "{error}");
}
