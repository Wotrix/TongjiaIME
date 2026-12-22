mod display_attr;
mod edit_session;
mod game_guard;
mod guard;
mod guids;
mod langbar;
mod registration;
mod text_service;
mod ui_element;

use guard::{guard_com, guard_com_err, guard_hresult, guard_value};
use guids::CLSID_TONGJIA_RUST_TIP;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use text_service::TongjiaTextService;
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, HINSTANCE, HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_core::{implement, BOOL, GUID, HRESULT, IUnknown, Interface};

static DLL_HMODULE: AtomicIsize = AtomicIsize::new(0);
static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);

pub fn dll_add_ref() {
    DLL_REF_COUNT.fetch_add(1, Ordering::SeqCst);
}

pub fn dll_release() {
    let _ = DLL_REF_COUNT.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
        Some(v.saturating_sub(1))
    });
}

pub fn dll_hinstance() -> HINSTANCE {
    HINSTANCE(DLL_HMODULE.load(Ordering::SeqCst) as *mut c_void)
}

pub fn module_dir() -> Option<PathBuf> {
    let raw = DLL_HMODULE.load(Ordering::SeqCst);
    if raw == 0 {
        return None;
    }
    let hmod = HMODULE(raw as *mut c_void);
    let mut buf = vec![0u16; 4096];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    if len == 0 {
        return None;
    }
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    p.parent().map(|d| d.to_path_buf())
}

#[implement(IClassFactory)]
struct TongjiaClassFactory;

impl TongjiaClassFactory {
    fn create() -> IClassFactory {
        dll_add_ref();
        Self.into()
    }
}

impl Drop for TongjiaClassFactory {
    fn drop(&mut self) {
        guard_value("TongjiaClassFactory::drop", (), || {
            dll_release();
        });
    }
}

impl IClassFactory_Impl for TongjiaClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: windows_core::Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        guard_com_err(
            "IClassFactory::CreateInstance",
            windows::Win32::Foundation::E_FAIL,
            || {
                if ppvobject.is_null() || riid.is_null() {
                    return Err(windows::Win32::Foundation::E_POINTER.into());
                }
                unsafe {
                    *ppvobject = std::ptr::null_mut();
                }
                if punkouter.is_some() {
                    return Err(CLASS_E_NOAGGREGATION.into());
                }
                let tip = TongjiaTextService::create();
                let hr = unsafe { tip.query(&*riid, ppvobject) };
                hr.ok()
            },
        )
    }

    fn LockServer(&self, flock: BOOL) -> windows_core::Result<()> {
        guard_com("IClassFactory::LockServer", (), || {
            if flock.as_bool() {
                dll_add_ref();
            } else {
                dll_release();
            }
            Ok(())
        })
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hinst: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    guard_value("DllMain", BOOL(1), || {
        if reason == DLL_PROCESS_ATTACH {
            DLL_HMODULE.store(hinst.0 as isize, Ordering::SeqCst);
        }
        BOOL(1)
    })
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard_hresult("DllGetClassObject", || {
        if ppv.is_null() || rclsid.is_null() || riid.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        if *rclsid != CLSID_TONGJIA_RUST_TIP {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = TongjiaClassFactory::create();
        factory.query(&*riid, ppv)
    })
}

#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    guard_hresult("DllCanUnloadNow", || {
        if DLL_REF_COUNT.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
}

#[no_mangle]
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    guard_hresult("DllRegisterServer", || {
        let hmod = HMODULE(DLL_HMODULE.load(Ordering::SeqCst) as *mut c_void);
        registration::register_server(hmod)
    })
}

#[no_mangle]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    guard_hresult("DllUnregisterServer", || registration::unregister_server())
}
