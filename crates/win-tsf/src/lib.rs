// hukiime Windows TSF adapter
// Implements ITfTextInputProcessor + ITfKeyEventSink as a COM in-process server (DLL).
//
// Build: cargo build --target x86_64-pc-windows-msvc --release -p win-tsf
// Install: regsvr32 win_tsf.dll
// Uninstall: regsvr32 /u win_tsf.dll

#![cfg(windows)]
#![allow(non_snake_case, clippy::missing_safety_doc)]

mod candidate_window;
mod class_factory;
mod registration;
mod socket;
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
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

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

    tsf_log("DllGetClassObject: creating factory");
    let factory = class_factory::HukiimeClassFactory::new();
    match factory.cast::<IUnknown>() {
        Ok(unk) => { tsf_log("DllGetClassObject: ok"); unk.query(riid, ppv) }
        Err(e) => { tsf_log(&format!("DllGetClassObject: err {:?}", e)); e.code() }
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
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    msgbox("step 1: before register");
    let _ = registration::register();
    msgbox("step 2: after register");
    S_OK
}

unsafe fn msgbox(msg: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK};
    let text: Vec<u16> = msg.encode_utf16().chain(Some(0)).collect();
    let cap: Vec<u16> = "hukiime\0".encode_utf16().collect();
    let _ = MessageBoxW(None,
        windows::core::PCWSTR(text.as_ptr()),
        windows::core::PCWSTR(cap.as_ptr()),
        MB_OK);
}

#[no_mangle]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    match registration::unregister() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}
