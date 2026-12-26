#![windows_subsystem = "windows"]

//! 桐家输入法 · 独立按需 WebView2 设置中心（tj-settings.exe）
//! - 仅在打开设置时按需运行；关闭窗口即进程退出，WebView2 内存 100% 释放
//! - 平时后台打字由 tj-win-svc.exe 极简常驻（~1.7 MB），完全不加载浏览器运行时
//! - 通过 Named Pipe (`IpcRequest::SettingsRpc`) 与主服务实时同步配置、试打、常用语与词库

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::{mpsc, Arc, Mutex};
use tj_ipc::{IpcRequest, PipeClient, PIPE_NAME};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, COREWEBVIEW2_COLOR, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
};
use webview2_com::{
    CoTaskMemPWSTR, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, WebMessageReceivedEventHandler,
};
use windows::core::{Interface, HSTRING, PCWSTR as WinPcwstr, PWSTR};
use windows::Win32::Foundation::{E_POINTER, HWND as WinHwnd, RECT as WinRect};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, FillRect, GetMonitorInfoW, GetStockObject, InvalidateRect,
    MonitorFromPoint, BLACK_BRUSH, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetAncestor,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, KillTimer, LoadCursorW, LoadImageW, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageTimeoutW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, GA_ROOT, GWLP_USERDATA, HICON, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
    IMAGE_ICON, LR_DEFAULTCOLOR, MB_ICONWARNING, MB_OK, MSG, SMTO_ABORTIFHUNG, SM_CXSCREEN,
    SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COPYDATA,
    WM_DESTROY, WM_ERASEBKGND, WM_NCLBUTTONDOWN, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};

const SETTINGS_WND_CLASS: &str = "TongjiaSettingsWebViewWndV1";
const INPUT_PANEL_WND_CLASS: &str = "TongjiaInputPanelWebViewWndV1";
const CLIPBOARD_PANEL_WND_CLASS: &str = "TongjiaClipboardWebViewWndV1";
const PANEL_COPYDATA_MAGIC: usize = 0x544A_504E;
const WM_APP_RPC_DONE: u32 = WM_APP + 1;
const WM_PANEL_FORCE_QUIT: u32 = WM_APP + 2;
const WM_PANEL_REFOCUS: u32 = WM_APP + 3;
const WM_PANEL_DEFERRED_CMD: u32 = WM_APP + 4;
const WM_PANEL_DEFERRED_HIDE: u32 = WM_APP + 5;
const TIMER_SHOW_FALLBACK: usize = 1;
const TIMER_IDLE_EXIT: usize = 2;
const PANEL_IDLE_EXIT_MS: u32 = 300_000; // 5 分钟未使用自动退出释放 WebView2 内存
const IDI_TONGJIA_APP: u16 = 100;
const DWMWCP_ROUND: u32 = 2;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMSBT_NONE: u32 = 1;
const DWMSBT_TRANSIENTWINDOW: u32 = 3; // Win11 原生 Acrylic 实时亚克力毛玻璃（拖动实时透视背景变化）
const WIN_W_DP: i32 = 960;
const WIN_H_DP: i32 = 660;
const PANEL_W_DP: i32 = 456;
const PANEL_H_DP: i32 = 528;
const CLIPBOARD_W_DP: i32 = 456;
const CLIPBOARD_H_DP: i32 = 528;

const UI_HTML: &str = include_str!("../ui/index.html");
const INPUT_PANEL_HTML: &str = include_str!("../ui/input_panel.html");
const CLIPBOARD_PANEL_HTML: &str = include_str!("../ui/clipboard_panel.html");

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[inline]
fn dp(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi as i64) + 48) as i32 / 96
}

fn is_system_light_theme() -> bool {
    unsafe {
        let mut val: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let sub = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let key = to_wide("AppsUseLightTheme");
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            key.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut val as *mut u32 as *mut _,
            &mut size,
        );
        if status == 0 {
            val != 0
        } else {
            true
        }
    }
}

fn webview_data_dir(is_panel: bool, is_clipboard: bool) -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let leaf = if is_clipboard {
        "WebView2CacheClipboard"
    } else if is_panel {
        "WebView2CachePanel"
    } else {
        "WebView2Cache"
    };
    let dir = base.join("Tongjia").join(leaf);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

struct HostState {
    controller: Rc<RefCell<Option<ICoreWebView2Controller>>>,
    webview: Rc<RefCell<Option<ICoreWebView2>>>,
    rpc_results: Arc<Mutex<VecDeque<(u64, String)>>>,
    pending_panel_cmd: RefCell<Option<PanelCommand>>,
    light: bool,
    is_panel: bool,
    is_clipboard: bool,
    pinned_stay_open: bool,
    backdrop_solid: bool,
    visible: bool,
    shown_at: std::time::Instant,
    keep_open_until: Option<std::time::Instant>,
}

/// 统一设置 Win11 原生 Acrylic 实时毛玻璃 + 浅/深色边框；
/// `kick_acrylic = true` 用于窗口 `ShowWindow` 变为可见后，先切一次 `DWMSBT_NONE` 再设回
/// `DWMSBT_TRANSIENTWINDOW` 并触发 `SWP_FRAMECHANGED`，确保冷启动第一帧立刻挂起真实实时模糊
/// （无需像以前那样切换深浅色才激活）。
unsafe fn apply_window_backdrop(
    hwnd: HWND,
    light: bool,
    is_panel: bool,
    solid: bool,
    kick_acrylic: bool,
) {
    let dark_flag: i32 = if light { 0 } else { 1 };
    let border_col = if is_panel {
        if light {
            rgb(218, 222, 234)
        } else {
            rgb(68, 72, 92)
        }
    } else if light {
        rgb(220, 224, 236)
    } else {
        rgb(62, 66, 84)
    };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR as u32,
        &border_col as *const COLORREF as *const _,
        std::mem::size_of::<COLORREF>() as u32,
    );

    let margins = if solid {
        MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 0,
        }
    } else {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

    if kick_acrylic && !solid {
        // 先切换一次深浅标记与 Backdrop，迫使 Win11 DWM 在可见窗体上立刻重建实时 Acrylic 合成层
        let flip_dark: i32 = if light { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &flip_dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let none_bd = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &none_bd as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }

    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
        &dark_flag as *const i32 as *const _,
        std::mem::size_of::<i32>() as u32,
    );
    let backdrop = if solid {
        DWMSBT_NONE
    } else {
        DWMSBT_TRANSIENTWINDOW
    };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        &backdrop as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
    let _ = SetWindowPos(
        hwnd,
        null_mut(),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    );
    InvalidateRect(hwnd, null(), 1);
}

#[derive(Debug, Serialize, Deserialize)]
struct PanelCommand {
    action: String,
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    target_hwnd: Option<isize>,
}

unsafe fn compute_panel_rect(
    hwnd: HWND,
    anchor_x: Option<i32>,
    anchor_y: Option<i32>,
    is_clipboard: bool,
) -> (i32, i32, i32, i32) {
    let (ax, ay) = match (anchor_x, anchor_y) {
        (Some(px), Some(py)) if px != 0 || py != 0 => (px, py),
        _ => {
            let mut pt = POINT { x: 400, y: 300 };
            GetCursorPos(&mut pt);
            (pt.x, pt.y + 14)
        }
    };
    let mon = MonitorFromPoint(POINT { x: ax, y: ay }, MONITOR_DEFAULTTONEAREST);
    // 严格按锚点所在显示器的有效 DPI 计算像素宽高，解决多屏不同缩放下错位
    let mut mon_dpi_x: u32 = 0;
    let mut mon_dpi_y: u32 = 0;
    let dpi = if !mon.is_null()
        && GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut mon_dpi_x, &mut mon_dpi_y) == 0
        && mon_dpi_x >= 96
    {
        mon_dpi_x
    } else {
        GetDpiForWindow(hwnd).max(96)
    };
    let win_w = dp(if is_clipboard { CLIPBOARD_W_DP } else { PANEL_W_DP }, dpi);
    let win_h = dp(if is_clipboard { CLIPBOARD_H_DP } else { PANEL_H_DP }, dpi);

    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let work = if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
        mi.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        }
    };
    let margin = dp(10, dpi);
    let max_x = (work.right - win_w - margin).max(work.left + margin);
    let max_y = (work.bottom - win_h - margin).max(work.top + margin);
    // 右侧放不下时优先向左贴齐锚点，确保仍紧靠光标/鼠标
    let px = if ax + win_w <= work.right - margin {
        ax.clamp(work.left + margin, max_x)
    } else {
        (ax - win_w).clamp(work.left + margin, max_x)
    };
    // 下方放不下时翻转到光标上方（留 34dp 避让当前输入行）
    let py = if ay + win_h <= work.bottom - margin {
        ay.clamp(work.top + margin, max_y)
    } else {
        (ay - win_h - dp(34, dpi)).clamp(work.top + margin, max_y)
    };
    (px, py, win_w, win_h)
}

unsafe fn show_panel_window(
    hwnd: HWND,
    anchor_x: Option<i32>,
    anchor_y: Option<i32>,
    tab: Option<&str>,
    target_hwnd: Option<isize>,
    notify_js: bool,
) {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
    if ptr.is_null() {
        return;
    }
    let st = &mut *ptr;
    KillTimer(hwnd, TIMER_SHOW_FALLBACK);
    KillTimer(hwnd, TIMER_IDLE_EXIT);

    if anchor_x.is_some() || anchor_y.is_some() {
        let (px, py, win_w, win_h) = compute_panel_rect(hwnd, anchor_x, anchor_y, st.is_clipboard);
        SetWindowPos(hwnd, HWND_TOPMOST, px, py, win_w, win_h, SWP_NOACTIVATE);
    } else {
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    if let Some(ctrl) = st.controller.borrow().as_ref() {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let _ = ctrl.SetBounds(WinRect {
            left: rc.left,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        });
        let _ = ctrl.SetIsVisible(true);
    }
    st.visible = true;
    st.shown_at = std::time::Instant::now();
    st.keep_open_until = None;
    ShowWindow(hwnd, SW_SHOW);
    apply_window_backdrop(hwnd, st.light, true, st.backdrop_solid, true);
    SetForegroundWindow(hwnd);
    if let Some(ctrl) = st.controller.borrow().as_ref() {
        let _ = ctrl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
    }

    if notify_js {
        if let Some(wv) = st.webview.borrow().as_ref() {
            let payload = serde_json::json!({
                "tab": tab,
                "targetHwnd": target_hwnd.unwrap_or(0),
            });
            let script = format!("window.__tjPanelActivate && window.__tjPanelActivate({payload});");
            let h = HSTRING::from(script);
            let _ = wv.ExecuteScript(WinPcwstr(h.as_ptr()), None);
        }
    } else if let Some(wv) = st.webview.borrow().as_ref() {
        let h = HSTRING::from("window.__tjPanelRefocus && window.__tjPanelRefocus();");
        let _ = wv.ExecuteScript(WinPcwstr(h.as_ptr()), None);
    }
}

unsafe fn hide_panel_window(hwnd: HWND) {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
    if ptr.is_null() {
        return;
    }
    let st = &mut *ptr;
    KillTimer(hwnd, TIMER_SHOW_FALLBACK);
    st.visible = false;
    ShowWindow(hwnd, SW_HIDE);
    if let Some(ctrl) = st.controller.borrow().as_ref() {
        let _ = ctrl.SetIsVisible(false);
    }
    // 保留热进程 5 分钟，期间再次按 Alt+V 可 10ms 瞬开；超时自动退出释放全部内存
    SetTimer(hwnd, TIMER_IDLE_EXIT, PANEL_IDLE_EXIT_MS, None);
}

unsafe fn forward_panel_command(existing: HWND, cmd: &PanelCommand) -> bool {
    let Ok(bytes) = serde_json::to_vec(cmd) else {
        return false;
    };
    let cds = COPYDATASTRUCT {
        dwData: PANEL_COPYDATA_MAGIC,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr() as *mut _,
    };
    let mut res: usize = 0;
    SendMessageTimeoutW(
        existing,
        WM_COPYDATA,
        0,
        &cds as *const COPYDATASTRUCT as LPARAM,
        SMTO_ABORTIFHUNG,
        180,
        &mut res,
    ) != 0
}

#[derive(Debug, Deserialize)]
struct BridgeRequest {
    id: u64,
    #[serde(rename = "type")]
    kind: String,
    action: String,
    #[serde(default)]
    payload: serde_json::Value,
}

mod taskbar;
mod updates;

fn call_svc_rpc(action: &str, payload: &str) -> String {
    if action == "check_for_updates" {
        return updates::check();
    }
    if action == "download_voice_model" {
        return updates::voice::install_with_payload(payload);
    }
    if action == "voice_model_catalog" {
        return updates::voice::catalog();
    }
    if action == "update_progress" {
        return updates::progress();
    }
    if action == "cancel_update" {
        return updates::cancel();
    }
    if action == "install_update" {
        return updates::install(payload);
    }
    let backup_job = matches!(action, "export_backup" | "inspect_backup" | "import_backup"
        | "set_auto_backup" | "export_stats_csv" | "export_stats_json");
    let req = IpcRequest::SettingsRpc {
        action: action.to_string(),
        payload: payload.to_string(),
    };

    let send = |client: &mut PipeClient| {
        if backup_job { client.call_with_timeout(&req, 120_000) } else { client.call(&req) }
    };
    if let Ok(mut client) = PipeClient::connect(PIPE_NAME, 600) {
        if let Ok(resp) = send(&mut client) {
            if let Some(json) = resp.rpc_json {
                return json;
            }
        }
        // A timed-out restore may already have reached disk. Never replay the mutation.
        if backup_job {
            return serde_json::json!({"ok":false,"error":"备份服务响应中断，请核对操作结果"}).to_string();
        }
    }

    // 若后台服务尚未运行，尝试静默拉起同目录下的 tj-win-svc.exe 后重试一次
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let svc = dir.join("tj-win-svc.exe");
            if svc.exists() {
                let _ = std::process::Command::new(&svc).spawn();
                std::thread::sleep(std::time::Duration::from_millis(650));
                if let Ok(mut client) = PipeClient::connect(PIPE_NAME, 1200) {
                    if let Ok(resp) = send(&mut client) {
                        if let Some(json) = resp.rpc_json {
                            return json;
                        }
                    }
                }
            }
        }
    }

    serde_json::json!({
        "ok": false,
        "error": "未连接到桐家输入法后台服务，请先在任意输入框激活输入法后重试"
    })
    .to_string()
}

unsafe fn pick_backup_file(hwnd: HWND, action: &str) -> Option<String> {
    let save = action != "import_backup";
    let csv = action == "export_stats_csv";
    let mut file_buf = [0u16; 520];
    if save {
        let def = to_wide(match action {
            "export_stats_csv" => "Tongjia_stats.csv",
            "export_stats_json" => "Tongjia_stats.json",
            _ => "Tongjia_backup.json",
        });
        let n = def.len().min(file_buf.len() - 1);
        file_buf[..n].copy_from_slice(&def[..n]);
    }
    let filter = to_wide(match action {
        "export_stats_csv" => "CSV 统计报表 (*.csv)\0*.csv\0",
        "export_stats_json" => "JSON 统计报表 (*.json)\0*.json\0",
        _ => "桐家备份 (*.json)\0*.json\0",
    });
    let def_ext = to_wide(if csv { "csv" } else { "json" });
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrDefExt = def_ext.as_ptr();
    ofn.Flags = windows_sys::Win32::UI::Controls::Dialogs::OFN_NOCHANGEDIR | if save {
        OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST
    } else {
        OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST
    };
    let ok = if save {
        GetSaveFileNameW(&mut ofn) != 0
    } else {
        GetOpenFileNameW(&mut ofn) != 0
    };
    if !ok {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..end]);
    if path_str.is_empty() {
        None
    } else {
        Some(path_str)
    }
}

unsafe fn pick_diag_log_file(hwnd: HWND) -> Option<String> {
    let mut file_buf = [0u16; 520];
    let def = to_wide("Tongjia_diag.txt");
    let n = def.len().min(file_buf.len() - 1);
    file_buf[..n].copy_from_slice(&def[..n]);
    let filter: Vec<u16> = "文本诊断报告 (*.txt)\0*.txt\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let def_ext = to_wide("txt");
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrDefExt = def_ext.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST;
    if GetSaveFileNameW(&mut ofn) == 0 {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..end]);
    if path_str.is_empty() {
        None
    } else {
        Some(path_str)
    }
}

unsafe fn pick_external_dict_file(hwnd: HWND) -> Option<String> {
    let mut file_buf = [0u16; 520];
    let filter: Vec<u16> =
        "支持的词库 (*.scel;*.yaml;*.txt;*.tsv)\0*.scel;*.yaml;*.txt;*.tsv\0搜狗细胞词库 (*.scel)\0*.scel\0Rime/文本词库 (*.yaml;*.txt;*.tsv)\0*.yaml;*.txt;*.tsv\0所有文件 (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    let path_str = String::from_utf16_lossy(&file_buf[..end]);
    if path_str.is_empty() {
        None
    } else {
        Some(path_str)
    }
}

unsafe fn resolve_js(webview: &ICoreWebView2, id: u64, response_json: &str) {
    // response_json 本身已经是严格合法的 JSON 字符串，安全拼入回调
    let script = format!("window.__tjResolve && window.__tjResolve({id}, {response_json});");
    let h = HSTRING::from(script);
    let _ = webview.ExecuteScript(WinPcwstr(h.as_ptr()), None);
}

unsafe fn handle_bridge_message(hwnd: HWND, webview: &ICoreWebView2, raw: &str) {
    // WebMessageAsJson 若前端 postMessage(string) 会被 JSON 再包一层引号，先尝试解包
    let parsed_str: String = serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.to_string());
    let Ok(req) = serde_json::from_str::<BridgeRequest>(&parsed_str) else {
        return;
    };

    match req.kind.as_str() {
        "window" => match req.action.as_str() {
            "drag" => {
                ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            }
            "minimize" => {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
            "close" => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
                if !ptr.is_null() && (*ptr).is_panel {
                    hide_panel_window(hwnd);
                } else {
                    DestroyWindow(hwnd);
                }
            }
            "ready" => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
                if !ptr.is_null() && (*ptr).is_panel && !(*ptr).visible {
                    show_panel_window(hwnd, None, None, None, None, false);
                }
            }
            "keep_open" => {
                // Ctrl+点击 / Ctrl+Enter 连续输入时，给 900ms 焦点击穿宽限期防止误收起
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
                if !ptr.is_null() && (*ptr).is_panel {
                    (*ptr).keep_open_until =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(900));
                }
            }
            "set_pinned" => {
                let pinned = req
                    .payload
                    .get("pinned")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
                if !ptr.is_null() && (*ptr).is_panel {
                    (*ptr).pinned_stay_open = pinned;
                }
            }
            "set_theme" => {
                let light = req
                    .payload
                    .get("light")
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(is_system_light_theme);
                let backdrop_mode = req
                    .payload
                    .get("backdrop")
                    .and_then(|v| v.as_str())
                    .unwrap_or("standard");
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
                let (is_panel, visible) = if !ptr.is_null() {
                    let panel = (*ptr).is_panel;
                    (*ptr).light = light;
                    (*ptr).backdrop_solid = !panel || backdrop_mode == "solid";
                    (panel, (*ptr).visible)
                } else {
                    (false, true)
                };
                let solid = !is_panel || backdrop_mode == "solid";
                apply_window_backdrop(hwnd, light, is_panel, solid, visible && !solid);
            }
            _ => {}
        },
        "file_dialog" => {
            let res = match req.action.as_str() {
                "import_external_dict" => match pick_external_dict_file(hwnd) {
                    Some(path) => {
                        let p = serde_json::json!({ "path": path }).to_string();
                        call_svc_rpc("import_external_dict", &p)
                    }
                    None => serde_json::json!({ "ok": true, "cancelled": true }).to_string(),
                },
                "export_backup" | "import_backup" | "export_stats_csv" | "export_stats_json" => {
                    // Only the native dialog runs on the UI thread. All data work uses async RPC.
                    match pick_backup_file(hwnd, &req.action) {
                        Some(path) => serde_json::json!({"ok":true,"path":path}).to_string(),
                        None => serde_json::json!({"ok":true,"cancelled":true}).to_string(),
                    }
                }
                "export_diagnostic_log" => match pick_diag_log_file(hwnd) {
                    Some(path) => {
                        let p = serde_json::json!({ "path": path }).to_string();
                        call_svc_rpc("export_diagnostic_log", &p)
                    }
                    None => serde_json::json!({ "ok": true, "cancelled": true }).to_string(),
                },
                _ => serde_json::json!({ "ok": false, "error": "未知文件操作" }).to_string(),
            };
            resolve_js(webview, req.id, &res);
        }
        "rpc" => {
            let payload_str = if req.payload.is_null() {
                "{}".to_string()
            } else {
                req.payload.to_string()
            };
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
            if !ptr.is_null() {
                let queue = Arc::clone(&(*ptr).rpc_results);
                let action = req.action;
                let id = req.id;
                let hwnd_val = hwnd as isize;
                std::thread::spawn(move || {
                    let res = call_svc_rpc(&action, &payload_str);
                    if let Ok(mut q) = queue.lock() {
                        q.push_back((id, res));
                    }
                    unsafe {
                        let _ = PostMessageW(hwnd_val as HWND, WM_APP_RPC_DONE, 0, 0);
                    }
                });
            } else {
                let res = call_svc_rpc(&req.action, &payload_str);
                resolve_js(webview, req.id, &res);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
    match msg {
        WM_ERASEBKGND => {
            let solid = !ptr.is_null() && (*ptr).backdrop_solid;
            let hdc = wparam as HDC;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            if !solid {
                // DWM Acrylic 玻璃合成下，全黑像素（Alpha=0）即完全透明露出 Win11 原生实时毛玻璃
                FillRect(hdc, &rc, GetStockObject(BLACK_BRUSH as _) as _);
                return 1;
            }
            let light = if ptr.is_null() {
                true
            } else {
                (*ptr).light
            };
            let bg = if light {
                rgb(247, 248, 250)
            } else {
                rgb(25, 26, 33)
            };
            let brush = CreateSolidBrush(bg);
            FillRect(hdc, &rc, brush);
            DeleteObject(brush as _);
            1
        }
        WM_SIZE => {
            if !ptr.is_null() {
                let st = &*ptr;
                if let Some(ctrl) = st.controller.borrow().as_ref() {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let _ = ctrl.SetBounds(WinRect {
                        left: rc.left,
                        top: rc.top,
                        right: rc.right,
                        bottom: rc.bottom,
                    });
                }
            }
            0
        }
        WM_APP_RPC_DONE => {
            if !ptr.is_null() {
                let st = &*ptr;
                let mut batch = Vec::new();
                if let Ok(mut q) = st.rpc_results.lock() {
                    while let Some(item) = q.pop_front() {
                        batch.push(item);
                    }
                }
                if let Some(wv) = st.webview.borrow().as_ref() {
                    for (id, res) in batch {
                        resolve_js(wv, id, &res);
                    }
                }
            }
            0
        }
        WM_COPYDATA => {
            if !ptr.is_null() && (*ptr).is_panel && lparam != 0 {
                let cds = &*(lparam as *const COPYDATASTRUCT);
                if cds.dwData == PANEL_COPYDATA_MAGIC
                    && !cds.lpData.is_null()
                    && cds.cbData > 0
                    && cds.cbData <= 4096
                {
                    let bytes =
                        std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(cmd) = serde_json::from_slice::<PanelCommand>(bytes) {
                        // 严禁在跨进程同步 WM_COPYDATA 内做 ShowWindow / SetForegroundWindow / WebView2 COM 切焦点，
                        // 仅入队命令并投递异步消息，立即返回以彻底避免跨进程输入队列重入与 TSF/ctfmon 状态撕裂
                        *(*ptr).pending_panel_cmd.borrow_mut() = Some(cmd);
                        let _ = PostMessageW(hwnd, WM_PANEL_DEFERRED_CMD, 0, 0);
                        return 1;
                    }
                }
            }
            0
        }
        WM_PANEL_DEFERRED_CMD => {
            if !ptr.is_null() && (*ptr).is_panel {
                let cmd_opt = (*ptr).pending_panel_cmd.borrow_mut().take();
                if let Some(cmd) = cmd_opt {
                    if cmd.action == "hide" {
                        hide_panel_window(hwnd);
                    } else if cmd.action == "sync" {
                        if let Some(wv) = (*ptr).webview.borrow().as_ref() {
                            let h = HSTRING::from(
                                "window.__tjPanelSyncPrefs && window.__tjPanelSyncPrefs();",
                            );
                            let _ = wv.ExecuteScript(WinPcwstr(h.as_ptr()), None);
                        }
                    } else if cmd.action == "show" {
                        show_panel_window(
                            hwnd,
                            cmd.x,
                            cmd.y,
                            cmd.tab.as_deref(),
                            cmd.target_hwnd,
                            true,
                        );
                    }
                }
            }
            0
        }
        WM_TIMER => {
            if !ptr.is_null() && (*ptr).is_panel {
                let st = &*ptr;
                if wparam == TIMER_SHOW_FALLBACK {
                    KillTimer(hwnd, TIMER_SHOW_FALLBACK);
                    if !st.visible {
                        show_panel_window(hwnd, None, None, None, None, false);
                    }
                } else if wparam == TIMER_IDLE_EXIT {
                    KillTimer(hwnd, TIMER_IDLE_EXIT);
                    if !st.visible {
                        DestroyWindow(hwnd);
                    }
                }
            }
            0
        }
        WM_ACTIVATE => {
            if !ptr.is_null() {
                let st = &*ptr;
                let state = (wparam & 0xFFFF) as u32;
                let in_keep_open = st
                    .keep_open_until
                    .map(|until| std::time::Instant::now() < until)
                    .unwrap_or(false);
                if st.is_panel
                    && st.visible
                    && !st.pinned_stay_open
                    && !in_keep_open
                    && state == WA_INACTIVE
                    && st.shown_at.elapsed() >= std::time::Duration::from_millis(180)
                {
                    let other = lparam as HWND;
                    let same_root =
                        !other.is_null() && (other == hwnd || GetAncestor(other, GA_ROOT) == hwnd);
                    if !same_root {
                        // 始终走异步投递隐藏，并让 DefWindowProcW 完整结束系统与 TSF 的失焦状态机
                        let _ = PostMessageW(hwnd, WM_PANEL_DEFERRED_HIDE, 0, 0);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_PANEL_DEFERRED_HIDE => {
            if !ptr.is_null() {
                let st = &*ptr;
                let in_keep_open = st
                    .keep_open_until
                    .map(|until| std::time::Instant::now() < until)
                    .unwrap_or(false);
                if st.is_panel
                    && st.visible
                    && !st.pinned_stay_open
                    && !in_keep_open
                    && st.shown_at.elapsed() >= std::time::Duration::from_millis(180)
                {
                    let fg = GetForegroundWindow();
                    let still_here =
                        !fg.is_null() && (fg == hwnd || GetAncestor(fg, GA_ROOT) == hwnd);
                    if !still_here {
                        hide_panel_window(hwnd);
                    }
                }
            }
            0
        }
        WM_PANEL_REFOCUS => {
            if !ptr.is_null() && (*ptr).is_panel && (*ptr).visible {
                let st = &mut *ptr;
                st.shown_at = std::time::Instant::now();
                st.keep_open_until = None;
                SetForegroundWindow(hwnd);
                if let Some(ctrl) = st.controller.borrow().as_ref() {
                    let _ = ctrl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
                if let Some(wv) = st.webview.borrow().as_ref() {
                    let h = HSTRING::from("window.__tjPanelRefocus && window.__tjPanelRefocus();");
                    let _ = wv.ExecuteScript(WinPcwstr(h.as_ptr()), None);
                }
            }
            0
        }
        WM_PANEL_FORCE_QUIT => {
            DestroyWindow(hwnd);
            0
        }
        WM_CLOSE => {
            if !ptr.is_null() && (*ptr).is_panel {
                hide_panel_window(hwnd);
            } else {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_SHOW_FALLBACK);
            KillTimer(hwnd, TIMER_IDLE_EXIT);
            if !ptr.is_null() {
                let st = &*ptr;
                if !st.is_panel {
                    taskbar::detach(WinHwnd(hwnd));
                }
                st.webview.borrow_mut().take();
                if let Some(ctrl) = st.controller.borrow_mut().take() {
                    let _ = ctrl.Close();
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn show_error_box(msg: &str) {
    unsafe {
        let t = to_wide(msg);
        let cap = to_wide("桐家输入法 · 设置");
        MessageBoxW(null_mut(), t.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONWARNING);
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let is_clipboard = raw_args.iter().any(|a| a == "--clipboard");
    let is_panel = is_clipboard || raw_args.iter().any(|a| a == "--panel");
    let mut init_tab: Option<String> = None;
    let mut anchor_x: Option<i32> = None;
    let mut anchor_y: Option<i32> = None;
    let mut target_hwnd: isize = 0;

    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--tab" if i + 1 < raw_args.len() => {
                let t = &raw_args[i + 1];
                if t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    init_tab = Some(t.clone());
                }
                i += 2;
            }
            "--x" if i + 1 < raw_args.len() => {
                anchor_x = raw_args[i + 1].parse::<i32>().ok();
                i += 2;
            }
            "--y" if i + 1 < raw_args.len() => {
                anchor_y = raw_args[i + 1].parse::<i32>().ok();
                i += 2;
            }
            "--target" if i + 1 < raw_args.len() => {
                target_hwnd = raw_args[i + 1].parse::<isize>().unwrap_or(0);
                i += 2;
            }
            _ => i += 1,
        }
    }

    unsafe {
        if !is_panel {
            taskbar::init_process();
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // 单例检测：设置中心、综合输入板与独立剪贴板各自独立单例，互不冲突
        let wnd_cls_name = if is_clipboard {
            CLIPBOARD_PANEL_WND_CLASS
        } else if is_panel {
            INPUT_PANEL_WND_CLASS
        } else {
            SETTINGS_WND_CLASS
        };
        let cls_wide = to_wide(wnd_cls_name);
        let existing = FindWindowW(cls_wide.as_ptr(), null());
        if !existing.is_null() {
            if is_panel {
                // 已有热复用输入板实例：直接通过 WM_COPYDATA 瞬时唤醒并切换 Tab，绝不重复起 WebView2 抢锁
                let cmd = PanelCommand {
                    action: "show".to_string(),
                    tab: init_tab.clone(),
                    x: anchor_x,
                    y: anchor_y,
                    target_hwnd: Some(target_hwnd),
                };
                let _ = forward_panel_command(existing, &cmd);
                return Ok(());
            } else {
                ShowWindow(existing, SW_RESTORE);
                SetWindowPos(existing, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                SetWindowPos(existing, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                SetForegroundWindow(existing);
                return Ok(());
            }
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinst = GetModuleHandleW(null());
        let icon = LoadImageW(
            hinst,
            IDI_TONGJIA_APP as usize as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        ) as HICON;

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_wide.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = to_wide(if is_clipboard {
            "桐家输入法 · 剪贴板"
        } else if is_panel {
            "桐家输入法 · 输入板"
        } else {
            "桐家输入法 · 设置"
        });
        let ex_style = if is_panel {
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW
        } else {
            0
        };
        let style = if is_panel {
            WS_POPUP | WS_CLIPCHILDREN
        } else {
            WS_POPUP | WS_CLIPCHILDREN | WS_SYSMENU | WS_MINIMIZEBOX
        };
        let base_w = if is_clipboard {
            CLIPBOARD_W_DP
        } else if is_panel {
            PANEL_W_DP
        } else {
            WIN_W_DP
        };
        let base_h = if is_clipboard {
            CLIPBOARD_H_DP
        } else if is_panel {
            PANEL_H_DP
        } else {
            WIN_H_DP
        };
        let hwnd = CreateWindowExW(
            ex_style,
            cls_wide.as_ptr(),
            title.as_ptr(),
            style,
            100,
            100,
            base_w,
            base_h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            CoUninitialize();
            return Err(if is_panel {
                "无法创建输入板浮窗".into()
            } else {
                "无法创建设置窗口".into()
            });
        }

        let (x, y, win_w, win_h) = if is_panel {
            compute_panel_rect(hwnd, anchor_x, anchor_y, is_clipboard)
        } else {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let w = dp(base_w, dpi);
            let h = dp(base_h, dpi);
            let sx = GetSystemMetrics(SM_CXSCREEN);
            let sy = GetSystemMetrics(SM_CYSCREEN);
            (((sx - w) / 2).max(24), ((sy - h) / 2).max(24), w, h)
        };
        let z_after = if is_panel { HWND_TOPMOST } else { null_mut() };
        SetWindowPos(hwnd, z_after, x, y, win_w, win_h, SWP_NOACTIVATE);

        let light = is_system_light_theme();

        // Win11 原生圆角 + 细边框 + 沉浸式深浅色
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        apply_window_backdrop(hwnd, light, is_panel, !is_panel, false);

        let controller_cell: Rc<RefCell<Option<ICoreWebView2Controller>>> =
            Rc::new(RefCell::new(None));
        let webview_cell: Rc<RefCell<Option<ICoreWebView2>>> = Rc::new(RefCell::new(None));
        let rpc_results: Arc<Mutex<VecDeque<(u64, String)>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        let host_state = Box::into_raw(Box::new(HostState {
            controller: Rc::clone(&controller_cell),
            webview: Rc::clone(&webview_cell),
            rpc_results,
            pending_panel_cmd: RefCell::new(None),
            light,
            is_panel,
            is_clipboard,
            pinned_stay_open: false,
            backdrop_solid: !is_panel,
            visible: !is_panel,
            shown_at: std::time::Instant::now(),
            keep_open_until: None,
        }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, host_state as isize);

        if !is_panel {
            // 在首次显示前绑定设置窗口。Alt+V / Alt+W 仍是无任务栏按钮的工具窗。
            let _ = taskbar::attach(WinHwnd(hwnd));
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }

        // 创建 WebView2 环境（设置页、综合输入板与独立剪贴板各自隔离在独立目录，杜绝进程抢锁）
        let data_dir_h = HSTRING::from(
            webview_data_dir(is_panel, is_clipboard)
                .to_string_lossy()
                .as_ref(),
        );
        let environment = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    CreateCoreWebView2EnvironmentWithOptions(
                        WinPcwstr::null(),
                        WinPcwstr(data_dir_h.as_ptr()),
                        None,
                        &handler,
                    )
                    .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, env| {
                    error_code?;
                    let _ = tx.send(env.ok_or_else(|| windows::core::Error::from(E_POINTER)));
                    Ok(())
                }),
            )
            .map_err(|e| format!("WebView2 初始化失败，请确认系统已安装 Edge WebView2 Runtime：{e:?}"))?;
            rx.recv()
                .map_err(|_| "WebView2 环境创建通道异常".to_string())?
                .map_err(|e| format!("WebView2 环境创建失败：{e:?}"))?
        };

        let win_hwnd = WinHwnd(hwnd as *mut _);
        let controller = {
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    environment
                        .CreateCoreWebView2Controller(win_hwnd, &handler)
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |error_code, ctrl| {
                    error_code?;
                    let _ = tx.send(ctrl.ok_or_else(|| windows::core::Error::from(E_POINTER)));
                    Ok(())
                }),
            )
            .map_err(|e| format!("WebView2 控件创建失败：{e:?}"))?;
            rx.recv()
                .map_err(|_| "WebView2 控件通道异常".to_string())?
                .map_err(|e| format!("WebView2 控件创建失败：{e:?}"))?
        };

        // 输入板 WebView2 使用全透明背景（A=0），与底层 Win11 原生 Acrylic 实时毛玻璃硬件合成；
        // 设置窗口保持与画布同色实底，消除冷启动闪屏
        if let Ok(ctrl2) = controller.cast::<ICoreWebView2Controller2>() {
            let bg = if is_panel {
                COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 }
            } else if light {
                COREWEBVIEW2_COLOR { A: 255, R: 247, G: 248, B: 250 }
            } else {
                COREWEBVIEW2_COLOR { A: 255, R: 25, G: 26, B: 33 }
            };
            let _ = ctrl2.SetDefaultBackgroundColor(bg);
        }

        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let _ = controller.SetBounds(WinRect {
            left: rc.left,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        });
        let _ = controller.SetIsVisible(true);

        let webview = controller
            .CoreWebView2()
            .map_err(|e| format!("获取 WebView2 实例失败：{e:?}"))?;

        if let Ok(settings) = webview.Settings() {
            let _ = settings.SetAreDefaultContextMenusEnabled(false);
            let _ = settings.SetAreDevToolsEnabled(false);
            let _ = settings.SetIsStatusBarEnabled(false);
            let _ = settings.SetIsZoomControlEnabled(false);
            let _ = settings.SetAreDefaultScriptDialogsEnabled(false);
        }

        let mut _token: i64 = 0;
        let _ = webview.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |wv_opt, args_opt| {
                if let (Some(wv), Some(args)) = (wv_opt, args_opt) {
                    // Only the local NavigateToString document owns the native bridge.
                    let mut origin = PWSTR(null_mut());
                    if args.Source(&mut origin).is_err()
                        || CoTaskMemPWSTR::from(origin).to_string() != "about:blank" {
                        return Ok(());
                    }
                    let mut raw_msg = PWSTR(null_mut());
                    if args.WebMessageAsJson(&mut raw_msg).is_ok() {
                        let s = CoTaskMemPWSTR::from(raw_msg).to_string();
                        handle_bridge_message(hwnd, &wv, &s);
                    }
                }
                Ok(())
            })),
            &mut _token,
        );

        let html_owned = if is_clipboard {
            let tab_js = init_tab.as_deref().unwrap_or("clipboard");
            let theme_js = if light { "light" } else { "dark" };
            CLIPBOARD_PANEL_HTML.replacen(
                "<head>",
                &format!(
                    "<head><script>window.__TJ_PANEL_HOST={{embed:true,tab:\"{tab_js}\",targetHwnd:{target_hwnd},theme:\"{theme_js}\"}};</script>"
                ),
                1,
            )
        } else if is_panel {
            // 未显式传 --tab 时传空串，让前端自动恢复上次打开的 Tab
            let tab_js = init_tab.as_deref().unwrap_or("");
            let theme_js = if light { "light" } else { "dark" };
            INPUT_PANEL_HTML.replacen(
                "<head>",
                &format!(
                    "<head><script>window.__TJ_PANEL_HOST={{embed:true,tab:\"{tab_js}\",targetHwnd:{target_hwnd},theme:\"{theme_js}\"}};</script>"
                ),
                1,
            )
        } else if let Some(tab) = init_tab {
            UI_HTML.replacen(
                "<head>",
                &format!("<head><script>window.__TJ_INIT_TAB=\"{tab}\";</script>"),
                1,
            )
        } else {
            UI_HTML.to_string()
        };
        let html_h = HSTRING::from(html_owned);
        let _ = webview.NavigateToString(WinPcwstr(html_h.as_ptr()));

        *webview_cell.borrow_mut() = Some(webview);
        *controller_cell.borrow_mut() = Some(controller);
        if is_panel {
            // 等待前端首屏渲染完成后再显示（杜绝白/灰空框闪烁），380ms 兜底确保必显
            SetTimer(hwnd, TIMER_SHOW_FALLBACK, 380, None);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Box::from_raw(host_state);
        CoUninitialize();
        Ok(())
    }
}

fn install_crash_hook() {
    std::panic::set_hook(Box::new(|info| {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let log_path = base.join("Tongjia").join("logs").join("crash.log");
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let entry = format!("[{ts}] [tj-settings] panic at {loc}: {payload}\n---\n");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let _ = f.write_all(entry.as_bytes());
        }
    }));
}

fn main() {
    install_crash_hook();
    if let Err(err) = run() {
        show_error_box(&err);
    }
}
