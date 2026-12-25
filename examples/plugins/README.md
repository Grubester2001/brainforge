# Writing BrainForge plugins

A BrainForge plugin is a WebAssembly component plus a `plugin.toml`. Any language that
builds a component for the `plugin` world in
[`brainforge.wit`](../../crates/brainforge-plugin/wit/brainforge.wit) works. This folder
holds three examples:

- [`word-stats`](word-stats/src/lib.rs) shows every part of the API: commands, a sidebar
  view, a settings page, status bar text, code blocks, a Markdown processor, events,
  reading notes and writing a file. Copy it to start a new plugin.
- [`note-count`](note-count/note_count.c) is written in C: a command, a sidebar view, and
  a write that the sandbox refuses because the plugin only asks for `vault-read`.
- [`sandbox-probe`](sandbox-probe/src/lib.rs) tries things the sandbox must refuse. The
  host's tests use it.

To start a new plugin in its own repository, use the
[plugin template](https://github.com/Grubester2001/brainforge-plugin-template). To share
it, add it to the
[community plugin list](https://github.com/Grubester2001/brainforge-plugins).

## Build

```sh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
```

Each plugin's component is in `target/wasm32-wasip2/release/<name>.wasm`.

The C example builds with [`build.sh`](note-count/build.sh), which needs `wit-bindgen`
(`cargo install wit-bindgen-cli --version 0.64.1`) and
[wasi-sdk](https://github.com/WebAssembly/wasi-sdk/releases) 25 or newer:

```sh
WASI_SDK_PATH=/path/to/wasi-sdk sh note-count/build.sh
```

Its `plugin.wasm` is committed so the app's tests need no C toolchain; rebuild it when
the WIT API changes. Other languages work the same way: generate bindings for the
`plugin` world with that language's component tooling and build a component.

## Install

Make a folder with the component renamed to `plugin.wasm` and the plugin's `plugin.toml`.
Then in BrainForge, go to Settings > Plugins > Install from folder. You can also copy the
folder to `<vault>/.brainforge/plugins/<id>/` and press Reload. Switch the plugin on and
grant the permissions it asks for.

To update a plugin, install a folder with a higher `version`. Its switch, permissions
and saved settings carry over.

## `plugin.toml`

```toml
id = "word-stats"                 # lowercase letters, digits and -; also the folder name
name = "Word stats"
version = "0.1.0"                 # the plugin's own version (semver)
api = "0.1"                       # plugin API versions it works with (semver range)
min-app-version = "0.1.0"         # optional
description = "Counts words."     # optional
author = "You"                    # optional
permissions = ["vault-read"]      # optional: vault-read, vault-write
entry = "plugin.wasm"             # optional
```

BrainForge refuses to load a plugin when:

- its `api` range does not include the app's plugin API version, or
- its `min-app-version` is newer than the running app.

## The API

The whole API is in [`brainforge.wit`](../../crates/brainforge-plugin/wit/brainforge.wit).
In Rust, depend on `brainforge-plugin-sdk`, implement its `Guest` trait, and export the
type with `brainforge_plugin_sdk::export_plugin!`.

The app calls these functions on the plugin:

| Function | When |
| --- | --- |
| `activate` | Once after loading. Returns the plugin's commands, views, code block languages, and whether it has a settings page and a Markdown processor. |
| `run-command` | The user picked one of its commands in the palette. |
| `render-view` | A view (or the settings page, id `settings`) needs drawing. The result is kept until something changes. |
| `on-action` | The user used a button, toggle or text field in a view. |
| `on-event` | A note was opened, a file changed, or the vault finished loading. |
| `render-code-block` | A note in reading view has a fenced code block in one of its languages. |
| `process-markdown` | A note is shown in reading view. Returns byte ranges to replace, in order and not overlapping; the note itself is never changed. |

The plugin can call these functions on the app (`host`):

| Function | Permission |
| --- | --- |
| `log`, `notify`, `set-status`, `active-file` | none |
| `get-setting`, `set-setting` (kept in the plugin's `data.json`) | none |
| `list-files`, `read-file`, `get-note-info` | `vault-read` |
| `write-file` | `vault-write` |

Views are lists of elements, which the app draws in its own style: heading, text,
note, separator, button, toggle, text input and note link.

## Sandbox and limits

- WASI gives a plugin no files, network, environment variables or arguments.
- Vault paths that are absolute, use `..`, or point into hidden or excluded folders are
  refused with `invalid-path`.
- Each call gets a fuel budget, about a second of work, and the plugin's memory is capped
  at 64 MB. A plugin that goes over, or panics, is stopped. It stays stopped until it is
  switched off and on again.
