//! Settings must keep their own taskbar group even when launched by a packaged host.
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, PROPERTYKEY};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
    PKEY_AppUserModel_RelaunchDisplayNameResource, PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantChangeType, PROPVARIANT, PVCHF_DEFAULT,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

const APP_ID: &str = "Tongjia.IME.Settings";
const NAME: &str = "桐家输入法设置";

pub fn init_process() {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID));
    }
}

fn set_string(store: &IPropertyStore, key: &PROPERTYKEY, text: &str) -> windows::core::Result<()> {
    // From<&str> produces VT_BSTR. Shell string properties require VT_LPWSTR.
    let mut value = PROPVARIANT::default();
    unsafe {
        PropVariantChangeType(
            &mut value,
            &PROPVARIANT::from(text),
            PVCHF_DEFAULT,
            VT_LPWSTR,
        )?;
        store.SetValue(key, &value)
    }
}

pub fn attach(hwnd: HWND) -> windows::core::Result<()> {
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
    // Explorer reads the relaunch metadata when the window ID is first set.
    if let Ok(exe) = std::env::current_exe() {
        let exe = exe.display();
        let _ = set_string(
            &store,
            &PKEY_AppUserModel_RelaunchCommand,
            &format!("\"{exe}\""),
        );
        let _ = set_string(&store, &PKEY_AppUserModel_RelaunchDisplayNameResource, NAME);
        let _ = set_string(
            &store,
            &PKEY_AppUserModel_RelaunchIconResource,
            &format!("{exe},-{}", super::IDI_TONGJIA_APP),
        );
    }
    // A process ID alone cannot override the inherited package group.
    set_string(&store, &PKEY_AppUserModel_ID, APP_ID)
}

pub fn detach(hwnd: HWND) {
    unsafe {
        if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) {
            for key in [
                PKEY_AppUserModel_ID,
                PKEY_AppUserModel_RelaunchCommand,
                PKEY_AppUserModel_RelaunchDisplayNameResource,
                PKEY_AppUserModel_RelaunchIconResource,
            ] {
                let _ = store.SetValue(&key, &PROPVARIANT::default());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows::core::w;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Variant::VT_EMPTY;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};

    #[test]
    fn settings_window_overrides_inherited_group_and_matches_shortcut() {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let hwnd = HWND(CreateWindowExW(
                0,
                w!("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!hwnd.0.is_null());
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).unwrap();
            attach(hwnd).unwrap();
            let exe = std::env::current_exe().unwrap();
            let values = [
                (PKEY_AppUserModel_ID, APP_ID.to_owned()),
                (
                    PKEY_AppUserModel_RelaunchDisplayNameResource,
                    NAME.to_owned(),
                ),
                (
                    PKEY_AppUserModel_RelaunchCommand,
                    format!("\"{}\"", exe.display()),
                ),
                (
                    PKEY_AppUserModel_RelaunchIconResource,
                    format!("{},-100", exe.display()),
                ),
            ];
            for (key, expected) in &values {
                let value = store.GetValue(key).unwrap();
                assert_eq!(value.Anonymous.Anonymous.vt, VT_LPWSTR);
                assert_eq!(
                    &value
                        .Anonymous
                        .Anonymous
                        .Anonymous
                        .pwszVal
                        .to_string()
                        .unwrap(),
                    expected
                );
            }
            assert!(include_str!("../../../scripts/installer/tongjia.iss")
                .lines()
                .any(|line| line.contains("tj-settings.exe")
                    && line.contains(&format!("AppUserModelID: \"{APP_ID}\""))));
            detach(hwnd);
            for (key, _) in &values {
                assert_eq!(
                    store.GetValue(key).unwrap().Anonymous.Anonymous.vt,
                    VT_EMPTY
                );
            }
            drop(store);
            DestroyWindow(hwnd.0);
            CoUninitialize();
        }
    }
}
