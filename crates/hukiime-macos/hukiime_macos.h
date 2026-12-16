#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Create a new engine from .cin and .toml content strings.
/// Returns NULL on failure. Caller owns the pointer; call hukiime_destroy() when done.
void* hukiime_create(const char* cin, const char* toml);

/// Process one Unicode scalar value. Returns a JSON string.
/// Caller must free with hukiime_free_string().
char* hukiime_process_key(void* engine, uint32_t key);

/// Current preedit string. Caller must free with hukiime_free_string().
char* hukiime_get_preedit(void* engine);

/// Current candidates as a JSON array string. Caller must free with hukiime_free_string().
char* hukiime_get_candidates(void* engine);

/// Selection key characters as a plain string. Caller must free with hukiime_free_string().
char* hukiime_get_selkeys(void* engine);

/// Returns 1 if the given key can extend the current buffer (valid longer
/// prefix) — adapter should route such keys to hukiime_process_key instead of
/// committing a candidate (B26/B27 parity).
uint8_t hukiime_can_extend(void* engine, uint32_t key);

/// Returns 1 if space selects index 0 (Dayi/Boshiamy), 0 otherwise.
uint8_t hukiime_space_is_index0(void* engine);

/// IME name from %tcname/%cname/%ename in the .cin file.
/// Caller must free with hukiime_free_string().
char* hukiime_get_ime_name(void* engine);

/// Reset the engine to Idle (clear buffer and candidates).
void hukiime_reset(void* engine);

/// Free a string returned by any hukiime_* function.
void hukiime_free_string(char* s);

/// Destroy the engine and free all memory.
void hukiime_destroy(void* engine);

/// Load engines.toml from support_dir. Returns JSON array of engine entries.
/// Returns "[]" if file absent. Caller must free with hukiime_free_string().
char* hukiime_load_engines_json(const char* support_dir);

/// Save engines.toml to support_dir from a JSON array string.
/// Returns 0 on success, -1 on error.
int hukiime_save_engines_json(const char* support_dir, const char* json);

#ifdef __cplusplus
}
#endif
