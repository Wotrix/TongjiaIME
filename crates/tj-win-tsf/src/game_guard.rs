//! 全屏 / 无边框游戏检测与防误触保护（极轻量、带 500ms 线程内缓存，高频按键零系统调用）

use std::cell::Cell;
use std::time::Instant;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    GWL_STYLE, WS_CAPTION,
};

thread_local! {
    static FS_CACHE: Cell<(Option<Instant>, bool)> = const { Cell::new((None, false)) };
}

fn current_process_exe_lower() -> String {
    std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(std::path::Path::file_name)
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

// 窗口模式下也要在游戏首次读取候选列表前准备好数据。
pub fn prefers_host_candidates(flags: u32) -> bool {
    use windows::Win32::UI::TextServices::TF_TMF_UIELEMENTENABLEDONLY;
    flags & TF_TMF_UIELEMENTENABLEDONLY != 0
        || current_process_exe_lower() == "deltaforceclient-win64-shipping.exe"
}

fn is_non_game_desktop_app(exe: &str) -> bool {
    matches!(
        exe,
        "explorer.exe"
            | "notepad.exe"
            | "code.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "windowsterminal.exe"
            | "wt.exe"
            | "msedge.exe"
            | "chrome.exe"
            | "firefox.exe"
            | "weixin.exe"
            | "wechat.exe"
            | "qq.exe"
            | "feishu.exe"
            | "dingtalk.exe"
            | "winword.exe"
            | "excel.exe"
            | "powerpnt.exe"
            | "wps.exe"
            | "obsidian.exe"
            | "tj-settings.exe"
            | "idea64.exe"
            | "rider64.exe"
            | "webstorm64.exe"
            | "pycharm64.exe"
            | "clion64.exe"
            | "goland64.exe"
            | "devenv.exe"
            | "mstsc.exe"
            | "figma.exe"
            | "blender.exe"
            | "vlc.exe"
            | "potplayermini64.exe"
            | "mpv.exe"
            | "brave.exe"
            | "vivaldi.exe"
            | "arc.exe"
    )
}

fn probe_fullscreen_game() -> bool {
    unsafe {
        // 1. 微软原生 Direct3D 独占全屏状态（最准确、微秒级）
        let mut state: i32 = 0;
        if SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN {
            return true;
        }

        // 2. 检测无边框全屏游戏（窗口铺满整块显示器且无 WS_CAPTION，排除桌面/常见办公浏览器）
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut fg_pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut fg_pid);
        if fg_pid != GetCurrentProcessId() {
            return false;
        }

        let exe = current_process_exe_lower();
        if is_non_game_desktop_app(&exe) {
            return false;
        }

        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(fg, cls_buf.as_mut_ptr(), cls_buf.len() as i32) as usize;
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "ApplicationFrameWindow"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }

        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if (style & WS_CAPTION) != 0 {
            return false;
        }

        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut wr) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let mr = mi.rcMonitor;
        // 窗口四边覆盖显示器全屏范围（允许 ±2px 误差）
        wr.left <= mr.left + 2
            && wr.top <= mr.top + 2
            && wr.right >= mr.right - 2
            && wr.bottom >= mr.bottom - 2
    }
}

/// 带 500ms 缓存的全屏/无边框游戏检测（高频游戏按键几乎零开销）
pub fn is_fullscreen_game_active() -> bool {
    FS_CACHE.with(|cell| {
        let (ts, val) = cell.get();
        if let Some(t) = ts {
            if t.elapsed().as_millis() < 500 {
                return val;
            }
        }
        let fresh = probe_fullscreen_game();
        cell.set((Some(Instant::now()), fresh));
        fresh
    })
}

/// 焦点切换时强制刷新一次全屏游戏状态
pub fn refresh_fullscreen_game_active() -> bool {
    let fresh = probe_fullscreen_game();
    FS_CACHE.with(|cell| cell.set((Some(Instant::now()), fresh)));
    fresh
}
