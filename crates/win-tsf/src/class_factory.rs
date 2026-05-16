#![cfg(windows)]

use crate::{dll_add_ref, dll_release, text_service::HukiimeTextService};
use windows::{
    core::{implement, ComObject, IUnknown, Interface, Ref, Result, BOOL, GUID},
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_NOINTERFACE},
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
        punkouter: Ref<'_, windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut std::ffi::c_void,
    ) -> Result<()> {
        unsafe {
            if ppvobject.is_null() {
                return Err(windows::core::Error::from(E_NOINTERFACE));
            }
            *ppvobject = std::ptr::null_mut();

            if !punkouter.is_null() {
                return Err(windows::core::Error::from(CLASS_E_NOAGGREGATION));
            }

            crate::tsf_log("CreateInstance: creating text service");
            let service = HukiimeTextService::new();
            match service.cast::<IUnknown>() {
                Ok(unk) => {
                    crate::tsf_log("CreateInstance: ok");
                    unk.query(riid, ppvobject).ok()
                }
                Err(e) => {
                    crate::tsf_log(&format!("CreateInstance: err {:?}", e));
                    Err(e)
                }
            }
        }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            dll_add_ref();
        } else {
            dll_release();
        }
        Ok(())
    }
}
