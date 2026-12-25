// Note count: an example BrainForge plugin written in C.
//
// - Command "Note count: Count notes" shows how many Markdown notes the vault has.
// - Command "Note count: Try to write a note" shows that the sandbox refuses writes
//   without the `vault-write` permission (this plugin only asks for `vault-read`).
// - A sidebar view shows the active note.
//
// Built with wit-bindgen's C bindings and wasi-sdk; see build.sh.
//
// Ownership follows wit-bindgen's C conventions: the plugin owns the arguments the app
// passes in and frees them, and everything it returns must be allocated with malloc,
// because the generated code frees it after the app has copied it.

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "plugin.h"

typedef exports_brainforge_plugin_guest_element_t element_t;

// A copy of `text` that the generated code may free.
static plugin_string_t owned(const char *text) {
    plugin_string_t result;
    plugin_string_dup(&result, text);
    return result;
}

// `text` without copying, for arguments to host functions, which only borrow them.
static plugin_string_t borrowed(const char *text) {
    plugin_string_t result;
    plugin_string_set(&result, text);
    return result;
}

static bool equals(const plugin_string_t *string, const char *text) {
    size_t length = strlen(text);
    return string->len == length && memcmp(string->ptr, text, length) == 0;
}

static bool ends_with(const plugin_string_t *string, const char *suffix) {
    size_t length = strlen(suffix);
    return string->len >= length &&
           memcmp(string->ptr + string->len - length, suffix, length) == 0;
}

static void notify(const char *message) {
    plugin_string_t text = borrowed(message);
    brainforge_plugin_host_notify(&text);
}

void exports_brainforge_plugin_guest_activate(
    exports_brainforge_plugin_guest_registration_t *ret) {
    memset(ret, 0, sizeof(*ret));
    ret->commands.len = 2;
    ret->commands.ptr = malloc(2 * sizeof(brainforge_plugin_types_command_t));
    ret->commands.ptr[0].id = owned("count");
    ret->commands.ptr[0].name = owned("Note count: Count notes");
    ret->commands.ptr[1].id = owned("try-write");
    ret->commands.ptr[1].name = owned("Note count: Try to write a note");
    ret->views.len = 1;
    ret->views.ptr = malloc(sizeof(brainforge_plugin_types_view_t));
    ret->views.ptr[0].id = owned("active");
    ret->views.ptr[0].name = owned("Note count");
}

static bool count_notes(plugin_string_t *err) {
    plugin_list_string_t files;
    brainforge_plugin_host_error_t error;
    if (!brainforge_plugin_host_list_files(&files, &error)) {
        brainforge_plugin_host_error_free(&error);
        *err = owned("cannot list the vault's files");
        return false;
    }
    size_t notes = 0;
    for (size_t index = 0; index < files.len; index++) {
        notes += ends_with(&files.ptr[index], ".md");
    }
    plugin_list_string_free(&files);
    char message[64];
    snprintf(message, sizeof(message), "%zu notes in the vault", notes);
    notify(message);
    return true;
}

static bool try_write(plugin_string_t *err) {
    plugin_string_t path = borrowed("From C.md");
    plugin_string_t contents = borrowed("Written by a C plugin.\n");
    brainforge_plugin_host_error_t error;
    if (brainforge_plugin_host_write_file(&path, &contents, &error)) {
        notify("Wrote From C.md");
        return true;
    }
    bool denied = error.tag == BRAINFORGE_PLUGIN_TYPES_ERROR_PERMISSION_DENIED;
    brainforge_plugin_host_error_free(&error);
    *err = owned(denied ? "writing needs the vault-write permission" : "cannot write");
    return false;
}

bool exports_brainforge_plugin_guest_run_command(plugin_string_t *id, plugin_string_t *err) {
    bool ok;
    if (equals(id, "count")) {
        ok = count_notes(err);
    } else if (equals(id, "try-write")) {
        ok = try_write(err);
    } else {
        *err = owned("unknown command");
        ok = false;
    }
    plugin_string_free(id);
    return ok;
}

void exports_brainforge_plugin_guest_render_view(
    plugin_string_t *id, exports_brainforge_plugin_guest_list_element_t *ret) {
    plugin_string_free(id);
    ret->len = 2;
    ret->ptr = malloc(2 * sizeof(element_t));
    ret->ptr[0].tag = BRAINFORGE_PLUGIN_TYPES_ELEMENT_HEADING;
    ret->ptr[0].val.heading = owned("Hello from C");
    plugin_string_t active;
    if (brainforge_plugin_host_active_file(&active)) {
        // The app's string becomes the element's text, so it is freed with the result.
        ret->ptr[1].tag = BRAINFORGE_PLUGIN_TYPES_ELEMENT_TEXT;
        ret->ptr[1].val.text = active;
    } else {
        ret->ptr[1].tag = BRAINFORGE_PLUGIN_TYPES_ELEMENT_NOTE;
        ret->ptr[1].val.note = owned("No note is open.");
    }
}

void exports_brainforge_plugin_guest_on_action(exports_brainforge_plugin_guest_action_t *action) {
    exports_brainforge_plugin_guest_action_free(action);
}

void exports_brainforge_plugin_guest_on_event(exports_brainforge_plugin_guest_event_t *event) {
    exports_brainforge_plugin_guest_event_free(event);
}

void exports_brainforge_plugin_guest_render_code_block(
    plugin_string_t *language, plugin_string_t *source,
    exports_brainforge_plugin_guest_list_element_t *ret) {
    plugin_string_free(language);
    plugin_string_free(source);
    ret->ptr = NULL;
    ret->len = 0;
}

void exports_brainforge_plugin_guest_process_markdown(
    plugin_string_t *path, plugin_string_t *source,
    exports_brainforge_plugin_guest_list_replacement_t *ret) {
    plugin_string_free(path);
    plugin_string_free(source);
    ret->ptr = NULL;
    ret->len = 0;
}
