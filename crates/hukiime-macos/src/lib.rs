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

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // Small self-contained table: 'a' is ambiguous (entry `a` + longer `ab`),
    // 'b' and 'c' are single-candidate entries that auto-commit.
    const CIN: &str = r#"
%tcname 大易三碼
%cname dayi3
%ename dayi3
%selkey '[]-\"{}_
%space_style 1
%keyname begin
a 阿
b 班
c 雌
%keyname end
%chardef begin
a 阿
b 班
c 此
ab 巴
%chardef end
"#;

    const TOML: &str = r#"
[mode]
mode_key = "="

[selection]
selkeys = ["x"]
space_is_index0 = false

[switching]
default_chinese = false
"#;

    const BAD_CIN: &str = "%ename bad\n%chardef begin\nno_separator_line\n%chardef end\n";

    fn cstr(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    /// Read a returned C string and free it (no leaks in tests).
    unsafe fn take(p: *mut c_char) -> String {
        assert!(!p.is_null(), "FFI returned a null string");
        let s = CStr::from_ptr(p).to_str().expect("valid utf-8").to_string();
        hukiime_free_string(p);
        s
    }

    unsafe fn create_engine() -> *mut c_void {
        let (cin, toml) = (cstr(CIN), cstr(TOML));
        let p = hukiime_create(cin.as_ptr(), toml.as_ptr());
        assert!(!p.is_null(), "hukiime_create must succeed on a good table");
        p
    }

    unsafe fn press(p: *mut c_void, key: char) -> String {
        take(hukiime_process_key(p, key as u32))
    }

    // ── null safety net: every entry point answers without dereferencing null ──

    #[test]
    fn null_engine_answers_benign_defaults() {
        unsafe {
            assert_eq!(take(hukiime_process_key(std::ptr::null_mut(), 'a' as u32)), r#"{"type":"none"}"#);
            assert_eq!(take(hukiime_get_preedit(std::ptr::null_mut())), "");
            assert_eq!(take(hukiime_get_candidates(std::ptr::null_mut())), "[]");
            assert_eq!(take(hukiime_get_selkeys(std::ptr::null_mut())), "");
            assert_eq!(hukiime_can_extend(std::ptr::null_mut(), 'a' as u32), 0);
            // Documented default is 1 (Dayi convention) — pin it.
            assert_eq!(hukiime_space_is_index0(std::ptr::null_mut()), 1);
            assert_eq!(take(hukiime_get_ime_name(std::ptr::null_mut())), "");
            hukiime_reset(std::ptr::null_mut());
            hukiime_free_string(std::ptr::null_mut());
            hukiime_destroy(std::ptr::null_mut());
        }
    }

    // ── create: parse failures and .cin overrides ─────────────────────────

    #[test]
    fn create_returns_null_on_bad_cin() {
        unsafe {
            let (cin, toml) = (cstr(BAD_CIN), cstr(TOML));
            assert!(hukiime_create(cin.as_ptr(), toml.as_ptr()).is_null());
        }
    }

    #[test]
    fn create_returns_null_on_bad_toml() {
        unsafe {
            let (cin, toml) = (cstr(CIN), cstr("[selection\nbroken"));
            assert!(hukiime_create(cin.as_ptr(), toml.as_ptr()).is_null());
        }
    }

    #[test]
    fn cin_overrides_selkeys_and_space_style_over_toml() {
        unsafe {
            let p = create_engine();
            // %selkey (9 keys) beats the toml's ["x"]
            assert_eq!(take(hukiime_get_selkeys(p)), "'[]-\\\"{}_");
            // %space_style 1 beats the toml's space_is_index0 = false
            assert_eq!(hukiime_space_is_index0(p), 1);
            // ime_name: %tcname beats %cname (cin-parser rule), both beat %ename
            assert_eq!(take(hukiime_get_ime_name(p)), "大易三碼");
            hukiime_destroy(p);
        }
    }

    #[test]
    fn ime_name_falls_back_to_ename() {
        unsafe {
            let cin = cstr("%ename ename-only\n%chardef begin\nz 字\n%chardef end\n");
            let toml = cstr(TOML);
            let p = hukiime_create(cin.as_ptr(), toml.as_ptr());
            assert!(!p.is_null());
            assert_eq!(take(hukiime_get_ime_name(p)), "ename-only");
            hukiime_destroy(p);
        }
    }

    // ── key round-trip through the JSON contract ──────────────────────────

    #[test]
    fn process_key_emits_documented_json_shapes() {
        unsafe {
            let p = create_engine();
            // 'a': entry `a` exists AND longer `ab` exists -> Ambiguous, candidates shown.
            assert_eq!(press(p, 'a'), r#"{"type":"candidates","candidates":["阿"]}"#);
            assert_eq!(take(hukiime_get_candidates(p)), r#"["阿"]"#);
            assert!(!take(hukiime_get_preedit(p)).is_empty());
            // NUL sentinel is absorbed in every state (B8)
            assert_eq!(press(p, '\0'), r#"{"type":"none"}"#);
            // 'b' completes `ab` -> auto_commit_single (default true) commits.
            assert_eq!(press(p, 'b'), r#"{"type":"commit","text":"巴"}"#);
            assert_eq!(take(hukiime_get_candidates(p)), "[]");
            assert_eq!(take(hukiime_get_preedit(p)), "");
            // 'c': single entry, no longer prefix -> commits immediately.
            assert_eq!(press(p, 'c'), r#"{"type":"commit","text":"此"}"#);
            hukiime_destroy(p);
        }
    }

    #[test]
    fn process_key_survives_non_scalar_u32() {
        unsafe {
            let p = create_engine();
            // 0xD800 is not a Unicode scalar -> maps to NUL -> absorbed, never a crash.
            assert_eq!(take(hukiime_process_key(p, 0xD800)), r#"{"type":"none"}"#);
            hukiime_destroy(p);
        }
    }

    #[test]
    fn reset_clears_buffer_and_candidates() {
        unsafe {
            let p = create_engine();
            assert_eq!(press(p, 'a'), r#"{"type":"candidates","candidates":["阿"]}"#);
            hukiime_reset(p);
            assert_eq!(take(hukiime_get_preedit(p)), "");
            assert_eq!(take(hukiime_get_candidates(p)), "[]");
            hukiime_destroy(p);
        }
    }

    #[test]
    fn can_extend_pins_b26_b27_guard() {
        unsafe {
            let p = create_engine();
            assert_eq!(press(p, 'a'), r#"{"type":"candidates","candidates":["阿"]}"#);
            assert_eq!(hukiime_can_extend(p, 'b' as u32), 1, "ab is a valid longer entry");
            assert_eq!(hukiime_can_extend(p, 'c' as u32), 0, "ac is not a prefix");
            hukiime_destroy(p);
        }
    }

    #[test]
    fn mode_key_in_ambiguous_produces_nested_commit_and_compose() {
        unsafe {
            let p = create_engine();
            assert_eq!(press(p, 'a'), r#"{"type":"candidates","candidates":["阿"]}"#);
            // '=' is the mode key; `a=` is not a prefix -> B29: implicit-select 阿
            // then restart on '='; '=' alone is not an entry -> Reset.
            assert_eq!(
                press(p, '='),
                r#"{"type":"commit_and_compose","text":"阿","next":{"type":"reset"}}"#
            );
            hukiime_destroy(p);
        }
    }

    // ── pure JSON helpers ─────────────────────────────────────────────────

    #[test]
    fn output_to_json_covers_all_six_variants() {
        assert_eq!(output_to_json(&ImeOutput::Commit("甲".into())), r#"{"type":"commit","text":"甲"}"#);
        assert_eq!(output_to_json(&ImeOutput::UpdatePreedit("a".into())), r#"{"type":"preedit","text":"a"}"#);
        assert_eq!(
            output_to_json(&ImeOutput::ShowCandidates(vec!["甲".into(), "乙".into()])),
            r#"{"type":"candidates","candidates":["甲","乙"]}"#
        );
        assert_eq!(output_to_json(&ImeOutput::Reset), r#"{"type":"reset"}"#);
        assert_eq!(output_to_json(&ImeOutput::None), r#"{"type":"none"}"#);
        // Nested: CommitAndCompose must embed the next output as an object.
        let nested = ImeOutput::CommitAndCompose(
            "甲".into(),
            Box::new(ImeOutput::ShowCandidates(vec!["乙".into()])),
        );
        assert_eq!(
            output_to_json(&nested),
            r#"{"type":"commit_and_compose","text":"甲","next":{"type":"candidates","candidates":["乙"]}}"#
        );
        // Doubly nested stays valid JSON.
        let deep = ImeOutput::CommitAndCompose("甲".into(), Box::new(nested));
        let parsed: serde_json::Value = serde_json::from_str(&output_to_json(&deep)).unwrap();
        assert_eq!(parsed["next"]["next"]["type"], "candidates");
    }

    #[test]
    fn json_str_escapes_quotes_backslash_and_keeps_cjk() {
        assert_eq!(json_str("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(json_str("a\\b"), "\"a\\\\b\"");
        assert_eq!(json_str("虎崎"), "\"虎崎\"");
    }

    // ── engines.toml helpers (tempdir only, no env dependency) ────────────

    fn support_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("hukiime-macos-engines-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_engines_returns_empty_array_when_file_absent() {
        unsafe {
            let dir = support_dir("absent");
            let dir_c = cstr(dir.to_str().unwrap());
            assert_eq!(take(hukiime_load_engines_json(dir_c.as_ptr())), "[]");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn load_engines_recovers_from_garbage_toml() {
        unsafe {
            let dir = support_dir("garbage");
            std::fs::write(dir.join("engines.toml"), "this is = = not toml").unwrap();
            let dir_c = cstr(dir.to_str().unwrap());
            assert_eq!(take(hukiime_load_engines_json(dir_c.as_ptr())), "[]");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn engines_toml_round_trips_through_json() {
        unsafe {
            let dir = support_dir("roundtrip");
            let json = r#"[{"cin":"dayi3.cin","toml":"dayi3.toml","name":"易(3)"},{"cin":"bare.cin"}]"#;
            let (dir_c, json_c) = (cstr(dir.to_str().unwrap()), cstr(json));
            assert_eq!(hukiime_save_engines_json(dir_c.as_ptr(), json_c.as_ptr()), 0);
            // On disk it is real TOML with [[engine]] tables.
            let on_disk = std::fs::read_to_string(dir.join("engines.toml")).unwrap();
            assert!(on_disk.contains("[[engine]]"), "written file: {on_disk}");
            assert!(on_disk.contains("dayi3.cin"));
            // Back through load: the JSON array matches the input.
            let got = take(hukiime_load_engines_json(dir_c.as_ptr()));
            let want: serde_json::Value = serde_json::from_str(json).unwrap();
            let got_v: serde_json::Value = serde_json::from_str(&got).unwrap();
            assert_eq!(got_v, want);
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn save_engines_rejects_bad_json() {
        unsafe {
            let dir = support_dir("badjson");
            let (dir_c, json_c) = (cstr(dir.to_str().unwrap()), cstr("{not an array"));
            assert_eq!(hukiime_save_engines_json(dir_c.as_ptr(), json_c.as_ptr()), -1);
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn save_engines_reports_write_error() {
        unsafe {
            let dir = support_dir("missing").join("does-not-exist");
            let (dir_c, json_c) = (cstr(dir.to_str().unwrap()), cstr("[]"));
            assert_eq!(hukiime_save_engines_json(dir_c.as_ptr(), json_c.as_ptr()), -1);
        }
    }
}
