use cin_parser::parse as parse_cin;
use ime_core::{ImeEngine, ImeOutput, TableEngine};
use sidecar::parse as parse_sidecar;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};

type Engine = Box<dyn ImeEngine + Send>;

unsafe fn engine_ref<'a>(ptr: *mut c_void) -> &'a mut Engine {
    &mut *(ptr as *mut Engine)
}

fn to_cstring(s: impl AsRef<str>) -> *mut c_char {
    CString::new(s.as_ref()).unwrap_or_default().into_raw()
}

/// Create a new engine. Returns null on parse failure.
/// Caller must eventually call hukiime_destroy().
#[no_mangle]
pub extern "C" fn hukiime_create(cin: *const c_char, toml: *const c_char) -> *mut c_void {
    let cin_str = unsafe { CStr::from_ptr(cin).to_str().unwrap_or("") };
    let toml_str = unsafe { CStr::from_ptr(toml).to_str().unwrap_or("") };

    let table = match parse_cin(cin_str) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("hukiime: .cin parse error: {e}");
            return std::ptr::null_mut();
        }
    };
    let mut config = match parse_sidecar(toml_str) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hukiime: .toml parse error: {e}");
            return std::ptr::null_mut();
        }
    };
    if !table.selkey.is_empty() {
        config.selection.selkeys = table.selkey.clone();
    }
    if let Some(space_style) = table.space_style {
        config.selection.space_is_index0 = space_style == 1;
    }

    let engine: Engine = Box::new(TableEngine::new(table, config));
    Box::into_raw(Box::new(engine)) as *mut c_void
}

/// Process one Unicode scalar (as u32). Returns a JSON string (must be freed with hukiime_free_string).
///
/// JSON shapes:
///   {"type":"commit","text":"..."}
///   {"type":"preedit","text":"..."}
///   {"type":"candidates","candidates":["...",...]}
///   {"type":"commit_and_compose","text":"...","next":{...}}
///   {"type":"reset"}
///   {"type":"none"}
#[no_mangle]
pub extern "C" fn hukiime_process_key(ptr: *mut c_void, key: u32) -> *mut c_char {
    if ptr.is_null() {
        return to_cstring(r#"{"type":"none"}"#);
    }
    let engine = unsafe { engine_ref(ptr) };
    let ch = char::from_u32(key).unwrap_or('\0');
    to_cstring(output_to_json(&engine.process_key(ch)))
}

/// Current preedit string. Must be freed with hukiime_free_string.
#[no_mangle]
pub extern "C" fn hukiime_get_preedit(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() {
        return to_cstring("");
    }
    to_cstring(unsafe { engine_ref(ptr) }.preedit())
}

/// Current candidates as a JSON array string. Must be freed with hukiime_free_string.
#[no_mangle]
pub extern "C" fn hukiime_get_candidates(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() {
        return to_cstring("[]");
    }
    let engine = unsafe { engine_ref(ptr) };
    to_cstring(serde_json::to_string(engine.candidates()).unwrap_or_default())
}

/// Selection keys as a plain string (e.g. "'[]-\\\"{}\_"). Must be freed with hukiime_free_string.
#[no_mangle]
pub extern "C" fn hukiime_get_selkeys(ptr: *mut c_void) -> *mut c_char {
    if ptr.is_null() {
        return to_cstring("");
    }
    let engine = unsafe { engine_ref(ptr) };
    let s: String = engine.selkeys().iter().collect();
    to_cstring(s)
}

/// Returns 1 if the given key can extend the current buffer (i.e. buffer + key
/// is a valid prefix of a longer entry). Adapter should route such keys to
/// hukiime_process_key rather than committing a candidate (B26/B27 parity).
#[no_mangle]
pub extern "C" fn hukiime_can_extend(ptr: *mut c_void, key: u32) -> u8 {
    if ptr.is_null() {
        return 0;
    }
    let engine = unsafe { engine_ref(ptr) };
    let ch = char::from_u32(key).unwrap_or('\0');
    engine.can_extend(ch) as u8
}

/// Returns 1 if space selects index 0 (Dayi/Boshiamy style), 0 otherwise.
#[no_mangle]
pub extern "C" fn hukiime_space_is_index0(ptr: *mut c_void) -> u8 {
    if ptr.is_null() {
        return 1;
    }
    unsafe { engine_ref(ptr) }.space_is_index0() as u8
}

/// Reset the engine to Idle state.
#[no_mangle]
pub extern "C" fn hukiime_reset(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    unsafe { engine_ref(ptr) }.reset();
}

/// Free a string returned by any hukiime_* function.
#[no_mangle]
pub extern "C" fn hukiime_free_string(s: *mut c_char) {
    if !s.is_null() {
        unsafe { drop(CString::from_raw(s)) };
    }
}

/// Destroy the engine and free all resources.
#[no_mangle]
pub extern "C" fn hukiime_destroy(ptr: *mut c_void) {
    if !ptr.is_null() {
        unsafe { drop(Box::from_raw(ptr as *mut Engine)) };
    }
}

fn output_to_json(output: &ImeOutput) -> String {
    match output {
        ImeOutput::Commit(text) => {
            format!(r#"{{"type":"commit","text":{}}}"#, json_str(text))
        }
        ImeOutput::UpdatePreedit(text) => {
            format!(r#"{{"type":"preedit","text":{}}}"#, json_str(text))
        }
        ImeOutput::ShowCandidates(candidates) => {
            format!(
                r#"{{"type":"candidates","candidates":{}}}"#,
                serde_json::to_string(candidates).unwrap_or_default()
            )
        }
        ImeOutput::CommitAndCompose(text, next) => {
            format!(
                r#"{{"type":"commit_and_compose","text":{},"next":{}}}"#,
                json_str(text),
                output_to_json(next)
            )
        }
        ImeOutput::Reset => r#"{"type":"reset"}"#.to_string(),
        ImeOutput::None => r#"{"type":"none"}"#.to_string(),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}
