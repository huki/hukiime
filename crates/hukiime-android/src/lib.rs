use std::collections::HashSet;
use std::sync::Mutex;

use cin_parser::parse as parse_cin;
use ime_core::{ImeEngine, ImeOutput, TableEngine};
use jni::objects::{JClass, JString};
use jni::sys::{jchar, jlong, jstring};
use jni::JNIEnv;
use sidecar::parse as parse_sidecar;

// 已釋放引擎指標的紀錄，使釋放冪等：同一指標重複釋放時只處理一次，
// 避免 Kotlin 手動 close() 與 Cleaner 兜底同時觸發造成 double-free。
// IME 生命週期中引擎建立/釋放次數極少，此集合無需清理。
static FREED: std::sync::LazyLock<Mutex<HashSet<usize>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));

struct AndroidEngine {
    engine: Box<dyn ImeEngine>,
    default_chinese: bool,
}

// 解析 .cin/.toml 並套用 cin 覆蓋（selkey/space_style）。
// create 與 rebuild（熱重載）共用；重載時解析失敗回傳 Err，呼叫方保留舊引擎。
fn parse_engine(cin: &str, toml: &str) -> Result<(Box<dyn ImeEngine>, bool), String> {
    let table = parse_cin(cin).map_err(|e| format!("failed to parse .cin: {e}"))?;
    let mut config = parse_sidecar(toml)
        .map_err(|e| format!("failed to parse .toml: {e}"))?;
    if !table.selkey.is_empty() {
        config.selection.selkeys = table.selkey.clone();
    }
    if let Some(space_style) = table.space_style {
        config.selection.space_is_index0 = space_style == 1;
    }
    let default_chinese = config.switching.default_chinese;
    Ok((Box::new(TableEngine::new(table, config)), default_chinese))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CIN: &str = r#"
%tcname 大易三碼
%cname dayi3
%ename dayi3
%selkey '[]-\"{}_
%space_style 1
%keyname begin
a 阿
%keyname end
%chardef begin
a 阿
%chardef end
"#;

    // 一條無空間分隔的 chardef 行 → parser 回 InvalidChardef(parse_engine 視為 Err)
    const BAD_CIN: &str = r#"
%ename bad
%chardef begin
no_separator_line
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

    #[test]
    fn parse_engine_applies_cin_overrides_and_builds_engine() {
        let (mut engine, default_chinese) = parse_engine(CIN, TOML).expect("parse ok");
        assert!(!default_chinese);
        // cin %selkey（9 鍵）覆蓋 toml 的 ["x"]；space_style 1 覆蓋 toml 的 false
        assert_eq!(engine.selkeys(), &['\'', '[', ']', '-', '\\', '"', '{', '}', '_']);
        assert!(engine.space_is_index0());
        // 引擎可正常出字
        assert_eq!(engine.process_key('a'), ImeOutput::Commit("阿".to_string()));
    }

    #[test]
    fn parse_engine_rejects_bad_cin() {
        // 空 .cin 是合法空表（parser 回 Ok）；真正 malformed chardef 才回 Err
        assert!(parse_engine("", TOML).is_ok());
        assert!(parse_engine(BAD_CIN, TOML).is_err());
    }
}

// Engine is heap-allocated and passed to Kotlin as a raw pointer (jlong).
// Kotlin must call destroy() when done to avoid a memory leak.

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_create(
    mut env: JNIEnv,
    _: JClass,
    cin_content: JString,
    toml_content: JString,
) -> jlong {
    let cin: String = env.get_string(&cin_content).unwrap().into();
    let toml: String = env.get_string(&toml_content).unwrap().into();

    let (engine, default_chinese) = match parse_engine(&cin, &toml) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("hukiime: {e}");
            return 0;
        }
    };
    Box::into_raw(Box::new(AndroidEngine { engine, default_chinese })) as jlong
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_processKey(
    env: JNIEnv,
    _: JClass,
    ptr: jlong,
    key: jchar,
) -> jstring {
    if ptr == 0 {
        return std::ptr::null_mut();
    }
    let w = unsafe { &mut *(ptr as *mut AndroidEngine) };
    let ch = char::from_u32(key as u32).unwrap_or('\0');
    let output = w.engine.process_key(ch);
    let json = output_to_json(&output);
    env.new_string(json).unwrap().into_raw()
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_getPreedit(
    env: JNIEnv,
    _: JClass,
    ptr: jlong,
) -> jstring {
    if ptr == 0 {
        return std::ptr::null_mut();
    }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    env.new_string(w.engine.preedit()).unwrap().into_raw()
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_getCandidates(
    env: JNIEnv,
    _: JClass,
    ptr: jlong,
) -> jstring {
    if ptr == 0 {
        return std::ptr::null_mut();
    }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    let json = serde_json::to_string(w.engine.candidates()).unwrap_or_default();
    env.new_string(json).unwrap().into_raw()
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_reset(
    _env: JNIEnv,
    _: JClass,
    ptr: jlong,
) {
    if ptr == 0 { return; }
    let w = unsafe { &mut *(ptr as *mut AndroidEngine) };
    w.engine.reset();
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_getSelkeys(
    env: JNIEnv,
    _: JClass,
    ptr: jlong,
) -> jstring {
    if ptr == 0 {
        return std::ptr::null_mut();
    }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    let s: String = w.engine.selkeys().iter().collect();
    env.new_string(s).unwrap().into_raw()
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_spaceIsIndex0(
    _env: JNIEnv,
    _: JClass,
    ptr: jlong,
) -> u8 {
    if ptr == 0 { return 1; }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    w.engine.space_is_index0() as u8
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_defaultChinese(
    _env: JNIEnv,
    _: JClass,
    ptr: jlong,
) -> u8 {
    if ptr == 0 { return 0; }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    w.default_chinese as u8
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_destroyNative(
    _env: JNIEnv,
    _: JClass,
    ptr: jlong,
) {
    if ptr == 0 { return; }
    let key = ptr as usize;
    let mut freed = FREED.lock().unwrap();
    if !freed.insert(key) {
        return; // 已釋放過，直接忽略
    }
    drop(freed);
    unsafe { drop(Box::from_raw(key as *mut AndroidEngine)) };
}

#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_canExtend(
    _env: JNIEnv,
    _: JClass,
    ptr: jlong,
    key: jchar,
) -> u8 {
    if ptr == 0 {
        return 0;
    }
    let w = unsafe { &*(ptr as *const AndroidEngine) };
    let ch = char::from_u32(key as u32).unwrap_or('\0');
    w.engine.can_extend(ch) as u8
}

// 熱重載（hot reload）：以新的 .cin/.toml 原地重建 engine，免重啟 IME。
// 新表解析失敗時回傳 0 且不觸碰舊引擎（舊 buffer/狀態保留），Kotlin 端據以判斷。
#[no_mangle]
pub extern "C" fn Java_com_hukiime_ime_RustEngine_rebuild(
    mut env: JNIEnv,
    _: JClass,
    ptr: jlong,
    cin_content: JString,
    toml_content: JString,
) -> u8 {
    if ptr == 0 {
        return 0;
    }
    let cin: String = match env.get_string(&cin_content) {
        Ok(s) => s.into(),
        Err(e) => {
            eprintln!("hukiime: reload: failed to read .cin: {e}");
            return 0;
        }
    };
    let toml: String = match env.get_string(&toml_content) {
        Ok(s) => s.into(),
        Err(e) => {
            eprintln!("hukiime: reload: failed to read .toml: {e}");
            return 0;
        }
    };
    let (engine, default_chinese) = match parse_engine(&cin, &toml) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("hukiime: reload: {e}");
            return 0;
        }
    };
    let w = unsafe { &mut *(ptr as *mut AndroidEngine) };
    w.engine = engine;
    w.default_chinese = default_chinese;
    1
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
            let arr = json_str_array(candidates);
            format!(r#"{{"type":"candidates","candidates":{arr}}}"#)
        }
        ImeOutput::CommitAndCompose(text, next) => {
            let next_json = output_to_json(next);
            format!(
                r#"{{"type":"commit_and_compose","text":{},"next":{}}}"#,
                json_str(text),
                next_json
            )
        }
        ImeOutput::Reset => r#"{"type":"reset"}"#.to_string(),
        ImeOutput::None => r#"{"type":"none"}"#.to_string(),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn json_str_array(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".to_string())
}
