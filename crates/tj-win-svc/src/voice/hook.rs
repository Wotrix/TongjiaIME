//! 全局低级键盘钩子（`WH_KEYBOARD_LL`），独立运行在轻量消息线程中：
//! - 任何输入法下都能捕获「按住右 Alt 说话、松开上屏」，并吞掉右 Alt 防止激活应用菜单栏；
//! - 若开启了「免切换延迟转换 + 右 Alt」冲突组合，短按放行给延迟转换，长按（≥360ms）弹出冲突一键修复提醒；
//! - 钩子回调全程零锁、零分配、零 I/O，仅用原子量与 `PostMessageW`，确保 Windows 绝不超时摘钩。

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_ESCAPE, VK_LCONTROL, VK_MENU, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const WM_APP_VOICE_DOWN: u32 = WM_APP + 61;
pub const WM_APP_VOICE_UP: u32 = WM_APP + 62;
pub const WM_APP_VOICE_CANCEL: u32 = WM_APP + 63;
pub const WM_APP_VOICE_CONFLICT: u32 = WM_APP + 64;
pub const WM_APP_VOICE_AUTO_STOP: u32 = WM_APP + 65;
pub const WM_APP_VOICE_TRANSLATE: u32 = WM_APP + 66;
pub const WM_APP_VOICE_LOOKUP: u32 = WM_APP + 67;
pub const WM_APP_VOICE_REPASTE: u32 = WM_APP + 68;

const VK_V: u16 = 0x56;

static VOICE_ENABLED: AtomicBool = AtomicBool::new(false);
static CONFLICT_WITH_DEFERRED: AtomicBool = AtomicBool::new(false);
static SUPPRESS_ACTIVE: AtomicBool = AtomicBool::new(false);
static IS_RECORDING: AtomicBool = AtomicBool::new(false);
static OVERLAY_ESCAPE_ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static RALT_SWALLOWED: Cell<bool> = const { Cell::new(false) };
    static RALT_CANCELLED: Cell<bool> = const { Cell::new(false) };
    static RALT_COMBO_USED: Cell<bool> = const { Cell::new(false) };
    static CTRL_DOWN: Cell<bool> = const { Cell::new(false) };
    static CONFLICT_DOWN_TICK: Cell<u64> = const { Cell::new(0) };
    static CONFLICT_NOTIFIED: Cell<bool> = const { Cell::new(false) };
}

pub fn set_voice_enabled(enabled: bool) {
    VOICE_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn set_deferred_conflict(conflict: bool) {
    CONFLICT_WITH_DEFERRED.store(conflict, Ordering::Relaxed);
}

/// 当桐家 TSF 处于密码框、正在组词或游戏防误触生效时设为 true，避免抢键。
pub fn set_suppress_active(suppress: bool) {
    SUPPRESS_ACTIVE.store(suppress, Ordering::Relaxed);
}

pub fn set_recording_flag(recording: bool) {
    let prev = IS_RECORDING.swap(recording, Ordering::Relaxed);
    if prev != recording {
        crate::sync_global_toolbar();
    }
}

pub fn is_recording_flag() -> bool {
    IS_RECORDING.load(Ordering::Relaxed)
}

/// 当划词翻译卡可见时设为 true，允许按 Esc 一键收起卡片。
pub fn set_overlay_escape_active(active: bool) {
    OVERLAY_ESCAPE_ACTIVE.store(active, Ordering::Relaxed);
}

/// 启动全局键盘钩子后台线程，将右 Alt 事件投递到 `notify_hwnd`。
pub fn start_global_hook(notify_hwnd: isize) {
    NOTIFY_HWND.store(notify_hwnd, Ordering::SeqCst);
    if HOOK_THREAD_ID.load(Ordering::SeqCst) != 0 {
        return;
    }
    let _ = thread::Builder::new()
        .name("tj-voice-llhook".into())
        .spawn(|| unsafe {
            let tid = GetCurrentThreadId();
            HOOK_THREAD_ID.store(tid, Ordering::SeqCst);
            let hinst = GetModuleHandleW(std::ptr::null());
            let hook: HHOOK =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hinst, 0);
            if hook.is_null() {
                HOOK_THREAD_ID.store(0, Ordering::SeqCst);
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
            HOOK_THREAD_ID.store(0, Ordering::SeqCst);
        });
}

pub fn stop_global_hook() {
    let tid = HOOK_THREAD_ID.swap(0, Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }
}

#[inline]
unsafe fn notify(msg: u32) {
    let hwnd = NOTIFY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        let _ = PostMessageW(hwnd as *mut core::ffi::c_void, msg, 0, 0);
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }
    let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
    // 忽略本程序或辅助工具通过 SendInput 注入的按键
    if (kb.flags & LLKHF_INJECTED) != 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    let msg = wparam as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let vk = kb.vkCode as u16;
    let is_ralt = vk == VK_RMENU || (vk == VK_MENU && (kb.flags & LLKHF_EXTENDED) != 0);

    // 跟踪左右 Ctrl（避免拦截 Ctrl+Alt 组合快捷键）
    if vk == VK_LCONTROL || vk == VK_RCONTROL {
        if is_down {
            CTRL_DOWN.with(|c| c.set(true));
        } else if is_up {
            CTRL_DOWN.with(|c| c.set(false));
        }
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    if !VOICE_ENABLED.load(Ordering::Relaxed) {
        RALT_SWALLOWED.with(|c| c.set(false));
        RALT_CANCELLED.with(|c| c.set(false));
        CONFLICT_DOWN_TICK.with(|c| c.set(0));
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    // 冲突模式：右 Alt 已被「免切换延迟转换」占用 -> 放行短按，但长按 >= 360ms 提示冲突并支持一键修复
    if CONFLICT_WITH_DEFERRED.load(Ordering::Relaxed) {
        if is_ralt {
            if is_down && !CTRL_DOWN.with(|c| c.get()) {
                let now = kb.time as u64;
                let start = CONFLICT_DOWN_TICK.with(|c| {
                    let prev = c.get();
                    if prev == 0 {
                        c.set(now);
                        CONFLICT_NOTIFIED.with(|n| n.set(false));
                        now
                    } else {
                        prev
                    }
                });
                if now.saturating_sub(start) >= 360 && !CONFLICT_NOTIFIED.with(|n| n.get()) {
                    CONFLICT_NOTIFIED.with(|n| n.set(true));
                    notify(WM_APP_VOICE_CONFLICT);
                }
            } else if is_up {
                CONFLICT_DOWN_TICK.with(|c| c.set(0));
                CONFLICT_NOTIFIED.with(|n| n.set(false));
            }
        } else if is_down {
            // 按了别的键，不算纯长按右 Alt
            CONFLICT_DOWN_TICK.with(|c| c.set(0));
        }
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    // 正常语音模式：右 Alt（智能按住/点按口述）、右 Alt+空格（语音翻译）、右 Alt+回车（划词翻译）、右 Alt+V（重贴上次）
    if is_ralt {
        if is_down {
            let already = RALT_SWALLOWED.with(|c| c.get());
            if already {
                return 1; // 吞掉长按自动重复
            }
            if CTRL_DOWN.with(|c| c.get())
                || (SUPPRESS_ACTIVE.with_or_load() && !IS_RECORDING.load(Ordering::Relaxed)) {
                return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
            }
            RALT_SWALLOWED.with(|c| c.set(true));
            RALT_CANCELLED.with(|c| c.set(false));
            // 录音标记落后于消息队列。按物理顺序投递，免提二次按下由控制器判断。
            RALT_COMBO_USED.with(|c| c.set(false));
            notify(WM_APP_VOICE_DOWN);
            return 1;
        }
        if is_up && RALT_SWALLOWED.with(|c| c.get()) {
            RALT_SWALLOWED.with(|c| c.set(false));
            let cancelled = RALT_CANCELLED.with(|c| c.replace(false));
            let combo = RALT_COMBO_USED.with(|c| c.replace(false));
            if !cancelled && !combo {
                notify(WM_APP_VOICE_UP);
            }
            return 1;
        }
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    // 录音中或划词翻译卡片打开时按 Esc 立即取消/关闭
    if vk == VK_ESCAPE && is_down {
        if RALT_SWALLOWED.with(|c| c.get())
            || IS_RECORDING.load(Ordering::Relaxed)
            || OVERLAY_ESCAPE_ACTIVE.load(Ordering::Relaxed)
        {
            RALT_CANCELLED.with(|c| c.set(true));
            notify(WM_APP_VOICE_CANCEL);
            return 1;
        }
    }

    // 按住右 Alt 期间的快捷组合：Space=语音翻译，Enter=划词翻译，V=重贴上次
    if RALT_SWALLOWED.with(|c| c.get()) && !RALT_CANCELLED.with(|c| c.get()) {
        if vk == VK_SPACE || vk == VK_RETURN || vk == VK_V {
            if is_down {
                if !RALT_COMBO_USED.with(|c| c.get()) {
                    RALT_COMBO_USED.with(|c| c.set(true));
                    match vk {
                        VK_SPACE => notify(WM_APP_VOICE_TRANSLATE),
                        VK_RETURN => notify(WM_APP_VOICE_LOOKUP),
                        VK_V => notify(WM_APP_VOICE_REPASTE),
                        _ => {}
                    }
                }
            }
            return 1; // 吞掉组合键的 down/up，避免把空格/回车/v 打进目标窗口
        }
        // 按了其他任意键 -> 立即取消本次录音并放行该键
        if is_down {
            RALT_CANCELLED.with(|c| c.set(true));
            notify(WM_APP_VOICE_CANCEL);
        }
    }

    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

trait AtomicLoadExt {
    fn with_or_load(&self) -> bool;
}
impl AtomicLoadExt for AtomicBool {
    #[inline]
    fn with_or_load(&self) -> bool {
        self.load(Ordering::Relaxed)
    }
}
