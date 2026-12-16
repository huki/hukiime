// Registers / unregisters the hukiime TSF text service in the Windows registry
// and with the TSF Input Processor Profiles API.
//
// Called by DllRegisterServer / DllUnregisterServer (via regsvr32).

#![cfg(windows)]

use crate::{CLSID_HUKIIME, GUID_PROFILE, LANG_ZH_TW};
use windows::{
    core::{Result, GUID, PCWSTR},
    Win32::{
        Foundation::{HMODULE, MAX_PATH},
        System::{
            Com::StringFromGUID2,
            LibraryLoader::{
                GetModuleFileNameW, GetModuleHandleExW,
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
    let path = get_dll_path()?;
    crate::tsf_log(&format!("register: dll path = {path}"));
    register_com_server(&path)?;
    crate::tsf_log("register: com server ok");
    register_language_profile()?;
    crate::tsf_log("register: language profile ok");
    Ok(())
}

pub fn unregister() -> Result<()> {
    let _ = unregister_language_profile();
    let _ = unregister_com_server();
    Ok(())
}

/// Get the path of this DLL by looking up "win_tsf.dll" in the process module list.
fn get_dll_path() -> Result<String> {
    let name: Vec<u16> = "win_tsf.dll\0".encode_utf16().collect();
    let mut hmod = HMODULE::default();
    let mut buf = vec![0u16; MAX_PATH as usize];
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(name.as_ptr()),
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
    // DllRegisterServer must not assume the host (regsvr32) initialized COM
    // on this thread. coinit.is_ok() is true only when WE initialized it,
    // so only then we CoUninitialize (the profiles object is already
    // dropped inside register_profile_com, before this call).
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        let coinit = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = register_profile_com();
        if coinit.is_ok() {
            CoUninitialize();
        }
        result
    }
}

fn register_profile_com() -> Result<()> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    crate::tsf_log("register: profiles: CoCreateInstance begin");
    let profiles: ITfInputProcessorProfiles = unsafe {
        CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
    }?;
    crate::tsf_log("register: profiles: CoCreateInstance ok");

    unsafe {
        if let Err(e) = profiles.Register(&CLSID_HUKIIME) {
            crate::tsf_log(&format!("register: profiles: Register failed {e:?}"));
            return Err(e);
        }
    }
    crate::tsf_log("register: profiles: Register ok");

    // NUL-terminate the buffer, but pass the length WITHOUT the NUL: some
    // msctf paths use SysAllocStringLen(p, cch), others use wcslen. This
    // buffer is correct for both.
    let mut desc: Vec<u16> = DESCRIPTION.encode_utf16().collect();
    let cch_desc = desc.len() as u32;
    desc.push(0);
    // Direct vtable call: msctf.h takes (pchDesc, cchDesc, pchIconFile,
    // cchFile, uIconIndex) and documents pchIconFile as NULL when unused.
    // The convenience wrapper takes &[u16] slices, and an empty slice's
    // as_ptr() is NOT NULL: regsvr32 died with 0xC0000005 on CI when the
    // old code passed &[] there. A real NULL pointer follows the header.
    unsafe {
        let v = windows::core::Interface::vtable(&profiles);
        let hr = (v.AddLanguageProfile)(
            windows::core::Interface::as_raw(&profiles),
            &CLSID_HUKIIME,
            LANG_ZH_TW,
            &GUID_PROFILE,
            windows::core::PCWSTR::from_raw(desc.as_ptr()),
            cch_desc,
            windows::core::PCWSTR::null(),
            0,
            0,
        );
        if let Err(e) = hr.ok() {
            crate::tsf_log(&format!("register: profiles: AddLanguageProfile failed {e:?}"));
            return Err(e);
        }
    }
    crate::tsf_log("register: profiles: AddLanguageProfile ok");
    Ok(())
}

fn unregister_language_profile() -> Result<()> {
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        let coinit = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = unregister_profile_com();
        if coinit.is_ok() {
            CoUninitialize();
        }
        result
    }
}

fn unregister_profile_com() -> Result<()> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    unsafe {
        let profiles: ITfInputProcessorProfiles = CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER,
        )?;
        profiles.Unregister(&CLSID_HUKIIME)
    }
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
