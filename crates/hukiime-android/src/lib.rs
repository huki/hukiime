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

    let table = match parse_cin(&cin) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("hukiime: failed to parse .cin: {e}");
            return 0;
        }
    };
    let mut config = match parse_sidecar(&toml) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hukiime: failed to parse .toml: {e}");
            return 0;
        }
    };
    if !table.selkey.is_empty() {
        config.selection.selkeys = table.selkey.clone();
    }
    if let Some(space_style) = table.space_style {
        config.selection.space_is_index0 = space_style == 1;
    }

    let default_chinese = config.switching.default_chinese;
    let engine: Box<dyn ImeEngine> = Box::new(TableEngine::new(table, config));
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
