use super::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetGUIThreadInfo, SendMessageTimeoutW, GUITHREADINFO, HWND_MESSAGE,
    SMTO_ABORTIFHUNG, SMTO_BLOCK,
};

/// 组词结束和切换输入框都会清空候选窗编号。通过当前焦点线程的桐家回调窗
/// 重新确认会话，不能仅凭应用名、进程号或上一次可见的候选框推断当前输入法。
pub(super) fn inspect_foreground_tsf(
    core: &ServiceCore,
    foreground: isize,
) -> (Option<u64>, OverlayAnchor, bool) {
    inspect_target(core, foreground, || unsafe {
        GetForegroundWindow() as isize
    })
}

fn inspect_target(
    core: &ServiceCore,
    foreground: isize,
    current_window: impl Fn() -> isize,
) -> (Option<u64>, OverlayAnchor, bool) {
    let mut anchor = OverlayAnchor {
        caret_x: 0,
        caret_y: 0,
        caret_h: 0,
        has_caret: false,
    };
    if foreground == 0 {
        return (None, anchor, false);
    }
    let mut pid = 0;
    let mut tid = unsafe { GetWindowThreadProcessId(foreground as HWND, &mut pid) };
    if tid == 0 || pid == 0 {
        return (None, anchor, false);
    }
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if unsafe { GetGUIThreadInfo(tid, &mut info) } != 0 && !info.hwndFocus.is_null() {
        tid = unsafe { GetWindowThreadProcessId(info.hwndFocus, &mut pid) };
    }
    let class = crate::to_wide(tj_ipc::TSF_NOTIFY_CLASS);
    let mut hwnd = std::ptr::null_mut();
    loop {
        hwnd = unsafe { FindWindowExW(HWND_MESSAGE, hwnd, class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return (None, anchor, false);
        }
        let mut host_pid = 0;
        let host_tid = unsafe { GetWindowThreadProcessId(hwnd, &mut host_pid) };
        if tid == 0 || tid != host_tid || pid != host_pid {
            continue;
        }
        // 跨线程查询不持有服务锁。只接收会话序号，不读取编辑框内容。
        let mut serial = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                tj_ipc::WM_APP_TSF_VOICE_TARGET,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                50,
                &mut serial,
            )
        };
        if ok == 0 || serial as u32 == u32::MAX || current_window() != foreground {
            return (None, anchor, true);
        }
        let mut map = core.sessions.lock().unwrap();
        let previous = map.iter().find_map(|(&id, slot)| {
            (slot.host_hwnd == hwnd as usize && id >> 32 == u64::from(pid)).then_some(id)
        });
        let Some(id) = resolve_session(pid, serial as u32, previous) else {
            continue;
        };
        let slot = core.get_or_create_session(&mut map, id);
        slot.host_hwnd = hwnd as usize;
        let composing = slot.session.is_composing();
        drop(map);
        let display = core.display.lock().unwrap();
        if display.active_session_id == id {
            let caret = display.caret;
            anchor = OverlayAnchor {
                caret_x: caret.x,
                caret_y: caret.y,
                caret_h: caret.h,
                has_caret: caret.x != 0 || caret.y != 0,
            };
            return (Some(id), anchor, composing || display.visible);
        }
        return (Some(id), anchor, composing);
    }
}

fn resolve_session(pid: u32, serial: u32, known: Option<u64>) -> Option<u64> {
    match serial {
        u32::MAX => None,
        0 => known.filter(|id| id >> 32 == u64::from(pid)),
        n => Some((u64::from(pid) << 32) | u64::from(n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_window_recovers_session_after_two_focus_resets() {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW,
            WNDCLASSW,
        };
        static ANSWER: AtomicUsize = AtomicUsize::new(123);
        unsafe extern "system" fn reply(w: HWND, msg: u32, p: usize, l: isize) -> isize {
            if msg == tj_ipc::WM_APP_TSF_VOICE_TARGET {
                ANSWER.load(Ordering::Relaxed) as isize
            } else {
                DefWindowProcW(w, msg, p, l)
            }
        }
        let Some(core) = crate::session_tests::test_core() else {
            return;
        };
        let class = crate::to_wide(tj_ipc::TSF_NOTIFY_CLASS);
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(reply),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            assert_ne!(RegisterClassW(&wc), 0);
            let w = CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            assert!(!w.is_null());
            let id = (u64::from(std::process::id()) << 32) | 123;
            for serial in [123, 0, 123] {
                ANSWER.store(serial, Ordering::Relaxed);
                core.display.lock().unwrap().active_session_id = 0;
                let (sid, _, suppressed) = inspect_target(&core, w as isize, || w as isize);
                assert_eq!(sid, Some(id));
                assert!(!suppressed);
            }
            assert!(inspect_target(&core, w as isize, || 0).2);
            ANSWER.store(u32::MAX as usize, Ordering::Relaxed);
            assert!(inspect_target(&core, w as isize, || w as isize).2);
            DestroyWindow(w);
            UnregisterClassW(class.as_ptr(), instance);
        }
    }

    #[test]
    fn recover_after_popup_reset_without_using_another_app_or_password_field() {
        let id = (87u64 << 32) | 9;
        assert_eq!(resolve_session(87, 9, None), Some(id));
        assert_eq!(resolve_session(87, 0, Some(id)), Some(id));
        assert_eq!(resolve_session(88, 0, Some(id)), None);
        assert_eq!(resolve_session(87, 0, None), None);
        assert_eq!(resolve_session(87, u32::MAX, Some(id)), None);
    }
}
