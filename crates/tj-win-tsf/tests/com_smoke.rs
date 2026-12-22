//! 真机 COM ABI 冒烟测试：通过 LoadLibraryW 真实加载 Release 构建的 tj_win_tsf.dll，
//! 校验 4 个 COM 导出函数、IClassFactory、5 大 TSF 接口 QI 及 DllCanUnloadNow 引用计数归零。

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows::Win32::Foundation::{FreeLibrary, HMODULE, S_FALSE, S_OK};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::TextServices::{
    ITfCompositionSink, ITfKeyEventSink, ITfTextInputProcessor, ITfTextInputProcessorEx,
    ITfThreadMgrEventSink,
};
use windows_core::{GUID, HRESULT, Interface, PCSTR, PCWSTR};

const CLSID_TONGJIA_RUST_TIP: GUID = GUID::from_u128(0x8a74c3e1_9b52_4f8a_a1d6_3e92c7b41058);

type FnDllGetClassObject =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type FnDllCanUnloadNow = unsafe extern "system" fn() -> HRESULT;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn find_tsf_dll() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target"));
    let release = target.join("release").join("tj_win_tsf.dll");
    if release.exists() {
        return release;
    }
    target.join("debug").join("tj_win_tsf.dll")
}

#[test]
fn test_tsf_dll_com_exports_and_interfaces() {
    let dll_path = find_tsf_dll();
    if !dll_path.exists() {
        eprintln!("skipping com_smoke: {:?} not built yet", dll_path);
        return;
    }

    unsafe {
        let wide = to_wide(&dll_path.to_string_lossy());
        let hmod: HMODULE = LoadLibraryW(PCWSTR(wide.as_ptr())).expect("LoadLibraryW failed");

        // 1. 校验 4 个标准 COM / regsvr32 导出符号全部存在
        let p_get_cls = GetProcAddress(hmod, PCSTR(b"DllGetClassObject\0".as_ptr()))
            .expect("missing DllGetClassObject");
        let p_can_unload = GetProcAddress(hmod, PCSTR(b"DllCanUnloadNow\0".as_ptr()))
            .expect("missing DllCanUnloadNow");
        assert!(
            GetProcAddress(hmod, PCSTR(b"DllRegisterServer\0".as_ptr())).is_some(),
            "missing DllRegisterServer"
        );
        assert!(
            GetProcAddress(hmod, PCSTR(b"DllUnregisterServer\0".as_ptr())).is_some(),
            "missing DllUnregisterServer"
        );

        let dll_get_class_object: FnDllGetClassObject = std::mem::transmute(p_get_cls);
        let dll_can_unload_now: FnDllCanUnloadNow = std::mem::transmute(p_can_unload);

        assert_eq!(dll_can_unload_now(), S_OK, "initial refcount must be 0");

        // 2. 通过 DllGetClassObject 获取 IClassFactory
        let mut raw_factory: *mut c_void = std::ptr::null_mut();
        let hr = dll_get_class_object(
            &CLSID_TONGJIA_RUST_TIP,
            &IClassFactory::IID,
            &mut raw_factory,
        );
        assert!(hr.is_ok(), "DllGetClassObject failed: {:?}", hr);
        assert!(!raw_factory.is_null());
        let factory = IClassFactory::from_raw(raw_factory);

        // 3. 通过 IClassFactory::CreateInstance 实例化核心 TIP 对象并验证全部 5 个接口
        {
            let tip_ex: ITfTextInputProcessorEx = factory
                .CreateInstance(None)
                .expect("CreateInstance(ITfTextInputProcessorEx) failed");
            let _tip: ITfTextInputProcessor =
                tip_ex.cast().expect("QI ITfTextInputProcessor failed");
            let _key_sink: ITfKeyEventSink = tip_ex.cast().expect("QI ITfKeyEventSink failed");
            let _tm_sink: ITfThreadMgrEventSink =
                tip_ex.cast().expect("QI ITfThreadMgrEventSink failed");
            let _comp_sink: ITfCompositionSink =
                tip_ex.cast().expect("QI ITfCompositionSink failed");

            // 活跃实例存在期间，DllCanUnloadNow 必须返回 S_FALSE
            assert_eq!(
                dll_can_unload_now(),
                S_FALSE,
                "DllCanUnloadNow must be S_FALSE while TIP is alive"
            );
        }

        // 4. 所有 TIP 实例释放后，引用计数必须精准归零
        drop(factory);
        assert_eq!(
            dll_can_unload_now(),
            S_OK,
            "DllCanUnloadNow must return S_OK after TIP drop"
        );

        let _ = FreeLibrary(hmod);
    }
}

/// 真机崩溃隔离验证：在独立子进程中加载真实 tj_win_tsf.dll，并通过环境变量在
/// `ITfKeyEventSink::OnTestKeyDown` 按键入口故意注入 panic，验证：
/// 1. 宿主进程不会 abort 闪退；
/// 2. COM 边界安全拦截 panic 并返回 `Ok(BOOL(0))` 放行原始按键；
/// 3. 崩溃日志文件记录了触发站点，省略 panic 载荷和宿主名称。
#[test]
fn test_tsf_panic_isolation_does_not_abort_host() {
    let dll_path = find_tsf_dll();
    if !dll_path.exists() {
        eprintln!("skipping panic isolation test: {:?} not built yet", dll_path);
        return;
    }

    let log_path = std::env::temp_dir().join(format!(
        "tj_tsf_crash_probe_{}.log",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log_path);

    let exe = std::env::current_exe().expect("current_exe");
    let output = std::process::Command::new(exe)
        .args(["--exact", "tsf_panic_isolation_probe_child", "--ignored", "--nocapture"])
        .env("TJ_TSF_TEST_PANIC_SITE", "OnTestKeyDown")
        .env("TJ_TSF_CRASH_LOG", &log_path)
        .output()
        .expect("spawn child probe process");

    assert!(
        output.status.success(),
        "host child process aborted/failed when TSF OnTestKeyDown panicked!\nstatus={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let log_text = std::fs::read_to_string(&log_path).expect("crash log must be written");
    assert!(
        log_text.contains("[site=OnTestKeyDown]") && log_text.contains("caught panic")
            && !log_text.contains("synthetic TSF isolation probe") && !log_text.contains("[host="),
        "unexpected crash log contents: {log_text}"
    );
    let _ = std::fs::remove_file(&log_path);
}

#[test]
#[ignore = "invoked by test_tsf_panic_isolation_does_not_abort_host in isolated child process"]
fn tsf_panic_isolation_probe_child() {
    let dll_path = find_tsf_dll();
    unsafe {
        let wide = to_wide(&dll_path.to_string_lossy());
        let hmod: HMODULE = LoadLibraryW(PCWSTR(wide.as_ptr())).expect("LoadLibraryW failed");
        let p_get_cls = GetProcAddress(hmod, PCSTR(b"DllGetClassObject\0".as_ptr()))
            .expect("missing DllGetClassObject");
        let dll_get_class_object: FnDllGetClassObject = std::mem::transmute(p_get_cls);

        let mut raw_factory: *mut c_void = std::ptr::null_mut();
        let hr = dll_get_class_object(
            &CLSID_TONGJIA_RUST_TIP,
            &IClassFactory::IID,
            &mut raw_factory,
        );
        assert!(hr.is_ok(), "DllGetClassObject failed: {:?}", hr);
        let factory = IClassFactory::from_raw(raw_factory);
        let tip_ex: ITfTextInputProcessorEx = factory
            .CreateInstance(None)
            .expect("CreateInstance failed");
        let key_sink: ITfKeyEventSink = tip_ex.cast().expect("QI ITfKeyEventSink failed");

        let eaten = key_sink
            .OnTestKeyDown(
                None,
                windows::Win32::Foundation::WPARAM(0x41),
                windows::Win32::Foundation::LPARAM(0),
            )
            .expect("OnTestKeyDown must not propagate panic or error");
        assert!(
            !eaten.as_bool(),
            "OnTestKeyDown must safely pass through key (FALSE) when panic is caught"
        );

        drop(key_sink);
        drop(tip_ex);
        drop(factory);
        let _ = FreeLibrary(hmod);
    }
}
