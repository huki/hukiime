#![cfg(windows)]

use crate::{dll_add_ref, dll_release, text_service::HukiimeTextService};
use windows::{
    core::{implement, ComObject, IUnknown, IUnknown_Vtbl, Interface, Result, GUID, HRESULT},
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_NOINTERFACE, S_OK},
        System::Com::{IClassFactory, IClassFactory_Impl},
    },
};

#[implement(IClassFactory)]
pub struct HukiimeClassFactory;

impl HukiimeClassFactory {
    pub fn new() -> ComObject<Self> {
        ComObject::new(Self)
    }
}

impl IClassFactory_Impl for HukiimeClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut std::ffi::c_void,
    ) -> Result<()> {
        unsafe {
            if ppvobject.is_null() {
                return Err(windows::core::Error::from(E_NOINTERFACE));
            }
            *ppvobject = std::ptr::null_mut();

            if punkouter.is_some() {
                return Err(windows::core::Error::from(CLASS_E_NOAGGREGATION));
            }

            let service = HukiimeTextService::new();
            service.query(riid, ppvobject).ok()
        }
    }

    fn LockServer(&self, flock: windows::Win32::Foundation::BOOL) -> Result<()> {
        if flock.as_bool() {
            dll_add_ref();
        } else {
            dll_release();
        }
        Ok(())
    }
}
