#!/bin/sh
# Build the C example plugin into plugin.wasm (committed, so the app's tests need no C
# toolchain). Rebuild it whenever the WIT API changes.
#
# Needs wit-bindgen (`cargo install wit-bindgen-cli --version 0.64.1`) and wasi-sdk 25 or
# newer (https://github.com/WebAssembly/wasi-sdk/releases), with WASI_SDK_PATH set to the
# folder it was unpacked to.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
generated="$here/generated"
mkdir -p "$generated"

wit-bindgen c "$here/../../../crates/brainforge-plugin/wit" --world plugin \
    --out-dir "$generated"
"$WASI_SDK_PATH/bin/clang" --target=wasm32-wasip2 -mexec-model=reactor -Os -s \
    -Wall -Wextra -Werror -I "$generated" \
    "$here/note_count.c" "$generated/plugin.c" "$generated/plugin_component_type.o" \
    -o "$here/plugin.wasm"
rm -r "$generated"
