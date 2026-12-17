// hukiime Windows TSF adapter
// Implements ITfTextInputProcessor + ITfKeyEventSink as a COM in-process server (DLL).
//
// Bypass design (docs/windows-arch-plan.md): the engine runs inside this DLL.
// No daemon, no socket. text_service.rs mirrors the daemon process_message rules.
//
// Build: cargo build --target x86_64-pc-windows-msvc --release -p win-tsf
// Install: regsvr32 win_tsf.dll
// Uninstall: regsvr32 /u win_tsf.dll

#![cfg(windows)]
#![allow(non_snake_case, clippy::missing_safety_doc)]

mod candidate_window;
mod class_factory;
mod engine;
mod registration;
mod text_service;

use windows::{
    core::{IUnknown, Interface, GUID, HRESULT},
    Win32::{
        Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_NOINTERFACE, S_FALSE, S_OK},
    },
};

// ── GUIDs ────────────────────────────────────────────────────────────────────

/// CLSID for the hukiime COM text service.
/// {3E7E6A5F-C8B2-4D3A-9F01-A2B345678901}
pub const CLSID_HUKIIME: GUID = GUID::from_values(
    0x3E7E6A5F,
    0xC8B2,
    0x4D3A,
    [0x9F, 0x01, 0xA2, 0xB3, 0x45, 0x67, 0x89, 0x01],
);

/// Language profile GUID for hukiime (Traditional Chinese).
/// {F5A9C1D2-3E4B-4F67-8012-C3D456789ABC}
pub const GUID_PROFILE: GUID = GUID::from_values(
    0xF5A9C1D2,
    0x3E4B,
    0x4F67,
    [0x80, 0x12, 0xC3, 0xD4, 0x56, 0x78, 0x9A, 0xBC],
);

/// Traditional Chinese LCID.
pub const LANG_ZH_TW: u16 = 0x0404;

// ── Debug logging ────────────────────────────────────────────────────────────

pub(crate) fn tsf_log(msg: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true).append(true)
        .open("C:\\Users\\Public\\hukiime-tsf.log")
    {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        // PID separates ctfmon's probe host from real application hosts:
        // several processes load the DLL at once.
        let _ = writeln!(f, "[{ts} pid:{} ] {msg}", std::process::id());
    }
}

/// Name of the exe that loaded this DLL (which app misbehaves).
pub(crate) fn host_exe_name() -> String {
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    if n == 0 {
        return "?".to_owned();
    }
    use std::os::windows::ffi::OsStringExt; // from_wide is a Windows-ext trait
    let name = std::ffi::OsString::from_wide(&buf[..n]);
    std::path::Path::new(&name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "?".to_owned())
}

/// Logged once per process at the first DllGetClassObject: which build
/// answers. Old builds never print this line, so the log alone proves
/// whether the installed DLL file is current.
static BUILD_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ── DLL reference count ───────────────────────────────────────────────────────

static DLL_REFS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub fn dll_add_ref() { DLL_REFS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
pub fn dll_release() { DLL_REFS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }

// ── DLL entry points ─────────────────────────────────────────────────────────

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut std::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_NOINTERFACE;
    }
    *ppv = std::ptr::null_mut();

    if rclsid.is_null() || riid.is_null() {
        return E_NOINTERFACE;
    }

    if *rclsid != CLSID_HUKIIME {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    if !BUILD_LOGGED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        tsf_log(&format!(
            "dll build {} host={}",
            env!("HUKIIME_BUILD_TAG"),
            crate::host_exe_name()
        ));
    }

    tsf_log("DllGetClassObject: creating factory");
    let factory = class_factory::HukiimeClassFactory::new();
    match factory.cast::<IUnknown>() {
        Ok(unk) => { tsf_log("DllGetClassObject: ok"); unk.query(riid, ppv) }
        Err(e) => { tsf_log(&format!("DllGetClassObject: err {e:?}")); e.code() }
    }
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if DLL_REFS.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    match registration::register() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    match registration::unregister() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}
