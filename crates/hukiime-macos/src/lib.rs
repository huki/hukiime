use cin_parser::parse as parse_cin;
use ime_core::{ImeEngine, ImeOutput, TableEngine};
use serde::{Deserialize, Serialize};
use sidecar::parse as parse_sidecar;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;

// ── Engine wrapper ────────────────────────────────────────────────────────

type Engine = Box<dyn ImeEngine + Send>;

struct EngineWithMeta {
    engine: Engine,
    ime_name: String,
}

unsafe fn engine_ref<'a>(ptr: *mut c_void) -> &'a mut EngineWithMeta {
    &mut *(ptr as *mut EngineWithMeta)
}

fn to_cstring(s: impl AsRef<str>) -> *mut c_char {
    CString::new(s.as_ref()).unwrap_or_default().into_raw()
}

// ── engines.toml format ───────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MacEngineEntry {
    /// Filename relative to the Application Support/Hukiime/ directory
    pub cin: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub toml: Option<String>,
    /// Cached from %tcname/%cname/%ename at import time
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct MacEnginesConfig {
    #[serde(default)]
    engine: Vec<MacEngineEntry>,
}

// ── FFI: engine lifecycle ─────────────────────────────────────────────────

/// Create a new engine from .cin and .toml content strings.
/// Returns null on parse failure. Caller must call hukiime_destroy().
///
/// # Safety
/// `cin` and `toml` must be valid pointers to NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn hukiime_create(cin: *const c_char, toml: *const c_char) -> *mut c_void {
    let cin_str = CStr::from_ptr(cin).to_str().unwrap_or("");
    let toml_str = CStr::from_ptr(toml).to_str().unwrap_or("");

    let table = match parse_cin(cin_str) {
        Ok(t) => t,
        Err(e) => { eprintln!("hukiime: .cin parse error: {e}"); return std::ptr::null_mut(); }
    };
    let mut config = match parse_sidecar(toml_str) {
        Ok(c) => c,
        Err(e) => { eprintln!("hukiime: .toml parse error: {e}"); return std::ptr::null_mut(); }
    };
    if !table.selkey.is_empty() { config.selection.selkeys = table.selkey.clone(); }
    if let Some(ss) = table.space_style { config.selection.space_is_index0 = ss == 1; }

    let ime_name = table.cname.clone()
        .or_else(|| table.ename.clone())
        .unwrap_or_default();
    let engine: Engine = Box::new(TableEngine::new(table, config));
    Box::into_raw(Box::new(EngineWithMeta { engine, ime_name })) as *mut c_void
}

/// Process one Unicode scalar (as u32). Returns JSON (free with hukiime_free_string).
///
/// JSON shapes:
///   {"type":"commit","text":"..."}
///   {"type":"preedit","text":"..."}
///   {"type":"candidates","candidates":["...",...]}
///   {"type":"commit_and_compose","text":"...","next":{...}}
///   {"type":"reset"}
///   {"type":"none"}
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_process_key(ptr: *mut c_void, key: u32) -> *mut c_char {
    if ptr.is_null() { return to_cstring(r#"{"type":"none"}"#); }
    let m = engine_ref(ptr);
    let ch = char::from_u32(key).unwrap_or('\0');
    to_cstring(output_to_json(&m.engine.process_key(ch)))
}

/// Current preedit string. Free with hukiime_free_string.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_get_preedit(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() { return to_cstring(""); }
    to_cstring(engine_ref(ptr).engine.preedit())
}

/// Current candidates as JSON array. Free with hukiime_free_string.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_get_candidates(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() { return to_cstring("[]"); }
    to_cstring(serde_json::to_string(engine_ref(ptr).engine.candidates()).unwrap_or_default())
}

/// Selection keys as plain string. Free with hukiime_free_string.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_get_selkeys(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() { return to_cstring(""); }
    let s: String = engine_ref(ptr).engine.selkeys().iter().collect();
    to_cstring(s)
}

/// Returns 1 if the given key can extend the current buffer (i.e. buffer + key
/// is a valid prefix of a longer entry). Adapter should route such keys to
/// hukiime_process_key rather than committing a candidate (B26/B27 parity).
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_can_extend(ptr: *mut c_void, key: u32) -> u8 {
    if ptr.is_null() {
        return 0;
    }
    let engine = engine_ref(ptr);
    let ch = char::from_u32(key).unwrap_or('\0');
    engine.engine.can_extend(ch) as u8
}

/// Returns 1 if space selects index 0 (Dayi/Boshiamy style), 0 otherwise.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_space_is_index0(ptr: *mut c_void) -> u8 {
    if ptr.is_null() { return 1; }
    engine_ref(ptr).engine.space_is_index0() as u8
}

/// IME name from %tcname/%cname/%ename in the .cin file. Free with hukiime_free_string.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_get_ime_name(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() { return to_cstring(""); }
    to_cstring(&engine_ref(ptr).ime_name)
}

/// Reset the engine to Idle state.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create (not yet destroyed).
#[no_mangle]
pub unsafe extern "C" fn hukiime_reset(ptr: *mut c_void) {
    if ptr.is_null() { return; }
    engine_ref(ptr).engine.reset();
}

/// Free a string returned by any hukiime_* function.
///
/// # Safety
/// `s` must be null, or a pointer returned by a hukiime_* function, freed once.
#[no_mangle]
pub unsafe extern "C" fn hukiime_free_string(s: *mut c_char) {
    if !s.is_null() { drop(CString::from_raw(s)); }
}

/// Destroy the engine and free all resources.
///
/// # Safety
/// `ptr` must be null, or a live pointer from hukiime_create, destroyed once.
#[no_mangle]
pub unsafe extern "C" fn hukiime_destroy(ptr: *mut c_void) {
    if !ptr.is_null() { drop(Box::from_raw(ptr as *mut EngineWithMeta)); }
}

// ── FFI: engines.toml management ─────────────────────────────────────────

/// Load engines.toml from support_dir. Returns JSON array of engine entries.
/// Returns "[]" if file absent. Free with hukiime_free_string.
///
/// JSON: [{"cin":"dayi3.cin","toml":"dayi3.toml","name":"易(3)"},...]
///
/// # Safety
/// `support_dir` must be a valid pointer to a NUL-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn hukiime_load_engines_json(support_dir: *const c_char) -> *mut c_char {
    let dir = CStr::from_ptr(support_dir).to_str().unwrap_or("");
    let config: MacEnginesConfig = std::fs::read_to_string(Path::new(dir).join("engines.toml"))
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default();
    to_cstring(serde_json::to_string(&config.engine).unwrap_or_else(|_| "[]".into()))
}

/// Save engines.toml to support_dir from a JSON array string.
/// Returns 0 on success, -1 on error.
///
/// # Safety
/// `support_dir` and `json` must be valid pointers to NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn hukiime_save_engines_json(
    support_dir: *const c_char,
    json: *const c_char,
) -> c_int {
    let dir = CStr::from_ptr(support_dir).to_str().unwrap_or("");
    let json_str = CStr::from_ptr(json).to_str().unwrap_or("[]");
    let engines: Vec<MacEngineEntry> = match serde_json::from_str(json_str) {
        Ok(v) => v,
        Err(_) => return -1,
    };
    let toml_str = match toml::to_string(&MacEnginesConfig { engine: engines }) {
        Ok(s) => s,
        Err(_) => return -1,
    };
    match std::fs::write(Path::new(dir).join("engines.toml"), toml_str) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

// ── JSON helpers ──────────────────────────────────────────────────────────

fn output_to_json(output: &ImeOutput) -> String {
    match output {
        ImeOutput::Commit(text) =>
            format!(r#"{{"type":"commit","text":{}}}"#, json_str(text)),
        ImeOutput::UpdatePreedit(text) =>
            format!(r#"{{"type":"preedit","text":{}}}"#, json_str(text)),
        ImeOutput::ShowCandidates(candidates) =>
            format!(r#"{{"type":"candidates","candidates":{}}}"#,
                serde_json::to_string(candidates).unwrap_or_default()),
        ImeOutput::CommitAndCompose(text, next) =>
            format!(r#"{{"type":"commit_and_compose","text":{},"next":{}}}"#,
                json_str(text), output_to_json(next)),
        ImeOutput::Reset => r#"{"type":"reset"}"#.to_string(),
        ImeOutput::None  => r#"{"type":"none"}"#.to_string(),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}
