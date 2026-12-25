//! BrainForge desktop application.

// Release builds on Windows are GUI apps with no console window; debug builds keep the
// console so panics and logs are visible while developing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Result, anyhow};

use brainforge_app::app::{self, APP_NAME, BrainForgeApp};
use brainforge_app::{crash, logging};

fn main() -> Result<()> {
    // Bound to a name (not `_`) so the guard lives until `main` returns and flushes logs.
    let log_dir = logging::default_log_dir()?;
    let _log_guard = logging::init(&log_dir)?;
    // Crash reports go beside the logs; the app finds them there at the next start.
    crash::install(log_dir);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting {APP_NAME}");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id("brainforge")
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([480.0, 320.0])
            .with_icon(app::window_icon()?),
        ..Default::default()
    };
    // `--safe-mode` starts with every plugin off, without changing the settings.
    let safe_mode = std::env::args()
        .skip(1)
        .any(|argument| argument == "--safe-mode");
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |creation_context| {
            Ok(Box::new(
                BrainForgeApp::new(creation_context).with_forced_safe_mode(safe_mode),
            ))
        }),
    )
    .map_err(|error| anyhow!("the window could not be run: {error}"))
}
