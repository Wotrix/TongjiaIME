//! 语音输入专用 Win+V 零污染瞬态剪贴板与跨应用注入模块：
//! - 短文本（无换行且 ≤ 48 UTF-16 单元）走 `SendInput(KEYEVENTF_UNICODE)`，完全不触碰剪贴板；
//! - 长文本 / 多行文本走临时剪贴板 `Ctrl+V` 时，同时写入 Windows 官方瞬态标记：
//!   `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory` / `CanUploadToCloudClipboard`，
//!   避免污染系统 Win+V 剪贴板历史与云同步，并在目标窗口读完后再静默还原原剪贴板。

use crate::{read_clipboard_text, to_wide, SUPPRESS_CLIP_CAPTURE};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const CF_UNICODETEXT: u32 = 13;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    VK_CONTROL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetForegroundWindow, SetForegroundWindow, ASFW_ANY,
};

struct TransientFormats {
    exclude_monitor: u32,
    can_history: u32,
    can_cloud: u32,
}

fn transient_formats() -> &'static TransientFormats {
    static FMTS: OnceLock<TransientFormats> = OnceLock::new();
    FMTS.get_or_init(|| unsafe {
        TransientFormats {
            exclude_monitor: RegisterClipboardFormatW(
                to_wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr(),
            ),
            can_history: RegisterClipboardFormatW(
                to_wide("CanIncludeInClipboardHistory").as_ptr(),
            ),
            can_cloud: RegisterClipboardFormatW(to_wide("CanUploadToCloudClipboard").as_ptr()),
        }
    })
}

unsafe fn set_dword_format(fmt: u32, val: u32) {
    if fmt == 0 {
        return;
    }
    let hmem = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>());
    if hmem.is_null() {
        return;
    }
    let ptr = GlobalLock(hmem) as *mut u32;
    if !ptr.is_null() {
        *ptr = val;
        GlobalUnlock(hmem);
        let _ = SetClipboardData(fmt, hmem);
    }
}

/// 写入系统剪贴板文本并附加 Win+V 瞬态防污染标记（不进 Win+V 历史、不触发云剪贴板同步）。
pub(crate) unsafe fn write_transient_clipboard_text(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if hmem.is_null() {
        return false;
    }
    let ptr = GlobalLock(hmem) as *mut u16;
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
    GlobalUnlock(hmem);

    // 部分忙碌窗口会短暂锁住剪贴板，做极短重试避免偶发失败
    let mut opened = false;
    for _ in 0..5 {
        if OpenClipboard(null_mut()) != 0 {
            opened = true;
            break;
        }
        thread::sleep(Duration::from_millis(8));
    }
    if !opened {
        return false;
    }

    EmptyClipboard();
    let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
    if ok {
        let fmts = transient_formats();
        set_dword_format(fmts.exclude_monitor, 1);
        set_dword_format(fmts.can_history, 0);
        set_dword_format(fmts.can_cloud, 0);
    }
    CloseClipboard();
    ok
}

fn key_event(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// 语音专用跨应用文本注入：
/// - 短单行文本走 `SendInput(KEYEVENTF_UNICODE)`，零剪贴板触碰；
/// - 长文本 / 多行文本走 Win+V 零污染瞬态剪贴板 `Ctrl+V`，确认未被外部改写后静默还原。
pub(crate) fn inject_voice_text(target_hwnd: isize, text: String) {
    if text.is_empty() {
        return;
    }
    let _ = thread::Builder::new()
        .name("tj-voice-inject".into())
        .spawn(move || unsafe {
            if target_hwnd != 0 {
                let cur_fg = GetForegroundWindow() as isize;
                if cur_fg != target_hwnd {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    SetForegroundWindow(target_hwnd as HWND);
                    thread::sleep(Duration::from_millis(32));
                }
            }

            let utf16: Vec<u16> = text.encode_utf16().collect();
            let has_newline = text.contains('\n') || text.contains('\r');
            if !has_newline && utf16.len() <= 48 {
                let mut inputs: Vec<INPUT> = Vec::with_capacity(utf16.len() * 2);
                for &unit in &utf16 {
                    inputs.push(key_event(0, unit, KEYEVENTF_UNICODE));
                    inputs.push(key_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
                if !inputs.is_empty() {
                    SendInput(
                        inputs.len() as u32,
                        inputs.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                }
                return;
            }

            let prev_clip = read_clipboard_text();
            SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);
            let wrote = write_transient_clipboard_text(&text);
            if wrote {
                let seq_after_write = GetClipboardSequenceNumber();
                thread::sleep(Duration::from_millis(22));
                let ctrl_v = [
                    key_event(VK_CONTROL, 0, 0),
                    key_event(b'V' as u16, 0, 0),
                    key_event(b'V' as u16, 0, KEYEVENTF_KEYUP),
                    key_event(VK_CONTROL, 0, KEYEVENTF_KEYUP),
                ];
                SendInput(
                    ctrl_v.len() as u32,
                    ctrl_v.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                );
                // 等待较慢的 Electron/WebView 应用完成剪贴板读取，避免过早还原导致丢字
                thread::sleep(Duration::from_millis(180));
                if let Some(prev) = prev_clip {
                    // 仅当期间用户没有手动复制新内容时才静默恢复原剪贴板
                    if GetClipboardSequenceNumber() == seq_after_write {
                        let _ = write_transient_clipboard_text(&prev);
                        thread::sleep(Duration::from_millis(24));
                    }
                }
            }
            SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
            let _ = null::<u8>();
        });
}
