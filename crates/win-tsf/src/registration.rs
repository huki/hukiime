// Registers / unregisters the hukiime TSF text service in the Windows registry
// and with the TSF Input Processor Profiles API.
//
// Called by DllRegisterServer / DllUnregisterServer (via regsvr32).

#![cfg(windows)]

use crate::{CLSID_HUKIIME, GUID_PROFILE, LANG_ZH_TW};
use windows::{
    core::{Result, GUID, PCWSTR},
    Win32::{
        Foundation::MAX_PATH,
        System::{
            Com::StringFromGUID2,
            LibraryLoader::{
                GetModuleFileNameW, GetModuleHandleExW,
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            },
            Registry::{
                RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
                HKEY_CLASSES_ROOT, KEY_WRITE, REG_SZ,
            },
        },
        UI::TextServices::{
            ITfInputProcessorProfiles,
            CLSID_TF_InputProcessorProfiles,
        },
    },
};

const DISPLAY_NAME: &str = "hukiime";
const DESCRIPTION: &str = "hukiime Traditional Chinese IME";

pub fn register() -> Result<()> {
    crate::tsf_log("register: start");
    let dll_path = match get_dll_path() {
        Ok(p) => { crate::tsf_log(&format!("register: dll_path={p}")); p }
        Err(e) => { crate::tsf_log(&format!("register: get_dll_path err {:?}", e)); return Err(e); }
    };
    if let Err(e) = register_com_server(&dll_path) {
        crate::tsf_log(&format!("register: com_server err {:?}", e));
        return Err(e);
    }
    crate::tsf_log("register: com_server ok");
    if let Err(e) = register_language_profile() {
        crate::tsf_log(&format!("register: lang_profile err {:?}", e));
        return Err(e);
    }
    crate::tsf_log("register: done");
    Ok(())
}

pub fn unregister() -> Result<()> {
    let _ = unregister_language_profile();
    let _ = unregister_com_server();
    Ok(())
}

/// Get the path of this DLL from the OS.
/// Uses GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS so we get the DLL's own path,
/// not the calling process (regsvr32.exe).
fn get_dll_path() -> Result<String> {
    let mut buf = vec![0u16; MAX_PATH as usize];
    unsafe {
        let mut hmod = windows::Win32::Foundation::HMODULE::default();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(get_dll_path as *const () as *const u16),
            &mut hmod,
        )?;
        GetModuleFileNameW(Some(hmod), &mut buf);
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(String::from_utf16_lossy(&buf[..len]))
}

/// Write HKCR\CLSID\{clsid}\InProcServer32 registry entries.
fn register_com_server(dll_path: &str) -> Result<()> {
    let clsid_str = guid_to_string(&CLSID_HUKIIME);
    let key_path = format!("CLSID\\{}", clsid_str);

    unsafe {
        let key_path_w: Vec<u16> = key_path.encode_utf16().chain(Some(0)).collect();
        let mut hkey = Default::default();
        RegCreateKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key_path_w.as_ptr()),
            None, None, Default::default(), KEY_WRITE, None, &mut hkey, None,
        ).ok()?;
        // Default value = display name
        set_reg_sz(hkey, "", DISPLAY_NAME)?;

        // InProcServer32 sub-key
        let subkey: Vec<u16> = "InProcServer32\0".encode_utf16().collect();
        let mut hkey2 = Default::default();
        RegCreateKeyExW(
            hkey,
            PCWSTR(subkey.as_ptr()),
            None, None, Default::default(), KEY_WRITE, None, &mut hkey2, None,
        ).ok()?;
        set_reg_sz(hkey2, "", dll_path)?;
        set_reg_sz(hkey2, "ThreadingModel", "Apartment")?;
        RegCloseKey(hkey2).ok()?;
        RegCloseKey(hkey).ok()?;
    }
    Ok(())
}

fn unregister_com_server() -> Result<()> {
    let clsid_str = guid_to_string(&CLSID_HUKIIME);
    let key_path = format!("CLSID\\{}", clsid_str);
    unsafe {
        let key_path_w: Vec<u16> = key_path.encode_utf16().chain(Some(0)).collect();
        RegDeleteTreeW(HKEY_CLASSES_ROOT, PCWSTR(key_path_w.as_ptr())).ok()?;
    }
    Ok(())
}

/// Register with ITfInputProcessorProfiles so it appears in language settings.
fn register_language_profile() -> Result<()> {
    unsafe {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        let profiles: ITfInputProcessorProfiles = CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER,
        )?;

        let desc: Vec<u16> = DESCRIPTION.encode_utf16().collect();
        profiles.Register(&CLSID_HUKIIME)?;
        profiles.AddLanguageProfile(
            &CLSID_HUKIIME,
            LANG_ZH_TW,
            &GUID_PROFILE,
            &desc,
            &[],
            0,
        )?;
    }
    Ok(())
}

fn unregister_language_profile() -> Result<()> {
    unsafe {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        let profiles: ITfInputProcessorProfiles = CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER,
        )?;
        profiles.Unregister(&CLSID_HUKIIME)?;
    }
    Ok(())
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn guid_to_string(guid: &GUID) -> String {
    let mut buf = vec![0u16; 40];
    unsafe { StringFromGUID2(guid, &mut buf); }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

unsafe fn set_reg_sz(hkey: windows::Win32::System::Registry::HKEY, name: &str, value: &str) -> Result<()> {
    let name_w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let value_w: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let value_bytes = std::slice::from_raw_parts(
        value_w.as_ptr() as *const u8,
        value_w.len() * 2,
    );
    RegSetValueExW(
        hkey,
        PCWSTR(name_w.as_ptr()),
        None,
        REG_SZ,
        Some(value_bytes),
    ).ok()?;
    Ok(())
}
