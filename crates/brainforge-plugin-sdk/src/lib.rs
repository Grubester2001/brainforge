//! Write BrainForge plugins in Rust.
//!
//! A plugin implements [`Guest`] and exports it with [`export_plugin!`], then is built
//! for the `wasm32-wasip2` target, which produces a WebAssembly component:
//!
//! ```ignore
//! use brainforge_plugin_sdk::{
//!     Action, Command, Element, Event, Guest, Registration, Replacement, host,
//! };
//!
//! struct Hello;
//!
//! impl Guest for Hello {
//!     fn activate() -> Registration {
//!         Registration {
//!             commands: vec![Command { id: "hello".into(), name: "Say hello".into() }],
//!             views: Vec::new(),
//!             code_block_languages: Vec::new(),
//!             has_settings: false,
//!             markdown_processor: false,
//!         }
//!     }
//!
//!     fn run_command(_id: String) -> Result<(), String> {
//!         host::notify("Hello from a plugin");
//!         Ok(())
//!     }
//!
//!     fn render_view(_id: String) -> Vec<Element> { Vec::new() }
//!     fn on_action(_action: Action) {}
//!     fn on_event(_event: Event) {}
//!     fn render_code_block(_language: String, _source: String) -> Vec<Element> { Vec::new() }
//!     fn process_markdown(_path: String, _source: String) -> Vec<Replacement> { Vec::new() }
//! }
//!
//! brainforge_plugin_sdk::export_plugin!(Hello with_types_in brainforge_plugin_sdk);
//! ```
//!
//! Build it with `cargo build --release --target wasm32-wasip2`, then put the `.wasm`
//! file (as `plugin.wasm`) and a `plugin.toml` in `<vault>/.brainforge/plugins/<id>/`.

// Generated bindings: the WIT documentation becomes their doc comments.
#[allow(missing_docs)]
mod bindings {
    wit_bindgen::generate!({
        world: "plugin",
        path: "../brainforge-plugin/wit",
        pub_export_macro: true,
        export_macro_name: "export_plugin",
        default_bindings_module: "brainforge_plugin_sdk",
    });

    pub use self::brainforge::plugin::{host, types};
    pub use self::exports::brainforge::plugin::guest;
}

/// The functions a plugin provides to the app.
pub use bindings::guest::Guest;
/// Functions the app provides: messages, the status bar, vault access and settings.
pub use bindings::host;
pub use bindings::types::{
    Action, Button, Command, Element, Error, Event, Level, NoteInfo, NoteLink, Registration,
    Replacement, TextInput, Toggle, View,
};

#[doc(hidden)]
pub use bindings::*;
