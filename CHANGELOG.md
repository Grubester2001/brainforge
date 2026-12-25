# Changelog

All notable changes to BrainForge are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Crash handling (Phase 10): a panic hook saves every unsaved note to file recovery and
  writes a crash report (version, platform, message, location and backtrace; no note
  text) beside the logs. The next start shows where the report is.
- High contrast theme (Phase 10): white text and control borders on black, with yellow
  highlights and cyan links.
- Plugin system, part two (Phase 9b):
  - Markdown processors: a plugin can rewrite a note for the reading view by returning
    byte ranges to replace (`process-markdown`). The note itself never changes, and task
    boxes still toggle the right line. `word-stats` shows `{{words}}` as the note's word
    count.
  - Community plugins on Settings > Plugins: the list comes from an index file in a Git
    repository (the address is a setting). Plugins install or update from it after their
    `plugin.toml` and SHA-256 are checked, and arrive switched off. Downloads use HTTPS
    only, with size limits and a timeout.
  - `note-count`, an example plugin written in C (wit-bindgen and wasi-sdk). It adds a
    command and a sidebar view, and the sandbox refuses its write because it only asks
    for `vault-read`.

- Plugin system, part one (Phase 9a):
  - Plugin API in WIT (`crates/brainforge-plugin/wit/brainforge.wit`). The app calls a
    plugin's commands, views, actions, events and code block drawing; plugins call back
    for messages, the status bar, the active note, vault files, note metadata and
    their own settings.
  - wasmtime host (`brainforge-plugin`). Each plugin runs in its own store, with WASI
    giving no files, network, environment or arguments, a 64 MB memory limit, and a
    fuel budget per call. A plugin that traps or overruns is stopped and marked failed.
    Vault functions check the granted permissions and refuse hidden, excluded and
    escaping paths.
  - Manifests (`plugin.toml`): id, version, the plugin API range it supports, the
    oldest app version it runs on, and permissions, all checked before loading.
  - In the app: plugin commands in the palette, a Plugins tab in the right sidebar,
    status bar text, notices, and plugin-drawn code blocks in the reading view.
  - Settings > Plugins: install from a folder (a newer version updates and keeps the
    plugin's data), switch on and off, grant permissions, plugin options, uninstall
    (asks first), and safe mode (also `--safe-mode` on the command line).
  - `brainforge-plugin-sdk` crate and example plugins in `examples/plugins`:
    `word-stats` (commands, a view, settings, status, code blocks) and `sandbox-probe`
    (tries escapes, endless loops and memory hogs; the tests check that each is
    stopped).
  - CI installs the `wasm32-wasip2` target, and lints and checks the formatting of the
    example plugins.
- Settings and customization (Phase 8):
  - The settings window has a page list: General, Editor, Files and links, Appearance,
    Hotkeys, Core modules and Plugins.
  - Editor page: text size, line spacing and readable line length with a line width,
    applied at once to the editor and the reading view and saved with the app settings.
  - Files and links page (per vault): attachment folder, new link format, wikilinks or
    Markdown links, and excluded folders.
  - Changing vault settings only rescans the vault when the excluded folders change.
  - Fonts: interface, text and monospace fonts chosen from the system's fonts (read
    in the background only when needed), with egui's fonts kept as fallbacks.
  - User themes: TOML files in the `themes` folder next to the settings file, with a
    dark or light base, optional colors and fonts; they reload as soon as a file is
    saved, and broken files are listed in Settings.
  - Localization: interface text goes through a translation lookup (English needs no
    lock or allocation; about 19 ns per translated label); translations are TOML files
    in the `locales` folder, picked on the General page and applied at once.
- Core modules, part two (Phase 7b):
  - File recovery: snapshots of a note's file before saves replace it, with an interval
    and retention period, stored outside the vault; a dialog to view and restore them.
  - Export to PDF and HTML (new `brainforge-export` crate). HTML is one standalone file
    (inline styles, images as data URIs, Mermaid as SVG, highlighted code). PDF is laid
    out on A4 pages with egui's bundled fonts (with emoji fallback), with synthetic bold
    and italic, clickable links, heading bookmarks, tables, callouts, code, images and
    Mermaid diagrams, written with krilla. A 40-page note exports in ~30 ms.
  - Format converter (off by default): Bear and Roam highlights, Roam tasks and tags,
    Markdown links to wikilinks and Zettelkasten ID links, with a preview. Code and
    frontmatter are left alone, notes are converted in parallel, and old texts are kept
    as file recovery snapshots.
  - Bases (database views): `.base` files as tables of files filtered and sorted by
    properties, with Obsidian's filter groups, an expression language (file, note and
    formula properties, methods, comparisons, arithmetic, `today()`), formulas, display
    names and multiple views. Header sorting, row links, in-place YAML editing and a
    "Create new base" command. Rows are computed in parallel (~4 ms for 10,000 notes).
  - Canvas: JSON Canvas 1.0 `.canvas` boards with text, file (note previews and
    images), link and group cards and arrows. Pan, zoom, move (groups carry their
    cards), resize, join cards from side handles, add and edit text cards in place,
    open file and link cards, delete. Unknown fields round-trip unchanged.
  - `Vault::wikilink_path`: the path part of a wikilink in the vault's link format.
  - egui's monochrome emoji font is now bundled, so emoji also render in the editor.
- Core modules, part one (Phase 7a). Each can be turned off in Settings > Core modules;
  a disabled module's commands leave the palette and do nothing from hotkeys.
  - Module settings per vault in `.brainforge/modules.toml`, seeded on first open from
    Obsidian's `core-plugins.json`, `daily-notes.json`, `templates.json` and
    `zk-prefixer.json`.
  - Obsidian (moment.js) date formats, including locale (`gggg`, `ww`) and ISO (`GGGG`,
    `WW`) weeks and `[literal]` text.
  - Daily notes: open today's, previous and next notes; folder, format, template and
    open on startup.
  - Periodic notes: weekly and monthly notes, each with its own folder, format and
    template.
  - Templates: insert a template from the templates folder, insert the current date or
    time; `{{title}}`, `{{date}}`, `{{time}}` and `{{date:FORMAT}}` variables.
  - Unique note creator, random note, and a word count that can be hidden.
  - Slash commands: `/` in the editor opens a list of available commands.
  - Note composer: merge a note into another (links are redirected) and extract the
    selection into a new linked note. `Vault::merge` and `Vault::link_text` in
    `brainforge-core`.
  - Benchmarks: the previous daily note among 13,650 files takes ~1.1 ms.
- Graph view (Phase 6):
  - Global graph (Ctrl+G) in a tab, restored with the layout, and a local graph of the
    active note in the right sidebar with a depth of one to five links.
  - Force-directed layout (link springs, Barnes-Hut repulsion computed in parallel with
    rayon, centering) on its own thread, paced to the frame rate and stopping once it
    settles.
  - Filters: search query, tags, attachments, existing files only, orphans; color groups
    by search query; display settings (node size, link thickness, arrows, label fade) and
    force sliders.
  - Pan, zoom around the pointer, drag nodes, hover to highlight neighbors, click to open.
  - Custom painter: one anti-aliased mesh per frame with viewport culling and simpler
    shapes for tiny nodes; labels fade in with zoom.
  - Frame benchmarks at 10,000 nodes: a layout step takes ~5 ms and a frame's mesh
    ~2.3 ms, within the 16 ms budget for 60 FPS.
- Search (Phase 5):
  - `brainforge-search`: a tantivy index of note text, names, tags, properties and paths,
    stored next to the metadata cache and updated incrementally (only files whose
    modification time or size changed are re-read).
  - Query language: words, `"phrases"`, `/regex/`, `OR`, `-` exclusion, parentheses,
    `file:`, `path:`, `tag:`, `line:`, `block:`, `section:`, `task:`, `task-todo:`,
    `task-done:` and `[property:value]`. The index narrows candidates and the rest are
    checked in parallel; typical queries take under 25 ms on 50,000 notes.
  - Search pane (Ctrl+Shift+F) with results grouped by file, highlighted matching lines,
    click-to-jump, live re-runs as notes change, and "Bookmark search".
  - Vault-wide search and replace with a per-file preview (regex with `$1` groups, match
    case, whole word); open notes change in their editor so the change can be undone.
  - ` ```query ` code blocks show live search results in reading view.
  - "Search for this tag" in the tags pane's context menu; search bookmarks open the
    search pane.
  - Query-latency benchmarks on a 50,000-note vault.
- Navigation and workspace (Phase 4):
  - Horizontal and vertical splits with draggable dividers; a note open in several panes
    shares one document, with its own cursor and scroll position per tab.
  - Pinned tabs, linked panes (links open in the partner pane), per-tab back/forward
    history, and pop-out windows whose tabs return to the main window when closed.
  - Quick switcher (Ctrl+O): fuzzy search over paths and aliases, recent files when
    empty, create on miss.
  - Command palette (Ctrl+P) with every action registered as a command; recent commands
    first.
  - Customizable hotkeys in Settings with conflict warnings; saved in the app settings.
  - File explorer tree with empty folders, four sort orders, drag-and-drop moves and
    context menus (open in new tab or to the right, rename, delete, bookmark, new note or
    folder).
  - Sidebar views: backlinks with linked and unlinked mentions and their lines (searched
    in parallel in the background), outgoing links (resolved and unresolved), outline
    tree that jumps to headings, nested tags with counts, and every property in the vault.
  - Bookmarks for files, headings, folders and searches, stored in Obsidian's
    `.obsidian/bookmarks.json` (unknown fields are kept).
  - Workspace layout (panes, tabs, view modes, scroll positions, sidebars, explorer sort,
    recent files) saved to `.brainforge/workspace.json` and restored on open.
- `brainforge-core`: `Vault::folders` lists every folder, including empty ones.
- Desktop app (Phase 3):
  - Vault picker: open a folder, create a vault, recent vaults; the last vault reopens at
    startup. Settings and the recent list are saved in the platform config folder.
  - Layout with ribbon, resizable file explorer, tabs, backlinks and outline sidebar, and a
    status bar with word and character counts, save state and view mode.
  - Themes: dark (default), light, dark blue and gray.
  - Rope-based Markdown editor: undo/redo with typing grouped, multiple cursors, find and
    replace, word wrap, a spellcheck hook, list continuation, and commands for bold,
    italic, code, highlight, strikethrough, checklists, heading levels and indentation.
  - Live preview (rendered except on lines being edited, with images and Mermaid diagrams
    inline) and a reading view with clickable links, embedded notes and images, callouts,
    tables, footnotes and task checkboxes.
  - Autocomplete for note names after `[[` and tags after `#`; Ctrl+hover link previews.
  - Debounced autosave; external edits reload clean notes, and conflict with unsaved edits
    asks which version to keep. Deleted notes keep their text and can be recreated.
  - Image, PDF (pure-Rust rendering on background threads) and audio viewers; video opens
    in the system player.
  - Drag-and-drop files and Ctrl+V images into notes, saved to the attachment folder.
  - Headless `egui_kittest` tests for every view and editor benchmarks.
- `brainforge-markdown`: Mermaid diagrams rendered to SVG in pure Rust (`render_mermaid`,
  via `ariel-rs`), and safe-subset HTML (`sanitize_html`, via `ammonia`; `html_runs` for
  display).
- `brainforge-core`: `Vault::create_file` for attachments.
- `brainforge-markdown` Obsidian-flavored Markdown:
  - `parse_document`: syntax tree with source spans for callouts (types, titles, folding),
    `==highlights==`, tags, task lists, tables, footnotes, inline and display math, code
    blocks, wikilinks and embeds with heading and block subpaths.
  - `%%comments%%` (inline and multi-line) are dropped by both parsers; links and tags in
    comments, code, math and escaped `\#text` are ignored.
  - `Frontmatter`: typed properties (text, list, number, checkbox, date, date-time).
  - `highlight_code`: syntax highlighting for code blocks with dark and light themes.
  - Property tests over generated Markdown, a corpus of realistic notes, and parse
    throughput benchmarks.
- `brainforge-markdown`: one-pass metadata extraction with `pulldown-cmark`: wikilinks,
  embeds, Markdown links to vault files, inline and frontmatter tags, aliases, headings,
  block IDs.
- `brainforge-core` vault engine:
  - `Vault`: parallel vault scan (hidden and excluded folders skipped), create, atomic
    write, delete to system trash, and rename/move of files and folders that rewrites
    every link to them.
  - `VaultIndex`: Obsidian-style link resolution, backlinks and unresolved links, updated
    incrementally.
  - `MetadataCache`: persisted metadata so reopening only re-parses changed notes.
  - `VaultWatcher`: debounced detection of changes made outside BrainForge.
  - `VaultSettings`: reads `.obsidian/app.json`, stores overrides in
    `.brainforge/settings.toml`; attachment folder and link format settings.
- Benchmarks for opening a 10k-note vault with and without the metadata cache.

- Cargo workspace with crates `brainforge-core`, `brainforge-markdown`, `brainforge-search`,
  `brainforge-plugin`, `brainforge-app` and `brainforge-testkit`.
- Desktop window (`brainforge` binary) with dark theme by default and Ctrl+scroll zoom.

### Changed

- Editor shortcuts are now commands run through the hotkey system, so they can be
  rebound. Ctrl+0 resets zoom; "Remove heading" has no default shortcut.
- Saving bookmarks or the layout creates `.obsidian/` or `.brainforge/` when missing.
- CI installs ALSA development headers on Linux for audio playback.
- Application icon, embedded in the Windows executable and set as the window icon.
- Logging to a daily rolling file in the platform data directory, configurable with `RUST_LOG`.
- `brainforge-testkit`: deterministic, parallel synthetic vault generator, the `vaultgen` CLI,
  and `criterion` benchmarks.
- GitHub Actions CI: format, clippy, tests, docs and benchmark build on Windows x86-64,
  Linux x86-64 and Linux ARM64.
- Dual MIT / Apache-2.0 license.

### Fixed

- Plugin views and code blocks were redrawn every frame when more than one was on
  screen, because drawing one cleared the others from the cache. Only commands,
  control changes and events now clear it.
