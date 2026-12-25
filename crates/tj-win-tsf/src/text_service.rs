use crate::display_attr::{
    register_input_display_attr_atom, TongjiaEnumDisplayAttr, TongjiaInputDisplayAttr,
};
use crate::edit_session::{ArmedPair, CommitCaret, EditAction, EmptyPair, TongjiaEditSession};
use crate::game_guard::{
    is_fullscreen_game_active, prefers_host_candidates, refresh_fullscreen_game_active,
};
use crate::guard::{guard_com, guard_com_err, guard_value};
use crate::guids::GUID_TONGJIA_DISPLAY_ATTR_INPUT;
use crate::langbar::LangBarController;
use crate::ui_element::UiLessController;
use crate::{dll_hinstance, module_dir};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;
use std::time::Instant;
use tj_ipc::{
    spawn_service_detached, CaretRect, IpcError, IpcRequest, IpcResponse, OutcomeKind, PipeClient,
    SpecialAction, PIPE_NAME, WM_APP_TSF_SYNC,
};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, GetKeyState, GetKeyboardState, ToUnicode, VK_ADD, VK_BACK,
    VK_CAPITAL, VK_CONTROL, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_LBUTTON, VK_LEFT, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_PRIOR,
    VK_RBUTTON, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_SUBTRACT,
    VK_TAB,
    VK_UP,
};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, ITfCompartment, ITfCompartmentEventSink,
    ITfCompartmentEventSink_Impl, ITfCompartmentMgr, ITfComposition, ITfCompositionSink,
    ITfCompositionSink_Impl, ITfContext, ITfDisplayAttributeInfo, ITfDisplayAttributeProvider,
    ITfDisplayAttributeProvider_Impl, ITfDocumentMgr, ITfKeyEventSink, ITfKeyEventSink_Impl,
    ITfKeystrokeMgr, ITfSource, ITfTextInputProcessor, ITfTextInputProcessorEx,
    ITfTextInputProcessorEx_Impl, ITfTextInputProcessor_Impl, ITfThreadMgr,
    ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl,
    GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
    TF_CONVERSIONMODE_ALPHANUMERIC, TF_CONVERSIONMODE_NATIVE, TF_ES_ASYNCDONTCARE, TF_ES_READ,
    TF_ES_READWRITE, TF_ES_SYNC, TF_E_SYNCHRONOUS, TF_INVALID_COOKIE, TF_S_ASYNC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetWindowLongPtrW, PostMessageW, RegisterClassW, SetWindowLongPtrW, SetWindowsHookExW,
    UnhookWindowsHookEx, GWLP_USERDATA, HC_ACTION, HHOOK, HWND_MESSAGE, MSGFLT_ALLOW,
    WH_KEYBOARD, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
};
use windows_core::{implement, BOOL, GUID, IUnknownImpl, Interface, PCWSTR, Ref, Result};

#[path = "input_queue.rs"]
mod input_queue;

#[cfg(test)]
#[path = "game_tests.rs"]
mod game_tests;

static NEXT_SESSION_ID: AtomicU32 = AtomicU32::new(1);
static REGISTER_NOTIFY_CLASS: Once = Once::new();
/// 线程内 WH_KEYBOARD 钩子 / TSF 检测到单按 Shift 抬起后投递到隐藏回调窗，
/// 在消息循环顶层安全执行 ShiftTap + 异步提交打字态（彻底绕过 OnTestKeyUp 只读锁与 Chromium 吞 Shift KeyUp！）
const WM_APP_SHIFT_TAP: u32 = WM_APP_TSF_SYNC + 1;

#[derive(Default)]
struct ThreadShiftHook {
    hook: Option<HHOOK>,
    notify_hwnd: isize,
    shift_down: bool,
    cancelled: bool,
    down_at: Option<Instant>,
}

thread_local! {
    static THREAD_SHIFT_HOOK: RefCell<ThreadShiftHook> = RefCell::new(ThreadShiftHook::default());
}

fn note_shift_key_down(is_repeat: bool) {
    THREAD_SHIFT_HOOK.with(|cell| {
        let mut h = cell.borrow_mut();
        if !is_repeat && !h.shift_down {
            if [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|vk| is_key_down(vk.0)) {
                return;
            }
            // 消费掉按下 Shift 之前的鼠标按键 bit0 历史位，确保后续只检测 Shift 按下期间的新点击
            unsafe {
                let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_RBUTTON.0 as i32);
                let _ = GetAsyncKeyState(VK_MBUTTON.0 as i32);
            }
            h.shift_down = true;
            h.cancelled = false;
            h.down_at = Some(Instant::now());
        }
    });
}

fn cancel_shift_alone() {
    THREAD_SHIFT_HOOK.with(|cell| {
        let mut h = cell.borrow_mut();
        h.shift_down = false;
        h.cancelled = true;
        h.down_at = None;
    });
}

/// 原子消费单按 Shift 资格并异步投递 WM_APP_SHIFT_TAP（WH_KEYBOARD 与 TSF 共用，严格保证只触发 1 次！）
fn try_fire_shift_tap(fallback_hwnd: isize) {
    let target_hwnd = THREAD_SHIFT_HOOK.with(|cell| {
        let mut h = cell.borrow_mut();
        let valid = h.shift_down
            && !h.cancelled
            && h.down_at
                .is_some_and(|t| t.elapsed().as_millis() <= 400);
        h.shift_down = false;
        h.cancelled = true;
        h.down_at = None;
        if !valid {
            return 0;
        }
        // Shift+鼠标左右中键点击/拖拽，或 Shift+Ctrl/Alt/Win 系统组合键（如 Win+Shift+S）期间绝不误切
        let mouse_or_mod_used = unsafe {
            let l = GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16;
            let r = GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16;
            let m = GetAsyncKeyState(VK_MBUTTON.0 as i32) as u16;
            let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) as u16;
            let alt = GetAsyncKeyState(VK_MENU.0 as i32) as u16;
            let lwin = GetAsyncKeyState(VK_LWIN.0 as i32) as u16;
            let rwin = GetAsyncKeyState(VK_RWIN.0 as i32) as u16;
            // Ctrl 等按键的低位可能来自之前的快捷键，不能用来否决本次单按。
            ((l | r | m) & 0x8001) != 0 || ((ctrl | alt | lwin | rwin) & 0x8000) != 0
        };
        if mouse_or_mod_used {
            return 0;
        }
        if h.notify_hwnd != 0 {
            h.notify_hwnd
        } else {
            fallback_hwnd
        }
    });
    if target_hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(target_hwnd as *mut _)), WM_APP_SHIFT_TAP, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn thread_keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    guard_value("thread_keyboard_hook_proc", (), || {
        if code == HC_ACTION as i32 {
            let vk = wparam.0 as u16;
            let bits = lparam.0 as usize;
            let is_up = (bits & (1usize << 31)) != 0;
            let was_down = (bits & (1usize << 30)) != 0;
            if is_shift_vk(vk) {
                if is_up {
                    try_fire_shift_tap(0);
                } else {
                    note_shift_key_down(was_down);
                }
            } else if !is_up {
                cancel_shift_alone();
            }
        }
    });
    // guard_value 的默认值会立即求值，不能在那里调用下一钩子。
    CallNextHookEx(None, code, wparam, lparam)
}

fn install_thread_shift_hook(notify_hwnd: isize) {
    if notify_hwnd == 0 {
        return;
    }
    THREAD_SHIFT_HOOK.with(|cell| {
        let mut h = cell.borrow_mut();
        if let Some(old) = h.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(old);
            }
        }
        h.notify_hwnd = notify_hwnd;
        h.shift_down = false;
        h.cancelled = false;
        h.down_at = None;
        unsafe {
            let tid = GetCurrentThreadId();
            if let Ok(hh) = SetWindowsHookExW(WH_KEYBOARD, Some(thread_keyboard_hook_proc), None, tid) {
                h.hook = Some(hh);
            }
        }
    });
}

fn uninstall_thread_shift_hook(notify_hwnd: isize) {
    THREAD_SHIFT_HOOK.with(|cell| {
        let mut h = cell.borrow_mut();
        if notify_hwnd == 0 || h.notify_hwnd == notify_hwnd {
            if let Some(old) = h.hook.take() {
                unsafe {
                    let _ = UnhookWindowsHookEx(old);
                }
            }
            h.notify_hwnd = 0;
            h.shift_down = false;
            h.cancelled = false;
            h.down_at = None;
        }
    });
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

struct InnerState {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    thread_mgr_sink_cookie: u32,
    conversion_comp: Option<ITfCompartment>,
    conversion_sink_cookie: u32,
    applying_compartment: bool,
    langbar: Option<LangBarController>,
    notify_hwnd: isize,
    session_id: u64,
    pipe: Option<PipeClient>,
    pipe_retry_after: Option<Instant>,
    pending_keys: Option<input_queue::Pending>,
    chinese_mode: bool,
    chinese_punctuation: bool,
    traditional_mode: bool,
    auto_pair_punctuation: bool,
    corner_quotes: bool,
    game_mode_guard: bool,
    prefer_host_candidates: bool,
    ui_less: Rc<RefCell<UiLessController>>,
    deferred_mode: bool,
    deferred_trigger_key: u8,
    deferred_buf: String,
    deferred_last_key_at: Option<Instant>,
    deferred_converted_text: Option<String>,
    auto_pair_armed: ArmedPair,
    recent_range: crate::edit_session::RecentRange,
    reselecting: bool,
    continuing: bool,
    /// 长按 Backspace 删空预编辑后的自动重复抑制：防止松手前惯性误删已上屏正文
    suppress_back_repeat: bool,
    in_password_field: bool,
    caps_on: bool,
    is_composing: bool,
    tab_owned: bool,
    /// 空闲态按 Tab / Alt+/ 探查到光标前已有中文续词时暂存 `(context_before, force_in_code)`
    pending_cursor_continue: Option<(String, bool)>,
    last_caret: Option<CaretRect>,
    input_attr_atom: u32,
    /// 刚上屏中文词的剩余待退格字数与 8 秒有效期（用于「误选后立刻退格删光」无感自动降权）
    recent_commit_chars_left: usize,
    recent_commit_deadline: Option<Instant>,
    /// 裸输入前缀缓存（数字/邮箱/IP/网址等，用于不打扰的 Tab 自动补全与手打完成后的静默记忆）
    bare_prefix: String,
    bare_prefix_at: Option<Instant>,
    personal_hint_suffix: Option<String>,
    /// 最近直通输入的 ASCII 尾串（用于在不支持 TSF 回读的宿主中判断英文/数字后自动半角句点）
    last_passthrough_ctx: String,
    last_passthrough_at: Option<Instant>,
}

impl InnerState {
    // 免切换只增强英文直输，中文侧仍正常组词。
    fn deferred_active(&self) -> bool {
        self.deferred_mode && !self.chinese_mode && !self.in_password_field
    }

    fn clear_deferred(&mut self) {
        self.deferred_buf.clear();
        self.deferred_converted_text = None;
        self.deferred_last_key_at = None;
    }

    fn has_deferred_input(&mut self) -> bool {
        if self.deferred_last_key_at.is_some_and(|t| t.elapsed().as_secs() >= 20) {
            self.clear_deferred();
        }
        self.deferred_converted_text.is_some() || !self.deferred_buf.trim().is_empty()
    }

    fn update_mode(&mut self, resp: &IpcResponse) {
        if self.chinese_mode != resp.chinese_mode {
            self.clear_deferred();
            self.recent_range = Rc::default();
            self.bare_prefix.clear();
            self.personal_hint_suffix = None;
            self.continuing = false;
            self.reselecting = false;
        }
        self.chinese_mode = resp.chinese_mode;
        self.chinese_punctuation = resp.chinese_punctuation;
        self.traditional_mode = resp.traditional_mode;
        self.auto_pair_punctuation = resp.auto_pair_punctuation;
        self.corner_quotes = resp.corner_quotes;
        self.game_mode_guard = resp.game_mode_guard;
        if self.deferred_mode != resp.deferred_mode || self.deferred_trigger_key != resp.deferred_trigger_key {
            self.clear_deferred();
        }
        self.deferred_mode = resp.deferred_mode;
        self.deferred_trigger_key = resp.deferred_trigger_key;
    }
}

struct SyncCallbackCtx {
    state: Rc<RefCell<InnerState>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
}

unsafe extern "system" fn notify_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    guard_value("notify_wnd_proc", LRESULT(0), || {
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_TIMER && wparam.0 == input_queue::TIMER {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SyncCallbackCtx;
            if !ptr.is_null() {
                let state = (*ptr).state.clone();
                input_queue::tick(&state);
            }
            return LRESULT(0);
        }
        if msg == tj_ipc::WM_APP_TSF_VOICE_TARGET {
            let unavailable = LRESULT(u32::MAX as isize);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SyncCallbackCtx;
            if ptr.is_null() {
                return unavailable;
            }
            let Ok(st) = (*ptr).state.try_borrow() else { return unavailable };
            if st.in_password_field || st.is_composing || st.thread_mgr.is_none() {
                return unavailable;
            }
            return LRESULT(st.session_id as u32 as isize);
        }
        if msg == WM_APP_TSF_SYNC {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SyncCallbackCtx;
            if !ptr.is_null() {
                let cb = &*ptr;
                if !input_queue::defer_notice(&cb.state, msg) {
                    handle_async_mouse_sync(&cb.state, &cb.composition);
                }
            }
            return LRESULT(0);
        }
        if msg == WM_APP_SHIFT_TAP {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SyncCallbackCtx;
            if !ptr.is_null() {
                let cb = &*ptr;
                if !input_queue::defer_notice(&cb.state, msg) {
                    handle_async_shift_tap(&cb.state, &cb.composition);
                }
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    })
}

fn create_notify_window(
    state: Rc<RefCell<InnerState>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    prefer_host_candidates: bool,
) -> isize {
    let class_name = to_wide(tj_ipc::TSF_NOTIFY_CLASS);
    let hinst = dll_hinstance();
    REGISTER_NOTIFY_CLASS.call_once(|| unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(notify_wnd_proc),
            hInstance: hinst,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });

    unsafe {
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst),
            None,
        ) else {
            return 0;
        };
        if hwnd.0.is_null() {
            return 0;
        }
        // 放行跨完整性级别/AppContainer 的自定义消息，确保 Win11 记事本与 Edge 也能 0.1ms 实时收到鼠标点选与 Shift 切换！
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_APP_TSF_SYNC, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(hwnd, tj_ipc::WM_APP_TSF_VOICE_TARGET, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_APP_SHIFT_TAP, MSGFLT_ALLOW, None);
        let ctx = Box::new(SyncCallbackCtx { state, composition });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);
        let raw = hwnd.0 as isize;
        // 全屏游戏进程不挂线程 WH_KEYBOARD 钩子，降低延迟与反作弊干扰；桌面应用继续保留解决 Chromium 吞 Shift KeyUp
        if !refresh_fullscreen_game_active() && !prefer_host_candidates {
            install_thread_shift_hook(raw);
        }
        raw
    }
}

fn destroy_notify_window(raw_hwnd: isize) {
    uninstall_thread_shift_hook(raw_hwnd);
    if raw_hwnd == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(raw_hwnd as *mut _);
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SyncCallbackCtx;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        if !ptr.is_null() {
            drop(Box::from_raw(ptr));
        }
    }
}

/// 按场景为不同 IPC 请求分配硬读写超时，杜绝后台偶发抖动阻塞前景应用或游戏主线程。
fn ipc_call_timeout_ms(req: &IpcRequest, in_game: bool) -> u32 {
    let is_panel_action = matches!(
        req,
        IpcRequest::SettingsRpc { .. }
            | IpcRequest::HandleSpecial {
                action: SpecialAction::OpenSettings
                    | SpecialAction::OpenClipboard
                    | SpecialAction::OpenCustomPhrases
                    | SpecialAction::OpenSnippets
                    | SpecialAction::OpenDict
                    | SpecialAction::ShowTrayMenu { .. },
                ..
            }
    );
    if matches!(req, IpcRequest::UpdateCaret { .. }) {
        12
    } else if is_panel_action {
        500
    } else if in_game {
        60
    } else {
        150
    }
}

fn ensure_pipe(st: &mut InnerState, in_game: bool) {
    if st.pipe.is_none() {
        // 快速熔断：若刚连接失败过，退避期内直接跳过重试，绝不反复阻塞游戏/宿主主线程！
        if let Some(until) = st.pipe_retry_after {
            if Instant::now() < until {
                return;
            }
        }
        let timeout_ms = if in_game { 40 } else { 120 };
        if let Ok(c) = PipeClient::connect(PIPE_NAME, timeout_ms) {
            st.pipe = Some(c);
            st.pipe_retry_after = None;
        } else if let Some(dir) = module_dir() {
            let svc = dir.join("tj-win-svc.exe");
            if svc.exists() {
                let _ = spawn_service_detached(&svc);
                let tries = if in_game { 3 } else { 10 };
                for _ in 0..tries {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    if let Ok(c) = PipeClient::connect(PIPE_NAME, timeout_ms) {
                        st.pipe = Some(c);
                        st.pipe_retry_after = None;
                        break;
                    }
                }
            }
            if st.pipe.is_none() {
                st.pipe_retry_after = Some(Instant::now() + std::time::Duration::from_millis(500));
            }
        }
    }
}

fn send_ipc_with_state(state: &Rc<RefCell<InnerState>>, req: &IpcRequest) -> Option<IpcResponse> {
    let mut st = state.borrow_mut();
    if st.pending_keys.is_some() { return None }
    let in_game = is_fullscreen_game_active();
    ensure_pipe(&mut st, in_game);
    if let Some(client) = st.pipe.as_mut() {
        let call_timeout_ms = ipc_call_timeout_ms(req, in_game);
        match client.call_with_timeout(req, call_timeout_ms) {
            Ok(resp) => {
                st.pipe_retry_after = None;
                return Some(resp);
            }
            Err(IpcError::Timeout(_)) => {
                // 服务端正忙或阻塞：立即弃管并短暂退避，绝不二次同步重试叠高宿主线程延迟。
                st.pipe = None;
                // A dropped caret correction must not suppress the next typing burst.
                st.pipe_retry_after = in_game.then(|| Instant::now() + std::time::Duration::from_millis(1500));
                return None;
            }
            Err(_) => {
                // 断管/服务重启：允许快速重连重试一次，仍受严格读写超时保护。
                st.pipe = None;
                let reconn_timeout = if in_game { 40 } else { 80 };
                if let Ok(mut c) = PipeClient::connect(PIPE_NAME, reconn_timeout) {
                    if let Ok(resp) = c.call_with_timeout(req, call_timeout_ms) {
                        st.pipe = Some(c);
                        st.pipe_retry_after = None;
                        return Some(resp);
                    }
                }
                st.pipe_retry_after = Some(Instant::now() + std::time::Duration::from_secs(3));
            }
        }
    }
    None
}

// 同步按键和异步 Shift / 鼠标回调共用同一候选会话。调用宿主前释放状态借用。
fn end_ui_less_session(state: &Rc<RefCell<InnerState>>) {
    let (tm, sid, ui) = {
        let st = state.borrow();
        (st.thread_mgr.clone(), st.session_id, Rc::clone(&st.ui_less))
    };
    let changed = ui
        .try_borrow_mut()
        .ok()
        .and_then(|mut ui| ui.end(tm.as_ref()));
    if let Some(ui_less) = changed {
        let _ = send_ipc_with_state(
            state,
            &IpcRequest::SetUiLess {
                session_id: sid,
                ui_less,
            },
        );
    }
}

// 重选只读取原范围。预览不建立新的行内组合，按数字或点击后再同步复核并写入。
fn check_mark(
    state: &Rc<RefCell<InnerState>>,
    composition: &Rc<RefCell<Option<ITfComposition>>>,
    context: &ITfContext,
    replacement: Option<String>,
) -> bool {
    let (cid, mark, continuing) = {
        let st = state.borrow();
        if st.in_password_field { return false }
        let mark = st.recent_range.borrow().clone();
        (st.client_id, mark, st.continuing)
    };
    let Some(mark) = mark else { return false };
    let matched = Rc::new(std::cell::Cell::new(false));
    let next = (continuing && replacement.is_some()).then(crate::edit_session::RecentRange::default);
    let flags = if replacement.is_some() { TF_ES_READWRITE } else { TF_ES_READ };
    let session = TongjiaEditSession::new(
        context.clone(), composition.clone(),
        EditAction::CheckCommit { mark, replacement, matched: matched.clone(), next: next.clone() },
    );
    unsafe { let _ = context.RequestEditSession(cid, &session, TF_ES_SYNC | flags); }
    if let Some(next) = next {
        state.borrow_mut().recent_range = next;
    }
    matched.get()
}

fn handle_reselect_response(
    state: &Rc<RefCell<InnerState>>,
    composition: &Rc<RefCell<Option<ITfComposition>>>,
    context: &ITfContext,
    resp: &IpcResponse,
) -> bool {
    if !state.borrow().reselecting {
        return resp.kind == OutcomeKind::Commit && resp.replace_expected.is_some();
    }
    if resp.is_composing { return true }
    let text = resp.commit_text.as_ref().filter(|s| !s.is_empty());
    let pure_append = resp.replace_expected.as_deref() == Some("");
    let changed = if pure_append {
        if resp.kind == OutcomeKind::Commit {
            if let Some(t) = text {
                let cid = state.borrow().client_id;
                let edit = TongjiaEditSession::new(
                    context.clone(),
                    composition.clone(),
                    EditAction::Commit {
                        text: t.clone(),
                        caret: CommitCaret::End,
                    },
                );
                unsafe {
                    context
                        .RequestEditSession(cid, &edit, TF_ES_SYNC | TF_ES_READWRITE)
                        .is_ok()
                }
            } else {
                false
            }
        } else {
            false
        }
    } else {
        resp.kind == OutcomeKind::Commit
            && text.is_some()
            && state
                .borrow()
                .recent_range
                .borrow()
                .as_ref()
                .is_some_and(|m| Some(&m.text) == resp.replace_expected.as_ref())
            && check_mark(state, composition, context, text.cloned())
    };
    let (sid, hh) = {
        let mut st = state.borrow_mut();
        st.reselecting = false;
        st.is_composing = false;
        let continuing = std::mem::take(&mut st.continuing);
        if changed && st.deferred_active() {
            if continuing {
                st.clear_deferred();
            } else {
                st.deferred_converted_text = text.cloned();
                st.deferred_last_key_at = Some(Instant::now());
            }
        }
        // Esc 后仍可在原位置重新打开。确认成功时已记录新插入的范围。
        if !continuing || (resp.kind == OutcomeKind::Commit && !changed) {
            st.recent_range = Rc::default();
        }
        (st.session_id, st.notify_hwnd as usize)
    };
    if resp.kind == OutcomeKind::Commit {
        let _ = send_ipc_with_state(state, &IpcRequest::HandleSpecial {
            session_id: sid, action: SpecialAction::ConfirmReselect { written: changed },
            caret: None, host_hwnd: hh,
        });
    }
    true
}

fn reselect_shortcut(vk: u16) -> bool {
    vk == VK_SPACE.0 && is_key_down(VK_CONTROL.0) && is_key_down(VK_SHIFT.0)
        && !is_key_down(VK_MENU.0)
}

/// 宿主线程收到 tj-win-svc 投递的 WM_APP_TSF_SYNC 后，立即把鼠标点选结果上屏或刷新行内拼音！
fn handle_async_mouse_sync(
    state: &Rc<RefCell<InnerState>>,
    composition: &Rc<RefCell<Option<ITfComposition>>>,
) {
    let (tm, cid, sid) = {
        let st = state.borrow();
        (st.thread_mgr.clone(), st.client_id, st.session_id)
    };
    let Some(tm) = tm else {
        return;
    };
    let Some(resp) = send_ipc_with_state(state, &IpcRequest::PollPendingCommit { session_id: sid })
    else {
        return;
    };
    if resp.kind == OutcomeKind::PassThrough || resp.kind == OutcomeKind::Pong {
        return;
    }
    if !resp.is_composing {
        end_ui_less_session(state);
    }

    let caps = is_caps_lock_on();
    let mode_changed = {
        let mut st = state.borrow_mut();
        let changed = st.chinese_mode != resp.chinese_mode
            || st.traditional_mode != resp.traditional_mode || st.caps_on != caps;
        st.update_mode(&resp);
        st.caps_on = caps;
        st.is_composing = resp.is_composing;
        if resp.kind == OutcomeKind::Commit {
            st.recent_commit_chars_left = 0;
            st.recent_commit_deadline = None;
            st.bare_prefix.clear();
            st.bare_prefix_at = None;
            st.personal_hint_suffix = None;
        }
        changed
    };
    if mode_changed {
        TongjiaTextService::sync_taskbar_compartment_inner(
            state, resp.chinese_mode, caps, resp.traditional_mode, true,
        );
    }
    let Some(context) = (unsafe { tm.GetFocus().ok().and_then(|doc| doc.GetTop().ok()) }) else {
        return;
    };

    if handle_reselect_response(state, composition, &context, &resp) { return }
    match resp.kind {
        OutcomeKind::Commit => {
            if let Some(text) = &resp.commit_text {
                let armed = state.borrow().auto_pair_armed.clone();
                let session = TongjiaEditSession::new(
                    context.clone(),
                    Rc::clone(composition),
                    candidate_commit(&resp, text, None, armed, state.borrow().recent_range.clone()),
                );
                unsafe {
                    let _ = context.RequestEditSession(
                        cid,
                        &session,
                        TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                    );
                }
            }
        }
        OutcomeKind::Consumed => {
            let atom = state.borrow().input_attr_atom;
            let action = if resp.is_composing {
                EditAction::UpdateExistingPreedit {
                    text: resp.preedit,
                    display_attr_atom: atom,
                }
            } else {
                EditAction::Cancel
            };
            let session = TongjiaEditSession::new(context.clone(), Rc::clone(composition), action);
            unsafe {
                let _ = context.RequestEditSession(
                    cid,
                    &session,
                    TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                );
            }
        }
        OutcomeKind::PassThrough | OutcomeKind::Pong => {}
    }
}

/// 消息循环顶层异步执行单按 Shift 切换：
/// 1) 脱离 TSF OnTestKeyUp 只读锁限制，正在打字时也能 100% 用 TF_ES_ASYNCDONTCARE 提交原样字母并结束 Composition；
/// 2) 同步更新 Windows 11 任务栏 Compartment 与深黑文字 LangBar 指示器图标！
fn handle_async_shift_tap(
    state: &Rc<RefCell<InnerState>>,
    composition: &Rc<RefCell<Option<ITfComposition>>>,
) {
    if state.borrow().in_password_field {
        return;
    }
    handle_mode_action(state, composition, SpecialAction::ShiftTap);
}

fn handle_mode_action(
    state: &Rc<RefCell<InnerState>>,
    composition: &Rc<RefCell<Option<ITfComposition>>>,
    action: SpecialAction,
) {
    let (tm, cid, sid, hh, last_caret, game_guard) = {
        let st = state.borrow();
        (
            st.thread_mgr.clone(),
            st.client_id,
            st.session_id,
            st.notify_hwnd as usize,
            st.last_caret,
            st.game_mode_guard,
        )
    };
    // 全屏游戏防误触：冲刺/静步短按 Shift 绝不误切回中文！
    if action == SpecialAction::ShiftTap && game_guard && is_fullscreen_game_active() {
        return;
    }
    let Some(resp) = send_ipc_with_state(
        state,
        &IpcRequest::HandleSpecial {
            session_id: sid,
            action,
            caret: last_caret,
            host_hwnd: hh,
        },
    ) else {
        return;
    };

    if !resp.is_composing {
        end_ui_less_session(state);
    }
    let caps = is_caps_lock_on();
    {
        let mut st = state.borrow_mut();
        st.update_mode(&resp);
        st.caps_on = caps;
        st.is_composing = resp.is_composing;
    }
    TongjiaTextService::sync_taskbar_compartment_inner(
        state, resp.chinese_mode, caps, resp.traditional_mode, true,
    );

    // 若刚才正在打字状态，提交原样字母并彻底结束 Composition
    let Some(tm_ref) = tm else {
        return;
    };
    let has_comp = composition.borrow().is_some();
    if resp.kind == OutcomeKind::Commit || has_comp {
        let ctx_opt = unsafe {
            tm_ref
                .GetFocus()
                .ok()
                .and_then(|doc| doc.GetTop().ok())
        };
        if let Some(context) = ctx_opt {
            let action = if let Some(text) = resp.commit_text {
                EditAction::Commit { text, caret: CommitCaret::End }
            } else {
                EditAction::Cancel
            };
            let session = TongjiaEditSession::new(context.clone(), Rc::clone(composition), action);
            unsafe {
                let _ = context.RequestEditSession(
                    cid,
                    &session,
                    TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                );
            }
        }
    }
}

#[implement(
    ITfTextInputProcessor,
    ITfTextInputProcessorEx,
    ITfThreadMgrEventSink,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfCompartmentEventSink,
    ITfDisplayAttributeProvider
)]
pub struct TongjiaTextService {
    state: Rc<RefCell<InnerState>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
}

impl TongjiaTextService {
    pub fn create() -> ITfTextInputProcessorEx {
        crate::dll_add_ref();
        Self {
            state: Rc::new(RefCell::new(InnerState {
                thread_mgr: None,
                client_id: 0,
                thread_mgr_sink_cookie: TF_INVALID_COOKIE,
                conversion_comp: None,
                conversion_sink_cookie: TF_INVALID_COOKIE,
                applying_compartment: false,
                langbar: None,
                notify_hwnd: 0,
                // 所有进程共用服务端会话表，各进程的本地计数器却都从 1 开始。
                session_id: (u64::from(std::process::id()) << 32)
                    | u64::from(NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed)),
                pipe: None,
                pipe_retry_after: None,
                pending_keys: None,
                chinese_mode: true,
                chinese_punctuation: true,
                traditional_mode: false,
                auto_pair_punctuation: true,
                corner_quotes: false,
                game_mode_guard: true,
                prefer_host_candidates: false,
                ui_less: Rc::default(),
                deferred_mode: false,
                deferred_trigger_key: 0,
                deferred_buf: String::new(),
                deferred_last_key_at: None,
                deferred_converted_text: None,
                auto_pair_armed: Rc::default(),
                recent_range: Rc::default(),
                reselecting: false,
                continuing: false,
                suppress_back_repeat: false,
                in_password_field: false,
                caps_on: is_caps_lock_on(),
                is_composing: false,
                tab_owned: false,
                pending_cursor_continue: None,
                last_caret: None,
                input_attr_atom: 0,
                recent_commit_chars_left: 0,
                recent_commit_deadline: None,
                bare_prefix: String::new(),
                bare_prefix_at: None,
                personal_hint_suffix: None,
                last_passthrough_ctx: String::new(),
                last_passthrough_at: None,
            })),
            composition: Rc::new(RefCell::new(None)),
        }
        .into()
    }

    fn host_hwnd(&self) -> usize {
        self.state.borrow().notify_hwnd as usize
    }

    fn send_ipc(&self, req: &IpcRequest) -> Option<IpcResponse> {
        send_ipc_with_state(&self.state, req)
    }

    /// 同步 Windows 11 任务栏「中/英/A」输入模式隔间与 LangBar 按钮
    /// 关键：彻底脱离 self.state 的 RefCell 借用后再调用任何 COM 方法，先更新 Compartment 再广播 OnUpdate，
    /// 杜绝重入 borrow_mut() 崩溃，并保证任务栏重绘时读取到最新状态！
    fn sync_taskbar_compartment(&self, chinese_mode: bool, caps_on: bool, traditional_mode: bool) {
        Self::sync_taskbar_compartment_inner(&self.state, chinese_mode, caps_on, traditional_mode, true);
    }

    fn sync_taskbar_compartment_if_changed(
        &self,
        chinese_mode: bool,
        caps_on: bool,
        traditional_mode: bool,
    ) {
        Self::sync_taskbar_compartment_inner(&self.state, chinese_mode, caps_on, traditional_mode, false);
    }

    fn sync_taskbar_compartment_inner(
        state: &Rc<RefCell<InnerState>>,
        chinese_mode: bool,
        caps_on: bool,
        traditional_mode: bool,
        force_langbar: bool,
    ) {
        let (tm, cid, lb_handle) = {
            let mut st = state.borrow_mut();
            st.applying_compartment = true;
            (
                st.thread_mgr.clone(),
                st.client_id,
                st.langbar.as_ref().map(|l| l.clone_handle()),
            )
        };
        if let Some(tm) = tm {
            unsafe {
                if let Ok(mgr) = tm.cast::<ITfCompartmentMgr>() {
                    if let Ok(open_comp) = mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE) {
                        let v = VARIANT::from(1i32);
                        let _ = open_comp.SetValue(cid, &v);
                    }
                    if let Ok(mode_comp) =
                        mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION)
                    {
                        let effective_cn = chinese_mode && !caps_on;
                        let flags = if effective_cn {
                            TF_CONVERSIONMODE_NATIVE as i32
                        } else {
                            TF_CONVERSIONMODE_ALPHANUMERIC as i32
                        };
                        let v = VARIANT::from(flags);
                        let _ = mode_comp.SetValue(cid, &v);
                    }
                }
            }
        }
        state.borrow_mut().applying_compartment = false;
        if let Some(lb) = lb_handle {
            lb.update_state(chinese_mode, caps_on, traditional_mode, force_langbar);
        }
    }

    fn query_current_caret(&self, context: &ITfContext) -> Option<CaretRect> {
        let cid = self.state.borrow().client_id;
        let out_caret = Rc::new(RefCell::new(None));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::QueryCaret {
                out_caret: Rc::clone(&out_caret),
            },
        );
        unsafe {
            let _ = context.RequestEditSession(cid, &session, TF_ES_SYNC | TF_ES_READ);
        }
        let found = *out_caret.borrow();
        if found.is_some() {
            self.state.borrow_mut().last_caret = found;
        }
        found.or(self.state.borrow().last_caret)
    }

    /// 读取宿主真实焦点窗口句柄（与隐藏回调窗 notify_hwnd 区分，用于服务端精准识别同进程跨窗口切换）
    fn query_focus_hwnd(&self, context: &ITfContext) -> usize {
        unsafe {
            if let Ok(view) = context.GetActiveView() {
                if let Ok(hwnd) = view.GetWnd() {
                    if !hwnd.0.is_null() {
                        return hwnd.0 as usize;
                    }
                }
            }
            let fg = GetFocus();
            if !fg.0.is_null() {
                fg.0 as usize
            } else {
                0
            }
        }
    }

    /// TSF 可能从 RequestEditSession 本身或会话结果返回 TF_E_SYNCHRONOUS。
    /// 只在未取得写锁时重试同一个会话。返回 true 表示已异步排队，不能再提交同一按键。
    fn request_edit_session_rw(
        context: &ITfContext,
        cid: u32,
        session: &windows::Win32::UI::TextServices::ITfEditSession,
        allow_async: bool,
    ) -> bool {
        unsafe {
            let result = context.RequestEditSession(cid, session, TF_ES_SYNC | TF_ES_READWRITE)
                .unwrap_or_else(|e| e.code());
            if allow_async && result == TF_E_SYNCHRONOUS {
                return context.RequestEditSession(cid, session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)
                    .is_ok_and(|hr| hr == TF_S_ASYNC);
            }
            result == TF_S_ASYNC
        }
    }

    /// 读取当前输入框是否为密码/隐私框，并在非密码框且宿主支持回读时返回 Some(上文)；回读失败返回 None 保留已记忆上文
    fn query_context_and_privacy(&self, context: &ITfContext) -> (Option<String>, bool, bool) {
        let cid = self.state.borrow().client_id;
        let out_context = Rc::new(RefCell::new(String::new()));
        let out_is_password = Rc::new(RefCell::new(None));
        let out_supported = Rc::new(RefCell::new(false));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::QueryContextAndPrivacy {
                out_context: Rc::clone(&out_context),
                out_is_password: Rc::clone(&out_is_password),
                out_supported: Rc::clone(&out_supported),
            },
        );
        unsafe {
            let _ = context.RequestEditSession(cid, &session, TF_ES_SYNC | TF_ES_READ);
        }
        let scope = *out_is_password.borrow();
        let is_pwd = scope.unwrap_or(false);
        let supported = *out_supported.borrow();
        let ctx_opt = if supported && !is_pwd {
            Some(out_context.borrow().clone())
        } else {
            None
        };
        (ctx_opt, is_pwd, scope == Some(false))
    }

    /// 同一次写锁内决定包裹选区或补全空对，避免两次请求之间选区变化。
    fn try_open_pair(
        &self,
        context: &ITfContext,
        open: &'static str,
        close: &'static str,
        auto: bool,
    ) -> bool {
        let cid = self.state.borrow().client_id;
        let pair = matching_pair(open, close).filter(|_| auto);
        let inserted = Rc::new(RefCell::new(false));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::OpenPair {
                open,
                close,
                auto: pair.map(|text| (text, self.state.borrow().auto_pair_armed.clone())),
                inserted: inserted.clone(),
            },
        );
        // 仅尝试包裹时，无选区还需要让本次按键走普通标点路径。
        let queued = Self::request_edit_session_rw(context, cid, &session, pair.is_some());
        let handled = *inserted.borrow();
        queued || handled
    }

    /// 光标紧邻右侧已存在对应闭合符号时直接右移跳过，避免重复输出 `（））` / `“””`
    fn try_skip_closing_pair(
        &self,
        context: &ITfContext,
        closers: &'static str,
        previous: Option<EmptyPair>,
    ) -> bool {
        let cid = self.state.borrow().client_id;
        let matching = previous.filter(|p| p.text.ends_with(|c: char| closers.contains(c)));
        let fresh = matching
            .filter(|p| p.accept_close)
            .map(|p| (p.text, self.state.borrow().auto_pair_armed.clone()));
        let out_skipped = Rc::new(RefCell::new(false));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::SkipClosingPairIfNextMatches {
                closers,
                fresh,
                out_skipped: Rc::clone(&out_skipped),
            },
        );
        // 只为刚补出的匹配闭符排队，普通右括号仍需在未匹配时交给常规上屏。
        let queued = Self::request_edit_session_rw(context, cid, &session, matching.is_some());
        let skipped = *out_skipped.borrow();
        queued || skipped
    }

    /// 光标恰好位于成对空符号正中间时按 Backspace 一键连删整对，成功返回 true
    fn try_delete_empty_pair(&self, context: &ITfContext, pair: &'static str) -> bool {
        let cid = self.state.borrow().client_id;
        let out_deleted = Rc::new(RefCell::new(false));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::DeleteEmptyPairIfAny {
                pair,
                out_deleted: Rc::clone(&out_deleted),
            },
        );
        let queued = Self::request_edit_session_rw(context, cid, &session, true);
        let deleted = *out_deleted.borrow();
        queued || deleted
    }

    /// 免切换延迟转换安全原地替换：严格校验光标前原文一致后替换为目标文本，成功返回 true
    fn try_replace_before_caret(
        &self,
        context: &ITfContext,
        expected: &str,
        replacement: &str,
    ) -> bool {
        let cid = self.state.borrow().client_id;
        let out_replaced = Rc::new(RefCell::new(false));
        let session = TongjiaEditSession::new(
            context.clone(),
            Rc::clone(&self.composition),
            EditAction::ReplaceBeforeCaret {
                recent: self.state.borrow().recent_range.clone(),
                expected: expected.to_string(),
                replacement: replacement.to_string(),
                out_replaced: Rc::clone(&out_replaced),
            },
        );
        // 仅在宿主拒绝同步写锁时排队；实际写入前仍在编辑会话中核对原文和选区。
        let queued = Self::request_edit_session_rw(context, cid, &session, true);
        let replaced = *out_replaced.borrow();
        queued || replaced
    }
}

impl TongjiaTextService_Impl {
    fn apply_response(&self, context: &ITfContext, resp: &IpcResponse) {
        self.apply_key_response(context, resp, None);
    }

    fn apply_key_response(&self, context: &ITfContext, resp: &IpcResponse, composing_key: Option<char>) {
        let (cid, sid, tm_opt) = {
            let caps = is_caps_lock_on();
            let mut st = self.state.borrow_mut();
            let mode_changed = st.chinese_mode != resp.chinese_mode
                || st.caps_on != caps
                || st.traditional_mode != resp.traditional_mode;
            st.update_mode(resp);
            st.caps_on = caps;
            st.is_composing = resp.is_composing;
            let cid = st.client_id;
            let sid = st.session_id;
            let tm_opt = st.thread_mgr.clone();
            drop(st);
            if mode_changed {
                self.sync_taskbar_compartment(resp.chinese_mode, caps, resp.traditional_mode);
            }
            (cid, sid, tm_opt)
        };

        if handle_reselect_response(&self.state, &self.composition, context, resp) { return }
        let sink: ITfCompositionSink = self.to_interface();

        match resp.kind {
            OutcomeKind::Commit => {
                end_ui_less_session(&self.state);
                if let Some(text) = &resp.commit_text {
                    let has_cjk = text
                        .chars()
                        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
                    let n_chars = text.chars().count();
                    {
                        let mut st = self.state.borrow_mut();
                        st.last_passthrough_ctx.clear();
                        st.last_passthrough_at = None;
                        if has_cjk && (1..=16).contains(&n_chars) {
                            st.recent_commit_chars_left = n_chars;
                            st.recent_commit_deadline =
                                Some(Instant::now() + std::time::Duration::from_secs(15));
                        } else {
                            st.recent_commit_chars_left = 0;
                            st.recent_commit_deadline = None;
                        }
                    }
                    let session = TongjiaEditSession::new(
                        context.clone(),
                        Rc::clone(&self.composition),
                        candidate_commit(resp, text, composing_key, self.state.borrow().auto_pair_armed.clone(), self.state.borrow().recent_range.clone()),
                    );
                    TongjiaTextService::request_edit_session_rw(context, cid, &session, true);
                }
            }
            OutcomeKind::Consumed => {
                if resp.is_composing {
                    let atom = self.state.borrow().input_attr_atom;
                    let out_caret = Rc::new(RefCell::new(None));
                    let session = TongjiaEditSession::new(
                        context.clone(),
                        Rc::clone(&self.composition),
                        EditAction::UpdatePreedit {
                            text: resp.preedit.clone(),
                            sink,
                            display_attr_atom: atom,
                            out_caret: Rc::clone(&out_caret),
                        },
                    );
                    TongjiaTextService::request_edit_session_rw(context, cid, &session, true);
                    let maybe_caret = *out_caret.borrow();
                    if let Some(caret) = maybe_caret {
                        let (need_update, sid, hh) = {
                            let mut st = self.state.borrow_mut();
                            let changed = st.last_caret != Some(caret);
                            st.last_caret = Some(caret);
                            (changed, st.session_id, st.notify_hwnd as usize)
                        };
                        if need_update {
                            let _ = self.send_ipc(&IpcRequest::UpdateCaret {
                                session_id: sid,
                                caret,
                                host_hwnd: hh,
                            });
                        }
                    }
                    // 同步 TSF UI-less 候选列表（独占全屏/DX 自绘游戏自动隐藏外置浮窗并渲染游戏内候选）
                    if let Some(tm) = tm_opt {
                        let doc_mgr = unsafe { context.GetDocumentMgr().ok() };
                        let controller = Rc::clone(&self.state.borrow().ui_less);
                        if let Ok(mut ui) = controller.try_borrow_mut() {
                            let started = ui.ensure_started(&tm, doc_mgr.clone(), resp);
                            // 普通桌面宿主也可能接管绘制，按需补取第一页。
                            let fetched = if ui.is_ui_less()
                                && resp.candidates.is_empty()
                                && (started == Some(true) || resp.candidate_count > 0)
                            {
                                self.send_ipc(&IpcRequest::SetUiLess {
                                    session_id: sid,
                                    ui_less: true,
                                })
                            } else {
                                None
                            };
                            ui.update_candidates(&tm, doc_mgr, fetched.as_ref().unwrap_or(resp));
                        };
                    }
                } else {
                    end_ui_less_session(&self.state);
                    let session = TongjiaEditSession::new(
                        context.clone(),
                        Rc::clone(&self.composition),
                        EditAction::Cancel,
                    );
                    unsafe {
                        let _ = context.RequestEditSession(
                            cid,
                            &session,
                            TF_ES_SYNC | TF_ES_READWRITE,
                        );
                    }
                }
            }
            OutcomeKind::PassThrough | OutcomeKind::Pong => {}
        }
    }

    #[allow(dead_code)]
    fn flush_pending_mouse_commit(&self, context: &ITfContext) {
        let sid = self.state.borrow().session_id;
        if let Some(resp) = self.send_ipc(&IpcRequest::PollPendingCommit { session_id: sid }) {
            if resp.kind == OutcomeKind::Commit || resp.kind == OutcomeKind::Consumed {
                self.apply_response(context, &resp);
            }
        }
    }
}

impl Drop for TongjiaTextService {
    fn drop(&mut self) {
        guard_value("TongjiaTextService::drop", (), || {
            let (raw_hwnd, langbar_to_drop) = if let Ok(mut st) = self.state.try_borrow_mut() {
                let h = st.notify_hwnd;
                st.notify_hwnd = 0;
                (h, st.langbar.take())
            } else {
                (0, None)
            };
            drop(langbar_to_drop);
            destroy_notify_window(raw_hwnd);
            crate::dll_release();
        });
    }
}

impl ITfTextInputProcessor_Impl for TongjiaTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        guard_com("ITfTextInputProcessor::Activate", (), || {
            self.ActivateEx(ptim, tid, 0)
        })
    }

    fn Deactivate(&self) -> Result<()> {
        guard_com("ITfTextInputProcessor::Deactivate", (), || {
            self.deactivate_inner()
        })
    }
}

impl TongjiaTextService_Impl {
    fn deactivate_inner(&self) -> Result<()> {
        self.state.borrow_mut().abandon_keys();
        end_ui_less_session(&self.state);
        let (tm, cookie, conv_comp, conv_cookie, langbar_to_drop, notify_hwnd, cid, sid) = {
            let mut st = self.state.borrow_mut();
            let tm = st.thread_mgr.take();
            let cookie = st.thread_mgr_sink_cookie;
            st.thread_mgr_sink_cookie = TF_INVALID_COOKIE;
            let conv_comp = st.conversion_comp.take();
            let conv_cookie = st.conversion_sink_cookie;
            st.conversion_sink_cookie = TF_INVALID_COOKIE;
            let langbar = st.langbar.take();
            let nh = st.notify_hwnd;
            st.notify_hwnd = 0;
            let cid = st.client_id;
            st.client_id = 0;
            st.is_composing = false;
            (tm, cookie, conv_comp, conv_cookie, langbar, nh, cid, st.session_id)
        };
        // 关键：彻底释放 self.state 借用后再卸载语言栏（避免 RemoveItem 跨进程同步回调重入 borrow_mut）
        drop(langbar_to_drop);
        destroy_notify_window(notify_hwnd);
        let _ = self.send_ipc(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: SpecialAction::FocusLost,
            caret: None,
            host_hwnd: 0,
        });
        if let Some(comp) = conv_comp {
            if conv_cookie != TF_INVALID_COOKIE {
                unsafe {
                    if let Ok(src) = comp.cast::<ITfSource>() {
                        let _ = src.UnadviseSink(conv_cookie);
                    }
                }
            }
        }
        if let Some(tm) = tm {
            unsafe {
                if let Ok(key_mgr) = tm.cast::<ITfKeystrokeMgr>() {
                    let _ = key_mgr.UnadviseKeyEventSink(cid);
                }
                if cookie != TF_INVALID_COOKIE {
                    if let Ok(src) = tm.cast::<ITfSource>() {
                        let _ = src.UnadviseSink(cookie);
                    }
                }
            }
        }
        self.state.borrow_mut().pipe = None;
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for TongjiaTextService_Impl {
    fn ActivateEx(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32, dwflags: u32) -> Result<()> {
        guard_com("ITfTextInputProcessorEx::ActivateEx", (), || {
            self.activate_ex_inner(ptim, tid, dwflags)
        })
    }
}

impl TongjiaTextService_Impl {
    fn activate_ex_inner(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32, dwflags: u32) -> Result<()> {
        let Some(tm) = ptim.as_ref() else {
            return Ok(());
        };
        let caps = is_caps_lock_on();
        let prefer_host = prefers_host_candidates(dwflags);
        let nh = create_notify_window(
            Rc::clone(&self.state),
            Rc::clone(&self.composition),
            prefer_host,
        );
        let attr_atom = register_input_display_attr_atom();
        let sid = {
            let mut st = self.state.borrow_mut();
            st.thread_mgr = Some(tm.clone());
            st.client_id = tid;
            st.caps_on = caps;
            st.notify_hwnd = nh;
            st.input_attr_atom = attr_atom;
            st.prefer_host_candidates = prefer_host;
            st.session_id
        };
        unsafe {
            let key_sink: ITfKeyEventSink = self.to_interface();
            if let Ok(key_mgr) = tm.cast::<ITfKeystrokeMgr>() {
                key_mgr.AdviseKeyEventSink(tid, &key_sink, true)?;
            }
            let tm_sink: ITfThreadMgrEventSink = self.to_interface();
            if let Ok(src) = tm.cast::<ITfSource>() {
                if let Ok(cookie) = src.AdviseSink(&ITfThreadMgrEventSink::IID, &tm_sink) {
                    self.state.borrow_mut().thread_mgr_sink_cookie = cookie;
                }
            }
            if let Ok(mgr) = tm.cast::<ITfCompartmentMgr>() {
                if let Ok(comp) = mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION)
                {
                    let comp_sink: ITfCompartmentEventSink = self.to_interface();
                    if let Ok(src) = comp.cast::<ITfSource>() {
                        if let Ok(cookie) =
                            src.AdviseSink(&ITfCompartmentEventSink::IID, &comp_sink)
                        {
                            let mut st = self.state.borrow_mut();
                            st.conversion_comp = Some(comp);
                            st.conversion_sink_cookie = cookie;
                        }
                    }
                }
            }
        }
        let init_remote = self.send_ipc(&IpcRequest::GetMode { session_id: sid });
        let (init_cn, init_trad) = {
            let mut st = self.state.borrow_mut();
            if let Some(r) = &init_remote {
                st.update_mode(r);
            }
            (st.chinese_mode, st.traditional_mode)
        };

        let state_for_mode = Rc::downgrade(&self.state);
        let composition_for_mode = Rc::clone(&self.composition);
        let state_for_trad = Rc::clone(&self.state);
        let state_for_menu = Rc::clone(&self.state);
        let lb = LangBarController::attach(
            tm,
            init_cn,
            caps,
            init_trad,
            move |want_cn| {
                if let Some(state) = state_for_mode.upgrade() {
                    handle_mode_action(
                        &state, &composition_for_mode, SpecialAction::ChooseMode { chinese: want_cn },
                    );
                }
            },
            move |want_trad| {
                let (sid_cb, hh_cb) = {
                    let st = state_for_trad.borrow();
                    (st.session_id, st.notify_hwnd as usize)
                };
                let _ = send_ipc_with_state(
                    &state_for_trad,
                    &IpcRequest::HandleSpecial {
                        session_id: sid_cb,
                        action: SpecialAction::SetTraditional {
                            traditional: want_trad,
                        },
                        caret: None,
                        host_hwnd: hh_cb,
                    },
                );
                let (cn, caps_now, lb_handle) = {
                    let mut st = state_for_trad.borrow_mut();
                    st.traditional_mode = want_trad;
                    (
                        st.chinese_mode,
                        is_caps_lock_on(),
                        st.langbar.as_ref().map(|l| l.clone_handle()),
                    )
                };
                if let Some(lb) = lb_handle {
                    lb.update_state(cn, caps_now, want_trad, true);
                }
            },
            move |action| {
                let (sid_cb, hh_cb) = {
                    let st = state_for_menu.borrow();
                    (st.session_id, st.notify_hwnd as usize)
                };
                let _ = send_ipc_with_state(
                    &state_for_menu,
                    &IpcRequest::HandleSpecial {
                        session_id: sid_cb,
                        action,
                        caret: None,
                        host_hwnd: hh_cb,
                    },
                );
            },
        );
        self.state.borrow_mut().langbar = Some(lb);

        self.sync_taskbar_compartment(init_cn, caps, init_trad);
        let _ = self.send_ipc(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: SpecialAction::CapsLockChanged { caps_on: caps },
            caret: None,
            host_hwnd: nh as usize,
        });
        Ok(())
    }
}

impl ITfDisplayAttributeProvider_Impl for TongjiaTextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        guard_com_err("ITfDisplayAttributeProvider::EnumDisplayAttributeInfo", E_FAIL, || {
            Ok(TongjiaEnumDisplayAttr::create(0))
        })
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        guard_com_err("ITfDisplayAttributeProvider::GetDisplayAttributeInfo", E_FAIL, || {
            if guid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                if *guid == GUID_TONGJIA_DISPLAY_ATTR_INPUT {
                    return Ok(TongjiaInputDisplayAttr::create());
                }
            }
            Err(E_INVALIDARG.into())
        })
    }
}

impl ITfCompartmentEventSink_Impl for TongjiaTextService_Impl {
    fn OnChange(&self, rguid: *const GUID) -> Result<()> {
        guard_com("ITfCompartmentEventSink::OnChange", (), || {
            self.on_compartment_change_inner(rguid)
        })
    }
}

impl TongjiaTextService_Impl {
    fn on_compartment_change_inner(&self, rguid: *const GUID) -> Result<()> {
        if rguid.is_null() {
            return Ok(());
        }
        unsafe {
            if *rguid != GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION {
                return Ok(());
            }
        }
        let (applying, comp_opt, sid, hh) = {
            let st = self.state.borrow();
            (
                st.applying_compartment,
                st.conversion_comp.clone(),
                st.session_id,
                st.notify_hwnd as usize,
            )
        };
        if applying {
            return Ok(());
        }
        let Some(comp) = comp_opt else {
            return Ok(());
        };
        let want_cn = unsafe {
            match comp.GetValue() {
                Ok(v) => {
                    let Ok(val) = i32::try_from(&v) else { return Ok(()) };
                    (val as u32 & TF_CONVERSIONMODE_NATIVE) != 0
                }
                Err(_) => return Ok(()),
            }
        };
        let caps = is_caps_lock_on();
        // CapsLock 临时显示 A。异步回送的字母模式不能改变中文偏好。
        if caps || self.state.borrow().caps_on {
            return Ok(());
        }
        let (changed, trad, lb_handle) = {
            let mut st = self.state.borrow_mut();
            let c = st.chinese_mode != want_cn;
            if c { st.clear_deferred(); }
            st.chinese_mode = want_cn;
            st.caps_on = caps;
            (
                c,
                st.traditional_mode,
                st.langbar.as_ref().map(|l| l.clone_handle()),
            )
        };
        if let Some(lb) = lb_handle {
            lb.update_state(want_cn, caps, trad, true);
        }
        if changed {
            let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action: SpecialAction::SetMode { chinese: want_cn },
                caret: None,
                host_hwnd: hh,
            });
        }
        Ok(())
    }
}

impl ITfThreadMgrEventSink_Impl for TongjiaTextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        guard_com("ITfThreadMgrEventSink::OnInitDocumentMgr", (), || Ok(()))
    }
    fn OnUninitDocumentMgr(&self, _pdim: Ref<'_, ITfDocumentMgr>) -> Result<()> {
        guard_com("ITfThreadMgrEventSink::OnUninitDocumentMgr", (), || Ok(()))
    }
    fn OnSetFocus(
        &self,
        pdimfocus: Ref<'_, ITfDocumentMgr>,
        pdimprevfocus: Ref<'_, ITfDocumentMgr>,
    ) -> Result<()> {
        guard_com("ITfThreadMgrEventSink::OnSetFocus", (), || {
            self.on_tm_set_focus_inner(pdimfocus, pdimprevfocus)
        })
    }
    fn OnPushContext(&self, _pic: Ref<'_, ITfContext>) -> Result<()> {
        guard_com("ITfThreadMgrEventSink::OnPushContext", (), || Ok(()))
    }
    fn OnPopContext(&self, _pic: Ref<'_, ITfContext>) -> Result<()> {
        guard_com("ITfThreadMgrEventSink::OnPopContext", (), || Ok(()))
    }
}

impl TongjiaTextService_Impl {
    fn on_tm_set_focus_inner(
        &self,
        pdimfocus: Ref<'_, ITfDocumentMgr>,
        _pdimprevfocus: Ref<'_, ITfDocumentMgr>,
    ) -> Result<()> {
        self.state.borrow_mut().abandon_keys();
        end_ui_less_session(&self.state);
        let caps = is_caps_lock_on();
        let (sid, hh) = {
            let mut st = self.state.borrow_mut();
            st.is_composing = false;
            st.last_caret = None;
            st.in_password_field = false;
            st.auto_pair_armed = Rc::default();
            st.recent_commit_chars_left = 0;
            st.recent_commit_deadline = None;
            st.recent_range = Rc::default();
            st.reselecting = false;
            st.continuing = false;
            st.deferred_buf.clear();
            st.deferred_last_key_at = None;
            st.deferred_converted_text = None;
            st.bare_prefix.clear();
            st.bare_prefix_at = None;
            st.personal_hint_suffix = None;
            st.last_passthrough_ctx.clear();
            st.last_passthrough_at = None;
            st.caps_on = caps;
            (st.session_id, st.notify_hwnd as usize)
        };
        let _ = self.composition.borrow_mut().take();
        let remote = self.send_ipc(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: if pdimfocus.is_some() {
                SpecialAction::DocumentFocus { in_game: is_fullscreen_game_active() }
            } else {
                SpecialAction::FocusLost
            },
            caret: None,
            host_hwnd: hh,
        });
        // 同一进程切换文档未必再触发按键焦点回调。使用清理组词后返回的最新应用状态。
        if pdimfocus.is_some() {
            let (cn, trad) = {
                let mut st = self.state.borrow_mut();
                if let Some(r) = remote {
                    st.update_mode(&r);
                }
                (st.chinese_mode, st.traditional_mode)
            };
            self.sync_taskbar_compartment_if_changed(cn, caps, trad);
        }
        // 非全屏游戏时，在焦点切入输入框瞬间检测一次密码框 InputScope（零轮询、零按键开销）
        if !is_fullscreen_game_active() {
            if let Some(doc) = pdimfocus.as_ref() {
                if let Ok(ctx) = unsafe { doc.GetTop() } {
                    let (_, is_pwd, _) = self.query_context_and_privacy(&ctx);
                    self.state.borrow_mut().in_password_field = is_pwd;
                }
            }
        }
        Ok(())
    }
}

impl ITfCompositionSink_Impl for TongjiaTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        ecwrite: u32,
        pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        guard_com("ITfCompositionSink::OnCompositionTerminated", (), || {
            self.on_composition_terminated_inner(ecwrite, pcomposition)
        })
    }
}

impl TongjiaTextService_Impl {
    fn on_composition_terminated_inner(
        &self,
        _ecwrite: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        self.state.borrow_mut().abandon_keys();
        end_ui_less_session(&self.state);
        self.composition.borrow_mut().take();
        let (sid, hh) = {
            let mut st = self.state.borrow_mut();
            st.is_composing = false;
            st.last_caret = None;
            (st.session_id, st.notify_hwnd as usize)
        };
        let _ = self.send_ipc(&IpcRequest::HandleSpecial {
            session_id: sid,
            action: SpecialAction::FocusLost,
            caret: None,
            host_hwnd: hh,
        });
        Ok(())
    }
}

impl ITfKeyEventSink_Impl for TongjiaTextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> Result<()> {
        guard_com("ITfKeyEventSink::OnSetFocus", (), || {
            self.on_key_set_focus_inner(fforeground)
        })
    }

    fn OnTestKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_com("OnTestKeyDown", BOOL(0), || {
            let tab = wparam.0 as u16 == VK_TAB.0;
            if tab && is_key_repeat(lparam) && self.state.borrow().tab_owned {
                return Ok(BOOL(1));
            }
            let result = self.on_test_key_down_inner(pic, wparam, lparam)?;
            if tab {
                self.state.borrow_mut().tab_owned = result.as_bool();
            }
            Ok(result)
        })
    }

    fn OnKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_com("OnKeyDown", BOOL(0), || {
            let owned = wparam.0 as u16 == VK_TAB.0 && self.state.borrow().tab_owned;
            if owned && is_key_repeat(lparam) { return Ok(BOOL(1)); }
            // 已拦截的 Tab 不能因为二次范围检查失败或服务断开再切走焦点。
            let result = self.on_key_down_inner(pic, wparam, lparam)?;
            Ok(BOOL::from(owned || result.as_bool()))
        })
    }

    fn OnTestKeyUp(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_com("OnTestKeyUp", BOOL(0), || {
            if wparam.0 as u16 == VK_TAB.0 {
                return Ok(BOOL::from(self.state.borrow().tab_owned));
            }
            self.on_test_key_up_inner(pic, wparam, lparam)
        })
    }

    fn OnKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_com("OnKeyUp", BOOL(0), || {
            if _wparam.0 as u16 == VK_TAB.0 {
                return Ok(BOOL::from(std::mem::take(&mut self.state.borrow_mut().tab_owned)));
            }
            Ok(BOOL(0))
        })
    }

    fn OnPreservedKey(
        &self,
        _pic: Ref<'_, ITfContext>,
        _rguid: *const windows_core::GUID,
    ) -> Result<BOOL> {
        guard_com("OnPreservedKey", BOOL(0), || Ok(BOOL(0)))
    }
}

impl TongjiaTextService_Impl {
    fn on_key_set_focus_inner(&self, fforeground: BOOL) -> Result<()> {
        cancel_shift_alone();
        self.state.borrow_mut().auto_pair_armed = Rc::default();
        if !fforeground.as_bool() {
            let mut st = self.state.borrow_mut();
            st.abandon_keys();
            st.tab_owned = false;
            st.pending_cursor_continue = None;
            st.clear_deferred();
            st.recent_range = Rc::default();
            if st.reselecting { st.is_composing = false; st.reselecting = false; st.continuing = false; }
        }
        if fforeground.as_bool() {
            let caps = is_caps_lock_on();
            let (sid, hh) = {
                let st = self.state.borrow();
                (st.session_id, st.notify_hwnd as usize)
            };
            let remote = self.send_ipc(&IpcRequest::GetMode { session_id: sid });
            let in_game = refresh_fullscreen_game_active();
            let (mut cn, trad, guard) = {
                let mut st = self.state.borrow_mut();
                st.caps_on = caps;
                if let Some(r) = remote {
                    st.update_mode(&r);
                }
                (st.chinese_mode, st.traditional_mode, st.game_mode_guard)
            };
            // 进入全屏/无边框游戏时，若开启防误触保护且当前为中文，自动静默切英文避免 WASD 吞键
            let mut mode_forced = false;
            if guard && in_game && cn {
                cn = false;
                mode_forced = true;
                self.state.borrow_mut().chinese_mode = false;
                let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                    session_id: sid,
                    action: SpecialAction::SetMode { chinese: false },
                    caret: None,
                    host_hwnd: hh,
                });
            }
            if mode_forced {
                self.sync_taskbar_compartment(cn, caps, trad);
            } else {
                self.sync_taskbar_compartment_if_changed(cn, caps, trad);
            }
        }
        Ok(())
    }

    fn on_test_key_down_inner(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        // 鼠标点选候选窗已通过 WM_APP_TSF_SYNC 异步投递触发 flush_pending_mouse_commit，
        // 键盘热路径不再每键发同步 PollPendingCommit IPC！
        let _ = &pic;
        let vk = wparam.0 as u16;
        let (deferred_on, trigger_key, in_pwd_now, composing_now) = {
            let st = self.state.borrow();
            (
                st.deferred_active(),
                st.deferred_trigger_key,
                st.in_password_field,
                st.is_composing,
            )
        };

        if is_shift_vk(vk) {
            let guard = self.state.borrow().game_mode_guard;
            if in_pwd_now || (guard && is_fullscreen_game_active()) {
                cancel_shift_alone();
                return Ok(BOOL(0));
            }
            let was_down = ((lparam.0 as usize) & (1usize << 30)) != 0;
            note_shift_key_down(was_down);
            return Ok(BOOL(0));
        }
        cancel_shift_alone();

        // 打字高亮任意候选态按 Alt+/（含小键盘 /）：直接触发当前高亮候选的续词/标点预览
        const VK_OEM_2_CODE: u16 = 0xBF;
        const VK_DIVIDE_CODE: u16 = 0x6F;
        let is_slash_vk = vk == VK_OEM_2_CODE || vk == VK_DIVIDE_CODE;
        if is_slash_vk
            && composing_now
            && !in_pwd_now
            && is_key_down(VK_MENU.0)
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_SHIFT.0)
            && !is_key_repeat(lparam)
        {
            return Ok(BOOL(1));
        }
        // 1) 无候选高亮态按 Tab（非代码编辑器，先查 30s 内刚上屏范围，无记录时再读光标前已有中文），
        //    或按 Alt+/（0xBF / 0x6F，全应用含代码编辑器均可用）直接基于光标前已有中文触发续词/标点预览；
        //    无可信续词时一律放行交给宿主，绝不抢正常 Tab 缩进或焦点切换。
        let idle_tab_continue = vk == VK_TAB.0
            && !composing_now
            && !in_pwd_now
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_SHIFT.0)
            && !is_key_down(VK_MENU.0)
            && self.state.borrow().personal_hint_suffix.is_none()
            && !is_key_repeat(lparam);
        let idle_alt_slash_continue = is_slash_vk
            && !composing_now
            && !in_pwd_now
            && self.state.borrow().chinese_mode
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_SHIFT.0)
            && is_key_down(VK_MENU.0)
            && !is_key_repeat(lparam);
        if idle_tab_continue || idle_alt_slash_continue {
            self.state.borrow_mut().pending_cursor_continue = None;
            if idle_tab_continue {
                // 直通模式的完整拼音尚未转成中文。只在用户请求 Tab 时取一次
                // 光标前的精确范围，未命中时既不改写原文，也不接管宿主焦点。
                if deferred_on && self.state.borrow().recent_range.borrow().is_none() {
                    let raw = {
                        let mut st = self.state.borrow_mut();
                        (st.has_deferred_input() && st.deferred_converted_text.is_none()
                            && (4..=40).contains(&st.deferred_buf.len())
                            && st.deferred_buf.bytes().all(|b| b.is_ascii_lowercase()))
                            .then(|| st.deferred_buf.clone())
                    };
                    if let (Some(expected), Some(ctx)) = (raw, pic.as_ref()) {
                        let (cid, recent) = {
                            let st = self.state.borrow();
                            (st.client_id, st.recent_range.clone())
                        };
                        let read = TongjiaEditSession::new(ctx.clone(), self.composition.clone(),
                            EditAction::CaptureTyped { expected, recent });
                        unsafe { let _ = ctx.RequestEditSession(cid, &read, TF_ES_SYNC | TF_ES_READ); }
                    }
                }
                let mark = self.state.borrow().recent_range.borrow().clone();
                if let Some(mark) = mark.filter(|m| m.at.elapsed().as_secs() < 30) {
                    if pic.as_ref().is_some_and(|ctx| check_mark(&self.state, &self.composition, ctx, None)) {
                        let sid = self.state.borrow().session_id;
                        if self.send_ipc(&IpcRequest::ContinueAfterCommit {
                            session_id: sid,
                            text: mark.text,
                            typed_before: mark.typed_before,
                            at_cursor: false,
                            force_in_code: false,
                            probe: true,
                            caret: None,
                            host_hwnd: 0,
                        }).is_some_and(|r| r.kind == OutcomeKind::Consumed) {
                            return Ok(BOOL(1));
                        }
                    }
                }
            }
            // 无刚提交范围或超时（或显式按下 Alt+/）：读取光标前已有中文上文做只读试探；
            // 若宿主不支持 TSF 回读（如微信/QQ/Electron/终端）且为显式 Alt+/，允许传空串让服务侧回退会话历史上下文。
            if self.state.borrow().chinese_mode {
                if let Some(ctx) = pic.as_ref() {
                    let (ctx_before, pwd_check, _) = self.query_context_and_privacy(ctx);
                    if !pwd_check {
                        let han_before = ctx_before.filter(|s| {
                            s.trim_end()
                                .chars()
                                .last()
                                .is_some_and(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
                        });
                        let candidate_ctx = han_before.or_else(|| {
                            idle_alt_slash_continue.then(String::new)
                        });
                        if let Some(before) = candidate_ctx {
                            let sid = self.state.borrow().session_id;
                            let force_in_code = idle_alt_slash_continue;
                            if self.send_ipc(&IpcRequest::ContinueAfterCommit {
                                session_id: sid,
                                text: before.clone(),
                                typed_before: None,
                                at_cursor: true,
                                force_in_code,
                                probe: true,
                                caret: None,
                                host_hwnd: 0,
                            }).is_some_and(|r| r.kind == OutcomeKind::Consumed) {
                                self.state.borrow_mut().pending_cursor_continue =
                                    Some((before, force_in_code));
                                return Ok(BOOL(1));
                            }
                        }
                    }
                }
            }
        }
        if reselect_shortcut(vk) && !composing_now && !in_pwd_now {
            return Ok(BOOL::from(pic.as_ref().is_some_and(|ctx|
                check_mark(&self.state, &self.composition, ctx, None))));
        }
        if !matches!(vk, 0x11 | 0xa2 | 0xa3) {
            let preview = self.state.borrow().reselecting;
            if preview {
                if reselect_shortcut(vk) || (vk == VK_TAB.0 && !is_key_down(VK_CONTROL.0)
                    && !is_key_down(VK_MENU.0)) { return Ok(BOOL(1)) }
                if !is_key_down(VK_CONTROL.0) && !is_key_down(VK_MENU.0) && !is_key_down(VK_SHIFT.0)
                    && (matches!(vk, 0x31..=0x39 | 0x1b | 0x20 | 0x0d | 0x09 | 0x21..=0x22 | 0x25..=0x28)
                        || (vk == VK_BACK.0 && self.state.borrow().continuing))
                {
                    return Ok(BOOL(1));
                }
                let sid = self.state.borrow().session_id;
                let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                    session_id: sid, action: SpecialAction::Escape, caret: None, host_hwnd: self.host_hwnd(),
                });
                let mut st = self.state.borrow_mut();
                st.reselecting = false;
                st.continuing = false;
                st.is_composing = false;
            }
            if self.state.borrow().recent_range.borrow().is_some() {
                self.state.borrow_mut().recent_range = Rc::default();
            }
        }

        // 方向键等会直接交给宿主，不能把空对连删状态带到另一个位置。
        if vk != VK_BACK.0 && !is_shift_vk(vk) {
            let st = self.state.borrow();
            if st.auto_pair_armed.get().is_some()
                && (is_key_down(VK_CONTROL.0) || is_key_down(VK_MENU.0)
                    || !matches!(vk_to_ascii_char(vk, lparam), Some(')' | ']' | '>')))
            {
                st.auto_pair_armed.set(None);
            }
        }

        // 免切换延迟转换模式（UnimeType 式）：
        // 默认所有按键 100% 原生直通不弹窗；仅内存维护最近 64 字符缓冲，按触发键原地转中文 / 连按切词 / Esc 还原
        if deferred_on && !in_pwd_now && !composing_now && vk != VK_CAPITAL.0 {
            let is_trigger = is_deferred_trigger_vk(vk, lparam, trigger_key);
            let ctrl = is_key_down(VK_CONTROL.0);
            let left_alt = is_key_down(VK_MENU.0) && !is_right_alt_vk(vk, lparam);

            // 英文时仅接管 Ctrl+Space，保留编辑器的 Ctrl+. 和 Ctrl+Shift+F。
            let shift_now = is_key_down(VK_SHIFT.0);
            if ctrl && !left_alt && !shift_now && vk == VK_SPACE.0
            {
                let mut st = self.state.borrow_mut();
                st.deferred_buf.clear();
                st.deferred_converted_text = None;
                return Ok(BOOL(1));
            }

            if is_trigger {
                // 不吞空缓冲时的原生快捷键；重复按下空格时不连续切词。
                return Ok(BOOL::from(self.state.borrow_mut().has_deferred_input()));
            }

            if vk == VK_ESCAPE.0 && !ctrl && !left_alt {
                let can_revert = {
                    let mut st = self.state.borrow_mut();
                    st.has_deferred_input() && st.deferred_converted_text.is_some()
                };
                if can_revert {
                    return Ok(BOOL(1));
                }
                let mut st = self.state.borrow_mut();
                st.deferred_buf.clear();
                st.deferred_last_key_at = None;
                return Ok(BOOL(0));
            }

            if ctrl || left_alt {
                let mut st = self.state.borrow_mut();
                st.deferred_buf.clear();
                st.deferred_last_key_at = None;
                st.deferred_converted_text = None;
                return Ok(BOOL(0));
            }

            // 边界键（回车 / Tab / 方向键 / Home / End / PgUp / PgDn / Delete）-> 清空缓冲区并原生放行
            if vk == VK_RETURN.0
                || vk == VK_TAB.0
                || vk == VK_LEFT.0
                || vk == VK_RIGHT.0
                || vk == VK_UP.0
                || vk == VK_DOWN.0
                || vk == VK_HOME.0
                || vk == VK_END.0
                || vk == VK_PRIOR.0
                || vk == VK_NEXT.0
                || vk == VK_DELETE.0
            {
                let mut st = self.state.borrow_mut();
                st.deferred_buf.clear();
                st.deferred_last_key_at = None;
                st.deferred_converted_text = None;
                return Ok(BOOL(0));
            }

            // Backspace -> 同步退栈并原生放行
            if vk == VK_BACK.0 {
                let mut st = self.state.borrow_mut();
                st.deferred_converted_text = None;
                st.deferred_buf.pop();
                if st.deferred_buf.is_empty() {
                    st.deferred_last_key_at = None;
                } else {
                    st.deferred_last_key_at = Some(Instant::now());
                }
                return Ok(BOOL(0));
            }

            // 可打印 ASCII 字符 -> 记录进轻量缓冲并 100% 原生直通（不弹窗、零 IPC）
            if let Some(ch) = vk_to_ascii_char(vk, lparam) {
                let mut st = self.state.borrow_mut();
                st.deferred_converted_text = None;
                if st
                    .deferred_last_key_at
                    .is_some_and(|t| t.elapsed().as_secs() > 20)
                {
                    st.deferred_buf.clear();
                }
                st.deferred_buf.push(ch);
                trim_deferred_buffer(&mut st.deferred_buf);
                st.deferred_last_key_at = Some(Instant::now());
            }
            return Ok(BOOL(0));
        }

        if vk == VK_CAPITAL.0 {
            let caps = is_caps_lock_on();
            let (changed, cn, trad, sid, hh) = {
                let mut st = self.state.borrow_mut();
                let chg = st.caps_on != caps;
                st.caps_on = caps;
                (
                    chg,
                    st.chinese_mode,
                    st.traditional_mode,
                    st.session_id,
                    st.notify_hwnd as usize,
                )
            };
            if changed {
                self.sync_taskbar_compartment(cn, caps, trad);
                let caret = pic.as_ref().and_then(|c| self.query_current_caret(c));
                if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                    session_id: sid,
                    action: SpecialAction::CapsLockChanged { caps_on: caps },
                    caret,
                    host_hwnd: hh,
                }) {
                    if let Some(ctx) = pic.as_ref() {
                        self.apply_response(ctx, &resp);
                    }
                }
            }
            return Ok(BOOL(0));
        }

        let ctrl = is_key_down(VK_CONTROL.0);
        let alt = is_key_down(VK_MENU.0);
        let shift = is_key_down(VK_SHIFT.0);
        let (cn_now, comp_now) = {
            let st = self.state.borrow();
            (st.chinese_mode, st.is_composing)
        };
        // 组合态下 Ctrl+←/→ 移动拼音光标回改，不与 ←/→ 选候选冲突
        if comp_now && ctrl && !alt && !shift && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
            return Ok(BOOL(1));
        }
        // Ctrl + Space 切换中/英文；Ctrl + . 与 Ctrl + Shift + F 仅在中文模式下拦截，
        // 彻底避免英文写代码时吞掉 VSCode/IDEA 的 Quick Fix (Ctrl+.) 与全局搜索 (Ctrl+Shift+F)！
        if ctrl
            && !alt
            && ((!shift && vk == VK_SPACE.0)
                || (cn_now && (vk == 0xBE || (shift && vk == 0x46))))
        {
            return Ok(BOOL(1));
        }
        if ctrl || alt {
            return Ok(BOOL(0));
        }

        let caps = is_caps_lock_on();
        let (chinese, trad, composing, armed, in_pwd, caps_changed) = {
            let mut st = self.state.borrow_mut();
            let cc = st.caps_on != caps;
            st.caps_on = caps;
            (
                st.chinese_mode,
                st.traditional_mode,
                st.is_composing,
                st.auto_pair_armed.get().is_some(),
                st.in_password_field,
                cc,
            )
        };
        if caps_changed {
            self.sync_taskbar_compartment(chinese, caps, trad);
        }
        // 密码/隐私输入框：纯英文直通，绝不吞键、绝不将密码内容发往后台服务或写入学习词库
        if in_pwd && !composing {
            return Ok(BOOL(0));
        }
        // 长按退格把拼音删空后，自动重复的 Backspace 暂停不透传，松手再按恢复正常删正文
        if vk == VK_BACK.0 {
            if !composing {
                let mut st = self.state.borrow_mut();
                if st.suppress_back_repeat {
                    if is_key_repeat(lparam) {
                        return Ok(BOOL(1));
                    }
                    st.suppress_back_repeat = false;
                }
            }
        } else if !matches!(
            vk,
            x if x == VK_SHIFT.0
                || x == VK_LSHIFT.0
                || x == VK_RSHIFT.0
                || x == VK_CONTROL.0
                || x == VK_MENU.0
        ) {
            self.state.borrow_mut().suppress_back_repeat = false;
        }
        if !composing && vk == VK_BACK.0 && armed {
            // 空对连删会一次性删除 2 个符号字符，同步扣减撤回计数防止顺手标点上屏后计数错位
            let mut st = self.state.borrow_mut();
            st.recent_commit_chars_left = st.recent_commit_chars_left.saturating_sub(2);
            return Ok(BOOL(1));
        }
        // 误选回撤自动降权检测：非组合态 8 秒内连续退格删光刚上屏的中文词时，异步通知服务扣回学习权重（绝不吞键、零延迟）
        if !composing && !in_pwd {
            if vk == VK_BACK.0 && !armed {
                let trigger_revert = {
                    let mut st = self.state.borrow_mut();
                    let alive = st
                        .recent_commit_deadline
                        .map(|d| Instant::now() <= d)
                        .unwrap_or(false);
                    if alive && st.recent_commit_chars_left > 0 {
                        st.recent_commit_chars_left -= 1;
                        if st.recent_commit_chars_left == 0 {
                            st.recent_commit_deadline = None;
                            Some((st.session_id, st.notify_hwnd as usize))
                        } else {
                            None
                        }
                    } else {
                        st.recent_commit_chars_left = 0;
                        st.recent_commit_deadline = None;
                        None
                    }
                };
                if let Some((sid, hh)) = trigger_revert {
                    let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                        session_id: sid,
                        action: SpecialAction::RevertLastCommit,
                        caret: None,
                        host_hwnd: hh,
                    });
                }
            } else if vk != VK_SHIFT.0
                && vk != VK_LSHIFT.0
                && vk != VK_RSHIFT.0
                && vk != VK_CONTROL.0
                && vk != VK_MENU.0
            {
                let mut st = self.state.borrow_mut();
                if st.recent_commit_chars_left > 0 {
                    st.recent_commit_chars_left = 0;
                    st.recent_commit_deadline = None;
                }
            }
        }
        // 非组合态下若存在个人实体自动补全胶囊：
        // - 按 Tab（无修饰键）拦截并原地补全剩余后缀；
        // - 按 Esc 拦截并隐藏胶囊（不误关宿主对话框）；
        // 空格与回车一律绝不抢夺！
        if !composing && !in_pwd && !shift {
            let has_hint = self.state.borrow().personal_hint_suffix.is_some();
            if has_hint && (vk == VK_TAB.0 || vk == VK_ESCAPE.0) {
                return Ok(BOOL(1));
            }
        }
        let will_eat = should_eat_key(vk, lparam, chinese, composing, caps);
        if will_eat {
            // 即将进入中文组词或正在组词：清理裸前缀与个人补全胶囊
            let mut st = self.state.borrow_mut();
            if !st.bare_prefix.is_empty() || st.personal_hint_suffix.is_some() {
                st.bare_prefix.clear();
                st.bare_prefix_at = None;
                st.personal_hint_suffix = None;
            }
            return Ok(BOOL(1));
        }

        // 未吞键且处于非组合、非密码框、非全屏游戏：静默观测裸数字/邮箱/IP/网址前缀
        if !composing && !in_pwd {
            let guard = self.state.borrow().game_mode_guard;
            if !(guard && is_fullscreen_game_active()) {
                let is_modifier = vk == VK_SHIFT.0
                    || vk == VK_LSHIFT.0
                    || vk == VK_RSHIFT.0
                    || vk == VK_CONTROL.0
                    || vk == VK_MENU.0;
                if !is_modifier {
                    if vk == VK_BACK.0 {
                        {
                            let mut st = self.state.borrow_mut();
                            st.last_passthrough_ctx.pop();
                            if st.last_passthrough_ctx.is_empty() {
                                st.last_passthrough_at = None;
                            } else {
                                st.last_passthrough_at = Some(Instant::now());
                            }
                        }
                        let (should_sync, prefix_now, sid, hh) = {
                            let mut st = self.state.borrow_mut();
                            st.bare_prefix.pop();
                            if st.bare_prefix.is_empty() {
                                st.bare_prefix_at = None;
                            } else {
                                st.bare_prefix_at = Some(Instant::now());
                            }
                            let had_hint = st.personal_hint_suffix.is_some();
                            let worthy = st.bare_prefix.len() >= 3
                                && (st.bare_prefix.as_bytes()[0].is_ascii_digit()
                                    || !chinese
                                    || st.bare_prefix.contains('@')
                                    || st.bare_prefix.contains('.'));
                            if !worthy {
                                st.personal_hint_suffix = None;
                            }
                            (
                                had_hint || worthy,
                                if worthy { st.bare_prefix.clone() } else { String::new() },
                                st.session_id,
                                st.notify_hwnd as usize,
                            )
                        };
                        if should_sync {
                            let caret = pic.as_ref().and_then(|c| self.query_current_caret(c));
                            let resp = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                                session_id: sid,
                                prefix: prefix_now,
                                commit_token: None,
                                caret,
                                host_hwnd: hh,
                            });
                            self.state.borrow_mut().personal_hint_suffix =
                                resp.and_then(|r| r.personal_hint_suffix);
                        }
                    } else if let Some(ch) = vk_to_ascii_char(vk, lparam) {
                        {
                            let mut st = self.state.borrow_mut();
                            if st
                                .last_passthrough_at
                                .is_some_and(|t| t.elapsed().as_secs() > 30)
                            {
                                st.last_passthrough_ctx.clear();
                            }
                            if st.last_passthrough_ctx.len() >= 16 {
                                let drop_n = st.last_passthrough_ctx.len() - 15;
                                st.last_passthrough_ctx.drain(..drop_n);
                            }
                            st.last_passthrough_ctx.push(ch);
                            st.last_passthrough_at = Some(Instant::now());
                        }
                        let is_token_char = ch.is_ascii_alphanumeric()
                            || matches!(ch, '@' | '.' | '-' | '_' | ':' | '/');
                        if is_token_char {
                            let (should_query, prefix_now, sid, hh) = {
                                let mut st = self.state.borrow_mut();
                                if st
                                    .bare_prefix_at
                                    .is_some_and(|t| t.elapsed().as_secs() > 10)
                                {
                                    st.bare_prefix.clear();
                                    st.personal_hint_suffix = None;
                                }
                                if st.bare_prefix.len() < 48 {
                                    st.bare_prefix.push(ch);
                                }
                                st.bare_prefix_at = Some(Instant::now());
                                // 收紧触发条件：纯英文单词/代码不再每键发同步 IPC，仅在数字开头、含 @ / . / :// 时触发个人实体提示
                                let worthy = st.bare_prefix.len() >= 3
                                    && (st.bare_prefix.as_bytes()[0].is_ascii_digit()
                                        || st.bare_prefix.contains('@')
                                        || st.bare_prefix.contains('.')
                                        || st.bare_prefix.contains("://"));
                                (
                                    worthy,
                                    st.bare_prefix.clone(),
                                    st.session_id,
                                    st.notify_hwnd as usize,
                                )
                            };
                            if should_query {
                                let caret = pic.as_ref().and_then(|c| self.query_current_caret(c));
                                let resp = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                                    session_id: sid,
                                    prefix: prefix_now,
                                    commit_token: None,
                                    caret,
                                    host_hwnd: hh,
                                });
                                self.state.borrow_mut().personal_hint_suffix =
                                    resp.and_then(|r| r.personal_hint_suffix);
                            }
                        } else {
                            // 空格/标点边界：若刚手敲完 8+ 字符的号码/邮箱/IP/网址则静默学习，否则仅在有胶囊时关闭
                            // （还挂着「Tab 补全」胶囊说明是已知实体的半截前缀，不学习，避免把 wotrix@foxmail.co 误收）
                            let (commit_tok, had_hint, sid, hh) = {
                                let mut st = self.state.borrow_mut();
                                let buf = std::mem::take(&mut st.bare_prefix);
                                st.bare_prefix_at = None;
                                let had = st.personal_hint_suffix.take().is_some();
                                let tok = bare_learning_token(buf, had);
                                (tok, had, st.session_id, st.notify_hwnd as usize)
                            };
                            if commit_tok.is_some() || had_hint {
                                let _ = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                                    session_id: sid,
                                    prefix: String::new(),
                                    commit_token: commit_tok,
                                    caret: None,
                                    host_hwnd: hh,
                                });
                            }
                        }
                    } else {
                        {
                            let mut st = self.state.borrow_mut();
                            st.last_passthrough_ctx.clear();
                            st.last_passthrough_at = None;
                        }
                        // 回车 / Tab / 方向键等非字符边界键：若刚敲完完整实体则静默学习，并关闭旧胶囊；
                        // 还挂着「Tab 补全」胶囊时说明当前串只是已知实体的半截前缀，不把半截串学成新实体
                        let (commit_tok, had_hint, sid, hh) = {
                            let mut st = self.state.borrow_mut();
                            let buf = std::mem::take(&mut st.bare_prefix);
                            st.bare_prefix_at = None;
                            let had = st.personal_hint_suffix.take().is_some();
                            let tok = bare_learning_token(buf, had);
                            (tok, had, st.session_id, st.notify_hwnd as usize)
                        };
                        if commit_tok.is_some() || had_hint {
                            let _ = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                                session_id: sid,
                                prefix: String::new(),
                                commit_token: commit_tok,
                                caret: None,
                                host_hwnd: hh,
                            });
                        }
                    }
                }
            }
        }
        Ok(BOOL(0))
    }

    fn on_key_down_inner(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<BOOL> {
        let Some(ctx) = pic.as_ref() else {
            return Ok(BOOL(0));
        };
        let vk = wparam.0 as u16;
        let ctrl = is_key_down(VK_CONTROL.0);
        let alt = is_key_down(VK_MENU.0);
        let shift = is_key_down(VK_SHIFT.0);
        let sid = self.state.borrow().session_id;
        let hh = self.host_hwnd();

        let cn_now_kd = self.state.borrow().chinese_mode;
        let comp_now_kd = self.state.borrow().is_composing;
        const VK_OEM_2_CODE: u16 = 0xBF;
        const VK_DIVIDE_CODE: u16 = 0x6F;
        let is_slash_vk = vk == VK_OEM_2_CODE || vk == VK_DIVIDE_CODE;
        // 打字高亮任意候选态按 Alt+/（含小键盘 /）：直接为当前高亮候选呼出续词/标点条
        if comp_now_kd && is_slash_vk && alt && !ctrl && !shift {
            if is_key_repeat(lparam) {
                return Ok(BOOL(1));
            }
            let caret = self.query_current_caret(ctx);
            if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action: SpecialAction::ContinueHighlighted,
                caret,
                host_hwnd: hh,
            }) {
                self.apply_response(ctx, &resp);
            }
            return Ok(BOOL(1));
        }
        let pending_cursor = if !comp_now_kd
            && ((vk == VK_TAB.0 && !ctrl && !alt && !shift)
                || (is_slash_vk && alt && !ctrl && !shift))
        {
            self.state.borrow_mut().pending_cursor_continue.take()
        } else {
            None
        };
        if let Some((cursor_ctx, force_in_code)) = pending_cursor {
            if is_key_repeat(lparam) {
                return Ok(BOOL(1));
            }
            let caret = self.query_current_caret(ctx);
            let req = IpcRequest::ContinueAfterCommit {
                session_id: sid,
                text: cursor_ctx,
                typed_before: None,
                at_cursor: true,
                force_in_code,
                probe: false,
                caret,
                host_hwnd: hh,
            };
            let Some(resp) = self.send_ipc(&req) else {
                return Ok(BOOL(0));
            };
            if !resp.is_composing || resp.replace_expected.as_deref() != Some("") {
                if resp.is_composing {
                    let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                        session_id: sid,
                        action: SpecialAction::Escape,
                        caret: None,
                        host_hwnd: hh,
                    });
                }
                return Ok(BOOL(0));
            }
            let mut st = self.state.borrow_mut();
            st.is_composing = true;
            st.reselecting = true;
            st.continuing = true;
            st.recent_commit_deadline = None;
            st.recent_commit_chars_left = 0;
            return Ok(BOOL(1));
        }

        let continuation = vk == VK_TAB.0 && !comp_now_kd && !ctrl && !alt && !shift
            && self.state.borrow().personal_hint_suffix.is_none()
            && self.state.borrow().recent_range.borrow().is_some();
        if continuation || (reselect_shortcut(vk) && (!comp_now_kd || self.state.borrow().reselecting)) {
            if is_key_repeat(lparam) || comp_now_kd { return Ok(BOOL(1)) }
            if !check_mark(&self.state, &self.composition, ctx, None) { return Ok(BOOL(0)) }
            let mark = self.state.borrow().recent_range.borrow().clone();
            let Some(mark) = mark else { return Ok(BOOL(0)) };
            let caret = self.query_current_caret(ctx);
            let req = if continuation {
                IpcRequest::ContinueAfterCommit {
                    session_id: sid,
                    text: mark.text.clone(),
                    typed_before: mark.typed_before.clone(),
                    at_cursor: false,
                    force_in_code: false,
                    probe: false,
                    caret,
                    host_hwnd: hh,
                }
            } else {
                IpcRequest::HandleSpecial {
                    session_id: sid, action: SpecialAction::Reselect { deferred: mark.deferred },
                    caret, host_hwnd: hh,
                }
            };
            let Some(resp) = self.send_ipc(&req) else { return Ok(BOOL(0)) };
            if !resp.is_composing || resp.replace_expected.as_ref() != Some(&mark.text) {
                if resp.is_composing {
                    let _ = self.send_ipc(&IpcRequest::HandleSpecial {
                        session_id: sid, action: SpecialAction::Escape, caret: None, host_hwnd: hh,
                    });
                }
                return Ok(BOOL(0));
            }
            let mut st = self.state.borrow_mut();
            st.is_composing = true;
            st.reselecting = true;
            st.continuing = continuation;
            st.recent_commit_deadline = None;
            st.recent_commit_chars_left = 0;
            return Ok(BOOL(1));
        }
        if comp_now_kd && ctrl && !alt && !shift && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
            let caret = self.query_current_caret(ctx);
            let action = if vk == VK_LEFT.0 {
                SpecialAction::CursorLeft
            } else {
                SpecialAction::CursorRight
            };
            if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action,
                caret,
                host_hwnd: hh,
            }) {
                self.apply_response(ctx, &resp);
            }
            return Ok(BOOL(1));
        }
        if ctrl && !alt && !shift && vk == VK_SPACE.0 {
            let caret = self.query_current_caret(ctx);
            if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action: SpecialAction::ShiftTap,
                caret,
                host_hwnd: hh,
            }) {
                self.apply_response(ctx, &resp);
            }
            return Ok(BOOL(1));
        }
        if cn_now_kd && ctrl && !alt && vk == 0xBE {
            if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action: SpecialAction::TogglePunct,
                caret: None,
                host_hwnd: hh,
            }) {
                self.apply_response(ctx, &resp);
            }
            return Ok(BOOL(1));
        }
        if cn_now_kd && ctrl && shift && !alt && vk == 0x46 {
            let caret = self.query_current_caret(ctx);
            if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                session_id: sid,
                action: SpecialAction::ToggleTraditional,
                caret,
                host_hwnd: hh,
            }) {
                self.apply_response(ctx, &resp);
            }
            return Ok(BOOL(1));
        }

        // 免切换延迟转换执行通道：处理触发键（转换/连按切词）与 Esc（一键还原原文）
        {
            let (deferred_on, trigger_key, in_pwd_now, composing_now) = {
                let st = self.state.borrow();
                (
                    st.deferred_active(),
                    st.deferred_trigger_key,
                    st.in_password_field,
                    st.is_composing,
                )
            };
            if deferred_on && !in_pwd_now && !composing_now {
                if is_deferred_trigger_vk(vk, lparam, trigger_key) {
                    if !self.state.borrow_mut().has_deferred_input() {
                        return Ok(BOOL(0));
                    }
                    if (lparam.0 as usize) & (1 << 30) != 0 {
                        return Ok(BOOL(1));
                    }
                    let caret = self.query_current_caret(ctx);
                    let (is_cycle, raw_buf) = {
                        let st = self.state.borrow();
                        (st.deferred_converted_text.is_some(), st.deferred_buf.clone())
                    };
                    let resp = if is_cycle {
                        self.send_ipc(&IpcRequest::DeferredCycle {
                            session_id: sid,
                            caret,
                            host_hwnd: hh,
                        })
                    } else if !raw_buf.trim().is_empty() {
                        // 转换前同步光标前真实上下文并二次核验密码框（仅宿主支持回读时更新）
                        let (ctx_before_opt, is_pwd, _) = self.query_context_and_privacy(ctx);
                        if is_pwd {
                            let mut st = self.state.borrow_mut();
                            st.in_password_field = true;
                            st.deferred_buf.clear();
                            st.deferred_converted_text = None;
                            return Ok(BOOL(0));
                        }
                        if let Some(ctx_before) = ctx_before_opt {
                            // 剥离光标前刚输入的 raw_buf，避免待转换原文挤掉真实中文上文
                            // 宿主只回读末尾 32 字，长句可能只看得到待转换区的后半段。
                            let clean_ctx_before = ctx_before
                                .strip_suffix(raw_buf.trim_end())
                                .unwrap_or_default()
                                .to_string();
                            let _ = self.send_ipc(&IpcRequest::SetContextBefore {
                                session_id: sid,
                                context: clean_ctx_before,
                            });
                        }
                        self.send_ipc(&IpcRequest::DeferredConvert {
                            session_id: sid,
                            text: raw_buf,
                            caret,
                            host_hwnd: hh,
                        })
                    } else {
                        None
                    };
                    let resp_had_replacement = resp.as_ref().is_some_and(|r| r.replace_with.is_some());
                    if let Some(r) = resp {
                        if let (Some(exp), Some(rep)) =
                            (r.replace_expected.as_deref(), r.replace_with.as_deref())
                        {
                            if self.try_replace_before_caret(ctx, exp, rep) {
                                let mut st = self.state.borrow_mut();
                                st.deferred_buf.clear();
                                st.deferred_converted_text = Some(rep.to_string());
                                st.deferred_last_key_at = Some(Instant::now());
                                return Ok(BOOL(1));
                            }
                        }
                    }
                    // 只有一个候选时再次触发不改变状态，仍允许 Esc 还原。
                    if !is_cycle || resp_had_replacement {
                        self.state.borrow_mut().clear_deferred();
                    }
                    return Ok(BOOL(1));
                }

                if vk == VK_ESCAPE.0 && self.state.borrow().deferred_converted_text.is_some() {
                    let caret = self.query_current_caret(ctx);
                    if let Some(r) = self.send_ipc(&IpcRequest::DeferredRevert {
                        session_id: sid,
                        caret,
                        host_hwnd: hh,
                    }) {
                        if let (Some(exp), Some(rep)) =
                            (r.replace_expected.as_deref(), r.replace_with.as_deref())
                        {
                            if self.try_replace_before_caret(ctx, exp, rep) {
                                let mut st = self.state.borrow_mut();
                                st.deferred_converted_text = None;
                                st.deferred_buf = rep.to_string();
                                st.deferred_last_key_at = Some(Instant::now());
                                return Ok(BOOL(1));
                            }
                        }
                    }
                    self.state.borrow_mut().deferred_converted_text = None;
                    return Ok(BOOL(1));
                }
            }
        }

        // 非组合态下的个人实体补全胶囊按键消费：Tab 原地补全后缀，Esc 静默隐藏胶囊
        if !self.state.borrow().is_composing && !ctrl && !alt && !shift {
            if vk == VK_TAB.0 {
                let taken = {
                    let mut st = self.state.borrow_mut();
                    st.personal_hint_suffix.take().map(|suf| {
                        let pref = std::mem::take(&mut st.bare_prefix);
                        st.bare_prefix_at = None;
                        (st.client_id, pref, suf)
                    })
                };
                if let Some((cid, pref, suf)) = taken {
                    let full = format!("{}{}", pref, suf);
                    let session = TongjiaEditSession::new(
                        ctx.clone(),
                        Rc::clone(&self.composition),
                        EditAction::Commit { text: suf, caret: CommitCaret::End },
                    );
                    unsafe {
                        let _ = ctx.RequestEditSession(cid, &session, TF_ES_SYNC | TF_ES_READWRITE);
                    }
                    let _ = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                        session_id: sid,
                        prefix: String::new(),
                        commit_token: Some(full),
                        caret: None,
                        host_hwnd: hh,
                    });
                    return Ok(BOOL(1));
                }
            } else if vk == VK_ESCAPE.0 {
                let had_hint = {
                    let mut st = self.state.borrow_mut();
                    let h = st.personal_hint_suffix.take().is_some();
                    if h {
                        st.bare_prefix.clear();
                        st.bare_prefix_at = None;
                    }
                    h
                };
                if had_hint {
                    let _ = self.send_ipc(&IpcRequest::ObserveBarePrefix {
                        session_id: sid,
                        prefix: String::new(),
                        commit_token: None,
                        caret: None,
                        host_hwnd: hh,
                    });
                    return Ok(BOOL(1));
                }
            }
        }

        // 刚自动补全成对空符号后立刻按 Backspace -> 一键连删前后一对（普通退格零开销直通）
        let mut was_composing_back = false;
        let previous = self.state.borrow().auto_pair_armed.take();
        if vk == VK_BACK.0 {
            let (is_comp, suppress_rep) = {
                let mut st = self.state.borrow_mut();
                let s = st.suppress_back_repeat;
                if !st.is_composing && s && !is_key_repeat(lparam) {
                    st.suppress_back_repeat = false;
                }
                (st.is_composing, s)
            };
            if !is_comp && suppress_rep && is_key_repeat(lparam) {
                return Ok(BOOL(1));
            }
            if let Some(pair) = previous.filter(|_| !is_comp) {
                if self.try_delete_empty_pair(ctx, pair.text) {
                    return Ok(BOOL(1));
                }
                return Ok(BOOL(0));
            }
            was_composing_back = is_comp;
        } else {
            self.state.borrow_mut().suppress_back_repeat = false;
        }

        let caret = self.query_current_caret(ctx);
        let special = match vk {
            x if x == VK_BACK.0 && self.state.borrow().continuing => Some(SpecialAction::Escape),
            x if x == VK_BACK.0 => Some(SpecialAction::Backspace),
            x if x == VK_RETURN.0 => Some(SpecialAction::Enter),
            x if x == VK_ESCAPE.0 => Some(SpecialAction::Escape),
            x if x == VK_LEFT.0 => Some(SpecialAction::Left),
            x if x == VK_RIGHT.0 => Some(SpecialAction::Right),
            x if x == VK_HOME.0 => Some(SpecialAction::CursorHome),
            x if x == VK_END.0 => Some(SpecialAction::CursorEnd),
            x if x == VK_UP.0 => Some(SpecialAction::Up),
            x if x == VK_DOWN.0 => Some(SpecialAction::Down),
            x if x == VK_PRIOR.0 => Some(SpecialAction::PageUp),
            x if x == VK_NEXT.0 => Some(SpecialAction::PageDown),
            x if x == VK_TAB.0 => Some(if shift {
                SpecialAction::GridPrevOrCollapse
            } else {
                SpecialAction::TabToggleExpand
            }),
            _ => None,
        };

        let mut primed_host_ui = false;
        let mut composing_key = None;
        let resp = if let Some(action) = special {
            self.send_key(ctx, IpcRequest::HandleSpecial {
                session_id: sid,
                action,
                caret,
                host_hwnd: hh,
            }, None)
        } else if let Some(ch) = vk_to_ascii_char(vk, lparam) {
            // 非组合态：
            // 1) 有选中文字 -> 成对符号自动包裹（如 选中「测试」按 ( -> （测试），按 " -> “测试”）
            // 2) 无选中文字且开启中文自动配对 -> 自动补全 （）/【】/《》/“”/‘’ 并将光标置于正中间，支持退格连删
            let (is_comp, cn_mode, cn_punct, auto_pair, corner_q, caps_on) = {
                let st = self.state.borrow();
                (
                    st.is_composing,
                    st.chinese_mode,
                    st.chinese_punctuation,
                    st.auto_pair_punctuation,
                    st.corner_quotes,
                    st.caps_on,
                )
            };
            let focus_hwnd = self.query_focus_hwnd(ctx);
            if is_comp {
                composing_key = Some(ch);
            }
            if !is_comp && cn_mode && !caps_on {
                let auto = cn_punct && auto_pair;
                if auto {
                    if let Some(closers) = closing_pair_symbols(ch) {
                        if self.try_skip_closing_pair(ctx, closers, previous) {
                            return Ok(BOOL(1));
                        }
                    }
                }
                if let Some((open, close)) = paired_wrap_symbols(ch, cn_punct, corner_q) {
                    if self.try_open_pair(ctx, open, close, auto) {
                        return Ok(BOOL(1));
                    }
                }
                let mut bundled_context: Option<String> = None;
                let mut bundled_ui_less: Option<bool> = None;
                let mut learning_allowed = false;
                // 每段新中文组词的首个字母键，或非组字态下按 `.` / `:` / `,` 时：
                // 一次性读取光标前真实上下文并随 HandleCharFast 单次 IPC 发送（宿主不支持回读时不清空旧上文）
                if ch.is_ascii_alphabetic() || matches!(ch, '.' | ':' | ',') {
                    let (ctx_before_opt, is_pwd, allowed) = self.query_context_and_privacy(ctx);
                    learning_allowed = allowed;
                    if is_pwd {
                        self.state.borrow_mut().in_password_field = true;
                        return Ok(BOOL(0));
                    }
                    if ch.is_ascii_alphabetic() {
                        let mut st = self.state.borrow_mut();
                        st.last_passthrough_ctx.clear();
                        st.last_passthrough_at = None;
                        bundled_context = ctx_before_opt;
                    } else if ctx_before_opt.is_some() {
                        let mut st = self.state.borrow_mut();
                        st.last_passthrough_ctx.clear();
                        st.last_passthrough_at = None;
                        bundled_context = ctx_before_opt;
                    } else {
                        // 宿主不支持 TSF 回读（如微信/QQ/部分 Electron/终端）时，用最近直通的 ASCII 尾串兜底
                        let st = self.state.borrow();
                        let fresh = st
                            .last_passthrough_at
                            .is_some_and(|t| t.elapsed().as_secs() <= 30);
                        if fresh && !st.last_passthrough_ctx.is_empty() {
                            bundled_context = Some(st.last_passthrough_ctx.clone());
                        }
                    }
                    if ch.is_ascii_alphabetic()
                        && (self.state.borrow().prefer_host_candidates || is_fullscreen_game_active())
                    {
                        primed_host_ui = true;
                        bundled_ui_less = Some(true);
                    }
                }
                self.send_key(ctx, IpcRequest::HandleCharFast {
                    session_id: sid,
                    ch,
                    shift_held: shift,
                    caret,
                    host_hwnd: hh,
                    focus_hwnd,
                    context_before: bundled_context,
                    ui_less_hint: bundled_ui_less,
                    learning_allowed,
                }, composing_key)
            } else {
                self.send_key(ctx, IpcRequest::HandleCharFast {
                    session_id: sid,
                    ch,
                    shift_held: shift,
                    caret,
                    host_hwnd: hh,
                    focus_hwnd,
                    context_before: None,
                    ui_less_hint: None,
                    learning_allowed: false,
                }, composing_key)
            }
        } else {
            None
        };

        if resp.is_none() && self.state.borrow().pending_keys.is_some() {
            return Ok(BOOL(1));
        }
        if let Some(r) = &resp {
            self.apply_key_response(ctx, r, composing_key);
            if was_composing_back && !r.is_composing {
                self.state.borrow_mut().suppress_back_repeat = true;
            }
        }
        // 宿主拒绝、首键直接上屏或 IPC 失败时恢复外置候选窗。
        if primed_host_ui && !self.state.borrow().ui_less.borrow().is_ui_less() {
            let _ = self.send_ipc(&IpcRequest::SetUiLess {
                session_id: sid,
                ui_less: false,
            });
        }
        Ok(BOOL::from(resp.is_some_and(|r| r.kind != OutcomeKind::PassThrough)))
    }

    fn on_test_key_up_inner(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        let vk = wparam.0 as u16;
        if vk == VK_BACK.0 {
            self.state.borrow_mut().suppress_back_repeat = false;
            return Ok(BOOL(0));
        }
        if vk == VK_CAPITAL.0 {
            let caps = is_caps_lock_on();
            let (changed, cn, trad, sid, hh) = {
                let mut st = self.state.borrow_mut();
                let chg = st.caps_on != caps;
                st.caps_on = caps;
                (
                    chg,
                    st.chinese_mode,
                    st.traditional_mode,
                    st.session_id,
                    st.notify_hwnd as usize,
                )
            };
            if changed {
                self.sync_taskbar_compartment(cn, caps, trad);
                let caret = pic.as_ref().and_then(|c| self.query_current_caret(c));
                if let Some(resp) = self.send_ipc(&IpcRequest::HandleSpecial {
                    session_id: sid,
                    action: SpecialAction::CapsLockChanged { caps_on: caps },
                    caret,
                    host_hwnd: hh,
                }) {
                    if let Some(ctx) = pic.as_ref() {
                        self.apply_response(ctx, &resp);
                    }
                }
            }
            return Ok(BOOL(0));
        }
        // 二级兜底通道：与线程内 WH_KEYBOARD 钩子共用去重状态，任意通道先到即异步投递 WM_APP_SHIFT_TAP，
        // 严格保证只切换 1 次，且在消息循环顶层安全提交打字态（不受 OnTestKeyUp 只读锁限制）！
        if is_shift_vk(vk) {
            let guard = self.state.borrow().game_mode_guard;
            if guard && is_fullscreen_game_active() {
                cancel_shift_alone();
                return Ok(BOOL(0));
            }
            let nh = self.state.borrow().notify_hwnd;
            try_fire_shift_tap(nh);
            return Ok(BOOL(0));
        }
        Ok(BOOL(0))
    }
}

#[inline]
fn is_key_repeat(lparam: LPARAM) -> bool {
    ((lparam.0 as usize) & (1usize << 30)) != 0
}

#[inline]
fn is_shift_vk(vk: u16) -> bool {
    vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0
}

#[inline]
fn is_right_alt_vk(vk: u16, lparam: LPARAM) -> bool {
    vk == VK_RMENU.0 || (vk == VK_MENU.0 && ((lparam.0 as usize) & (1usize << 24)) != 0)
}

#[inline]
fn is_deferred_trigger_vk(vk: u16, lparam: LPARAM, trigger_key: u8) -> bool {
    if is_key_down(VK_CONTROL.0) || is_key_down(0x5B) || is_key_down(0x5C) {
        return false;
    }
    match trigger_key {
        1 => is_right_alt_vk(vk, lparam) && !is_key_down(VK_SHIFT.0),
        _ => vk == VK_SPACE.0 && is_key_down(VK_SHIFT.0) && !is_key_down(VK_MENU.0),
    }
}

/// 限制免切换延迟转换缓冲最长 64 字符（超限时优先沿最早空格边界丢弃头部旧词）
fn trim_deferred_buffer(buf: &mut String) {
    const MAX_LEN: usize = 64;
    if buf.len() <= MAX_LEN {
        return;
    }
    let excess = buf.len() - MAX_LEN;
    if let Some(sp) = buf[excess..].find(' ') {
        buf.drain(..excess + sp + 1);
    } else {
        buf.drain(..excess);
    }
}

#[inline]
fn is_key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

#[inline]
fn is_caps_lock_on() -> bool {
    unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 }
}

fn should_eat_key(vk: u16, lparam: LPARAM, chinese: bool, composing: bool, caps_on: bool) -> bool {
    if composing {
        if vk == VK_BACK.0
            || vk == VK_RETURN.0
            || vk == VK_ESCAPE.0
            || vk == VK_SPACE.0
            || vk == VK_LEFT.0
            || vk == VK_RIGHT.0
            || vk == VK_HOME.0
            || vk == VK_END.0
            || vk == VK_DOWN.0
            || vk == VK_UP.0
            || vk == VK_NEXT.0
            || vk == VK_PRIOR.0
            || vk == VK_TAB.0
        {
            return true;
        }
        return vk_to_ascii_char(vk, lparam).is_some();
    }
    if !chinese || caps_on {
        return false;
    }
    // 中文模式下数字小键盘的运算符（. / * - +）直接放行输出半角，方便表格与财务计算
    if vk == VK_DECIMAL.0
        || vk == VK_DIVIDE.0
        || vk == VK_MULTIPLY.0
        || vk == VK_SUBTRACT.0
        || vk == VK_ADD.0
    {
        return false;
    }
    if let Some(ch) = vk_to_ascii_char(vk, lparam) {
        // 非组词态下大写字母（Shift+A..Z）直接原生直通，绝不弹出候选窗；
        // 已在组词态中（上面 if composing 分支）仍允许大写字母进入中英混输（如 woyongRust）。
        return ch.is_ascii_lowercase() || ch.is_ascii_punctuation();
    }
    false
}

/// 键盘与鼠标共用上屏逻辑。仅完整的符号候选和用户本次按下的标点键可以移动光标。
fn candidate_commit(
    resp: &IpcResponse,
    text: &str,
    composing_key: Option<char>,
    armed: ArmedPair,
    recent: crate::edit_session::RecentRange,
) -> EditAction {
    armed.set(None);
    let mut text = text.to_string();
    let caret = if !resp.auto_pair_punctuation || resp.literal_commit {
        CommitCaret::End
    } else if let Some(&pair) = tj_ipc::SYMBOL_PAIRS.iter().find(|&&pair| pair == text) {
        CommitCaret::Inside(EmptyPair::complete(pair), armed)
    } else if resp.chinese_mode && resp.chinese_punctuation {
        composing_caret(&mut text, composing_key, resp.corner_quotes, armed)
    } else {
        CommitCaret::End
    };
    let caret = if matches!(caret, CommitCaret::End) && !resp.literal_commit {
        CommitCaret::Track(recent)
    } else { caret };
    EditAction::Commit { text, caret }
}

// [ ] 在组词时用于翻页或以词定字，单引号用于分音或快速选词。
fn composing_caret(
    text: &mut String,
    key: Option<char>,
    corner: bool,
    armed: ArmedPair,
) -> CommitCaret {
    match key {
        Some(ch @ ('(' | '<' | '"')) => {
            let Some((open, close)) = paired_wrap_symbols(ch, true, corner) else {
                return CommitCaret::End;
            };
            let Some(pair) = matching_pair(open, close) else { return CommitCaret::End };
            if ch == '"' && (text.ends_with(open) || text.ends_with(close)) {
                if let Some(closers) = closing_pair_symbols(ch) {
                    return CommitCaret::Closing { closers, quote: Some((pair, armed)) };
                }
            }
            if text.ends_with(open) {
                text.push_str(close);
                return CommitCaret::Inside(EmptyPair::typed(pair), armed);
            }
        }
        Some(ch @ (')' | '>' | '}')) => {
            if let Some(closers) = closing_pair_symbols(ch) {
                if text.ends_with(|c: char| closers.contains(c)) {
                    return CommitCaret::Closing { closers, quote: None };
                }
            }
        }
        _ => {}
    }
    CommitCaret::End
}

fn matching_pair(open: &str, close: &str) -> Option<&'static str> {
    tj_ipc::SYMBOL_PAIRS.iter().copied().find(|s| s.starts_with(open) && s.ends_with(close))
}

#[inline]
fn paired_wrap_symbols(
    ch: char,
    chinese_punct: bool,
    corner_quotes: bool,
) -> Option<(&'static str, &'static str)> {
    if chinese_punct {
        match ch {
            '"' => Some(if corner_quotes { ("「", "」") } else { ("“", "”") }),
            '\'' => Some(if corner_quotes { ("『", "』") } else { ("‘", "’") }),
            '(' => Some(("（", "）")),
            '[' => Some(("【", "】")),
            '<' => Some(("《", "》")),
            _ => None,
        }
    } else {
        match ch {
            '"' => Some(("\"", "\"")),
            '\'' => Some(("'", "'")),
            '(' => Some(("(", ")")),
            '[' => Some(("[", "]")),
            '<' => Some(("<", ">")),
            _ => None,
        }
    }
}

// 同一个收尾按键可能对应面板选出的不同形态。一次回读右侧字符即可判断。
fn closing_pair_symbols(ch: char) -> Option<&'static str> {
    match ch {
        ')' => Some("）)"),
        ']' => Some("】］〕〗]"),
        '}' => Some("｝}"),
        '>' => Some("》〉"),
        '"' => Some("”」"),
        '\'' => Some("’』"),
        _ => None,
    }
}

fn vk_to_ascii_char(vk: u16, lparam: LPARAM) -> Option<char> {
    if vk == VK_SPACE.0 {
        return Some(' ');
    }
    let mut kb = [0u8; 256];
    let mut buf = [0u16; 4];
    let scan = ((lparam.0 >> 16) & 0xFF) as u32;
    let n = unsafe {
        let _ = GetKeyboardState(&mut kb);
        ToUnicode(vk as u32, scan, Some(&kb), &mut buf, 0)
    };
    if n == 1 && buf[0] >= 0x20 && buf[0] < 0x7F {
        char::from_u32(buf[0] as u32)
    } else {
        None
    }
}

/// 裸输入边界（空格/标点/回车等）把当前缓冲提交为个人实体学习 token 的判定。
/// `had_hint` 为真时刚弹着「Tab 补全」胶囊，说明当前串只是已记住邮箱/号码的半截前缀，
/// 用户在 `wotrix@foxmail.co` 处随手按空格/走神停顿绝不能把它误收成新邮箱。
fn bare_learning_token(buf: String, had_hint: bool) -> Option<String> {
    if had_hint {
        return None;
    }
    if buf.len() >= 8
        && (buf.bytes().any(|b| b.is_ascii_digit()) || buf.contains('@') || buf.contains('.'))
    {
        Some(buf)
    } else {
        None
    }
}

#[cfg(test)]
mod bare_learning_tests {
    use super::bare_learning_token;

    #[test]
    fn pending_completion_hint_blocks_partial_entity_learning() {
        // 正打 wotrix@foxmail.com 的半途（还弹着补全胶囊）按空格：不把 .co 半截串学进词库
        assert_eq!(bare_learning_token("wotrix@foxmail.co".into(), true), None);
        // 无待补全提示时，8+ 字符且含数字/@/. 的裸串照常提交学习
        assert_eq!(
            bare_learning_token("13800138000".into(), false),
            Some("13800138000".into())
        );
        assert_eq!(
            bare_learning_token("wotrix@foxmail.com".into(), false),
            Some("wotrix@foxmail.com".into())
        );
        // 过短或纯英文单词不学习
        assert_eq!(bare_learning_token("wotrix".into(), false), None);
        assert_eq!(bare_learning_token("1380013".into(), false), None);
        // 带提示状态的任何串都不学（哪怕长度达标）
        assert_eq!(bare_learning_token("13800138000".into(), true), None);
    }
}
