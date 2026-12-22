use crate::guids::*;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    HKEY_LOCAL_MACHINE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, ITfCategoryMgr,
    ITfInputProcessorProfileMgr, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER, GUID_TFCAT_TIPCAP_COMLESS,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT, GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    GUID_TFCAT_TIPCAP_SECUREMODE, GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED, GUID_TFCAT_TIP_KEYBOARD,
};
use windows_core::{GUID, HRESULT, PCWSTR};

/// 经 Windows 11 实机验证的标准 TSF 能力类别
const TIP_CATEGORIES: &[GUID] = &[
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_COMLESS,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    GUID_TFCAT_TIPCAP_IME,
];

/// Windows 11 `ITfCategoryMgr::RegisterCategory` 对以下 2 个系统托盘/现代指示器类别存在静默漏写，
/// 与旧版实机验证一致，直接双向写入 HKLM 注册表，保证任务栏「中/英 + 紫色 Logo」双槽位立即亮起。
const DIRECT_WRITE_CATEGORIES: &[GUID] = &[
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
];

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn guid_brace_string(g: &GUID) -> String {
    format!("{{{g:?}}}")
}

fn get_module_path(hmod: HMODULE) -> windows_core::Result<String> {
    let mut buf = vec![0u16; 4096];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    if len == 0 {
        return Err(windows_core::Error::from_thread());
    }
    Ok(String::from_utf16_lossy(&buf[..len]))
}

unsafe fn set_reg_sz_root(
    root: HKEY,
    subkey: &str,
    name: Option<&str>,
    value: &str,
) -> windows_core::Result<()> {
    let wide_sub = to_wide(subkey);
    let mut hkey = HKEY::default();
    let status = RegCreateKeyExW(
        root,
        PCWSTR(wide_sub.as_ptr()),
        Some(0),
        PCWSTR::null(),
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        None,
        &mut hkey,
        None,
    );
    status.ok()?;

    let wide_val = to_wide(value);
    let byte_slice =
        std::slice::from_raw_parts(wide_val.as_ptr() as *const u8, wide_val.len() * 2);
    let wide_name = name.map(to_wide);
    let name_ptr = wide_name
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    let res = RegSetValueExW(hkey, name_ptr, Some(0), REG_SZ, Some(byte_slice));
    let _ = RegCloseKey(hkey);
    res.ok()?;
    Ok(())
}

unsafe fn set_reg_sz(subkey: &str, name: Option<&str>, value: &str) -> windows_core::Result<()> {
    set_reg_sz_root(HKEY_CLASSES_ROOT, subkey, name, value)
}

unsafe fn write_category_directly(cat: &GUID) {
    let clsid = guid_brace_string(&CLSID_TONGJIA_RUST_TIP);
    let cat_str = guid_brace_string(cat);
    let cat_path = format!(
        "SOFTWARE\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Category\\{cat_str}\\{clsid}"
    );
    let item_path = format!(
        "SOFTWARE\\Microsoft\\CTF\\TIP\\{clsid}\\Category\\Item\\{clsid}\\{cat_str}"
    );
    let _ = set_reg_sz_root(HKEY_LOCAL_MACHINE, &cat_path, None, "");
    let _ = set_reg_sz_root(HKEY_LOCAL_MACHINE, &item_path, None, "");
}

pub unsafe fn register_server(hmod: HMODULE) -> HRESULT {
    let dll_path = match get_module_path(hmod) {
        Ok(p) => p,
        Err(e) => return e.code(),
    };
    let clsid_str = guid_brace_string(&CLSID_TONGJIA_RUST_TIP);
    let clsid_key = format!("CLSID\\{clsid_str}");
    let inproc_key = format!("CLSID\\{clsid_str}\\InprocServer32");

    if let Err(e) = set_reg_sz(&clsid_key, None, SERVICE_DESC) {
        return e.code();
    }
    if let Err(e) = set_reg_sz(&inproc_key, None, &dll_path) {
        return e.code();
    }
    if let Err(e) = set_reg_sz(&inproc_key, Some("ThreadingModel"), "Apartment") {
        return e.code();
    }

    let hr_com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let need_uninit = hr_com.is_ok();

    let res = register_tsf_profile_and_categories(&dll_path);

    if need_uninit {
        CoUninitialize();
    }
    match res {
        Ok(()) => HRESULT(0),
        Err(e) => e.code(),
    }
}

unsafe fn register_tsf_profile_and_categories(dll_path: &str) -> windows_core::Result<()> {
    let profile_mgr: ITfInputProcessorProfileMgr =
        CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;

    let desc_wide = to_wide(PROFILE_NAME);
    let icon_wide = to_wide(dll_path);
    // RegisterProfile 传入不含 NUL 结尾的切片长度
    profile_mgr.RegisterProfile(
        &CLSID_TONGJIA_RUST_TIP,
        LANGID_ZH_CN,
        &GUID_TONGJIA_RUST_PROFILE,
        &desc_wide[..desc_wide.len() - 1],
        &icon_wide[..icon_wide.len() - 1],
        0,
        windows::Win32::UI::Input::KeyboardAndMouse::HKL::default(),
        0,
        true,
        0,
    )?;

    let cat_mgr: ITfCategoryMgr =
        CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
    for cat in TIP_CATEGORIES {
        cat_mgr.RegisterCategory(&CLSID_TONGJIA_RUST_TIP, cat, &CLSID_TONGJIA_RUST_TIP)?;
    }
    for cat in DIRECT_WRITE_CATEGORIES {
        let _ = cat_mgr.RegisterCategory(&CLSID_TONGJIA_RUST_TIP, cat, &CLSID_TONGJIA_RUST_TIP);
        write_category_directly(cat);
    }
    Ok(())
}

pub unsafe fn unregister_server() -> HRESULT {
    let hr_com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let need_uninit = hr_com.is_ok();

    if let Ok(cat_mgr) =
        CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
    {
        for cat in TIP_CATEGORIES.iter().chain(DIRECT_WRITE_CATEGORIES.iter()) {
            let _ =
                cat_mgr.UnregisterCategory(&CLSID_TONGJIA_RUST_TIP, cat, &CLSID_TONGJIA_RUST_TIP);
        }
    }
    if let Ok(profile_mgr) = CoCreateInstance::<_, ITfInputProcessorProfileMgr>(
        &CLSID_TF_InputProcessorProfiles,
        None,
        CLSCTX_INPROC_SERVER,
    ) {
        let _ = profile_mgr.UnregisterProfile(
            &CLSID_TONGJIA_RUST_TIP,
            LANGID_ZH_CN,
            &GUID_TONGJIA_RUST_PROFILE,
            0,
        );
    }

    if need_uninit {
        CoUninitialize();
    }

    let clsid_str = guid_brace_string(&CLSID_TONGJIA_RUST_TIP);
    let clsid_key = format!("CLSID\\{clsid_str}");
    let wide = to_wide(&clsid_key);
    let _ = RegDeleteTreeW(HKEY_CLASSES_ROOT, PCWSTR(wide.as_ptr()));
    let tip_key = format!("SOFTWARE\\Microsoft\\CTF\\TIP\\{clsid_str}");
    let wide_tip = to_wide(&tip_key);
    let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(wide_tip.as_ptr()));
    HRESULT(0)
}
