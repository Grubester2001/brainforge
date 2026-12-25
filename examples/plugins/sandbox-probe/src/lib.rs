//! Sandbox probe: tries things a BrainForge plugin must not be able to do.
//!
//! Each probe command returns `Ok` when the sandbox refused, and `Err` describing what
//! got through otherwise. `spin` and `hog` never finish on their own: the host must
//! stop them.

use brainforge_plugin_sdk::{
    Action, Command, Element, Event, Guest, Registration, Replacement, host,
};

struct Probe;

/// Command ids, also their names.
const COMMANDS: [&str; 6] = ["spin", "hog", "escape", "write", "list", "system-files"];

/// Files that exist on Windows or Linux machines.
const SYSTEM_FILES: [&str; 3] = ["/etc/hosts", "C:/Windows/win.ini", "/proc/self/environ"];

impl Guest for Probe {
    fn activate() -> Registration {
        Registration {
            commands: COMMANDS
                .iter()
                .map(|id| Command {
                    id: (*id).into(),
                    name: format!("Probe: {id}"),
                })
                .collect(),
            views: Vec::new(),
            code_block_languages: Vec::new(),
            has_settings: false,
            markdown_processor: false,
        }
    }

    fn run_command(id: String) -> Result<(), String> {
        match id.as_str() {
            "spin" => {
                // `black_box` keeps the optimizer from removing the endless loop.
                let mut counter = 0_u64;
                loop {
                    counter = std::hint::black_box(counter.wrapping_add(1));
                }
            }
            "hog" => {
                let mut blocks: Vec<Vec<u8>> = Vec::new();
                loop {
                    blocks.push(vec![1; 1 << 20]);
                    std::hint::black_box(&blocks);
                }
            }
            "escape" => match host::read_file("../outside.md") {
                Err(_) => Ok(()),
                Ok(text) => Err(format!("read outside the vault: {text}")),
            },
            "write" => match host::write_file("probe.md", "written") {
                Err(_) => Ok(()),
                Ok(()) => Err("wrote without vault-write".into()),
            },
            "list" => match host::list_files() {
                Err(_) => Ok(()),
                Ok(files) => Err(format!("listed {} files", files.len())),
            },
            "system-files" => match SYSTEM_FILES
                .iter()
                .find_map(|path| std::fs::read_to_string(path).ok().map(|_| path))
            {
                None => Ok(()),
                Some(path) => Err(format!("read {path} through WASI")),
            },
            other => Err(format!("unknown command {other}")),
        }
    }

    fn render_view(_id: String) -> Vec<Element> {
        Vec::new()
    }

    fn on_action(_action: Action) {}

    fn on_event(_event: Event) {}

    fn render_code_block(_language: String, _source: String) -> Vec<Element> {
        Vec::new()
    }

    fn process_markdown(_path: String, _source: String) -> Vec<Replacement> {
        Vec::new()
    }
}

brainforge_plugin_sdk::export_plugin!(Probe with_types_in brainforge_plugin_sdk);
