//! Switching the interface language. This lives in its own test binary because the
//! active language is shared by the whole process, and the unit tests expect English.

use std::fs;
use std::path::{Path, PathBuf};

use brainforge_app::app::{AppPaths, BrainForgeApp, Services};
use brainforge_app::attachments::{ClipboardImage, ImageClipboard};
use brainforge_app::commands::Command;
use brainforge_app::config::AppConfig;
use brainforge_app::fonts::SystemFonts;
use brainforge_app::picker::FolderDialog;
use egui::Vec2;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

struct NoDialog;

impl FolderDialog for NoDialog {
    fn pick_folder(&self, _title: &str) -> Option<PathBuf> {
        None
    }

    fn save_file(&self, _title: &str, _file_name: &str, _extension: &str) -> Option<PathBuf> {
        None
    }
}

struct NoClipboard;

impl ImageClipboard for NoClipboard {
    fn image(&mut self) -> Option<ClipboardImage> {
        None
    }
}

fn harness_with(config: &Path) -> Harness<'static, BrainForgeApp> {
    let paths = AppPaths {
        config: Some(config.to_path_buf()),
        cache_dir: None,
        crash_reports: None,
    };
    Harness::builder()
        .with_size(Vec2::new(1000.0, 700.0))
        .build_eframe(move |creation_context| {
            let services = Services {
                dialog: Box::new(NoDialog),
                clipboard: Box::new(NoClipboard),
                opener: Box::new(|_: &str| {}),
                fonts: SystemFonts::new(),
            };
            BrainForgeApp::with_parts(&creation_context.egui_ctx, paths, services)
        })
}

#[test]
fn choosing_a_language_translates_at_once_and_is_restored_on_startup() {
    // Arrange
    let folder = tempfile::tempdir().unwrap();
    let config = folder.path().join("settings.toml");
    let locales = folder.path().join("locales");
    fs::create_dir_all(&locales).unwrap();
    fs::write(
        locales.join("de.toml"),
        "name = \"Deutsch\"\n[messages]\n\"Settings\" = \"Einstellungen\"\n\
         \"General\" = \"Allgemein\"\n\"Language\" = \"Sprache\"\n\
         \"Open settings\" = \"Einstellungen öffnen\"\n",
    )
    .unwrap();
    let mut harness = harness_with(&config);
    harness.run();
    harness.get_by_label("Settings").click();
    harness.run();

    // Act
    harness
        .get_by_role_and_label(Role::ComboBox, "Language")
        .click();
    harness.run();
    harness.get_by_label("Deutsch").click();
    harness.run();
    harness.run();

    // Assert
    harness.get_by_role_and_label(Role::ComboBox, "Sprache");
    harness.get_by_role_and_label(Role::Button, "Einstellungen");
    assert_eq!(Command::OpenSettings.name(), "Einstellungen öffnen");
    assert_eq!(AppConfig::load(&config).unwrap().language(), Some("de"));

    // Act: back to English, then start again with German saved.
    brainforge_app::i18n::install(None);
    assert_eq!(Command::OpenSettings.name(), "Open settings");
    drop(harness);
    let mut restarted = harness_with(&config);
    restarted.run();

    // Assert
    restarted.get_by_role_and_label(Role::Button, "Einstellungen");
}
