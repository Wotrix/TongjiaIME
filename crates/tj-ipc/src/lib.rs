//! 高性能 Windows Named Pipe IPC（支持 AppContainer 沙箱宿主如 Edge/Chrome/Win11 Notepad/UWP）

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use thiserror::Error;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TokenIsAppContainer, TokenUser, SECURITY_ATTRIBUTES, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateProcessW, GetCurrentProcess, OpenProcess, OpenProcessToken, ResetEvent,
    WaitForSingleObject, CREATE_NO_WINDOW, DETACHED_PROCESS, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
};

pub const PIPE_NAME: &str = r"\\.\pipe\TongjiaRustImeSvcV1";
/// 候选窗发生鼠标点选/右键固定屏蔽后，tj-win-svc 向 TSF 宿主线程回调窗投递此消息，实现 0.1ms 实时上屏
pub const WM_APP_TSF_SYNC: u32 = 0x8042;
/// 仅查询焦点线程的桐家会话编号。0 表示旧版窗口，u32::MAX 表示当前不可语音输入。
pub const WM_APP_TSF_VOICE_TARGET: u32 = 0x8044;
pub const TSF_NOTIFY_CLASS: &str = "TongjiaRustTsfNotifyWndV1";
const MAX_FRAME_BYTES: usize = 512 * 1024;
/// 默认单次 IPC 读写总超时（ms），覆盖设置页 RPC 等慢操作，同时兜底永不永久挂死
pub const DEFAULT_CALL_TIMEOUT_MS: u32 = 3000;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("win32 error {0}")]
    Win32(u32),
    #[error("ipc timeout after {0}ms")]
    Timeout(u32),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaretRect {
    pub x: i32,
    pub y: i32,
    pub h: i32,
    /// 光标或首字矩形宽度（缺省为 0，兼容旧帧；用于按中心点挑选显示器防跨屏夹飞）
    #[serde(default)]
    pub w: i32,
}

impl CaretRect {
    /// 返回光标矩形中心坐标，避免跨双屏边界时仅凭左上角挑错显示器
    #[inline]
    pub fn center_point(self) -> (i32, i32) {
        (self.x + self.w.max(0) / 2, self.y + self.h.max(0) / 2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpecialAction {
    Backspace,
    Enter,
    Escape,
    Left,
    Right,
    Up,
    Down,
    TabToggleExpand,
    /// 对当前高亮候选触发续词/标点预览（Compact 与 ExpandedList 任意高亮项均适用）
    ContinueHighlighted,
    ShiftTap,
    TogglePunct,
    GridExpandOrNext,
    GridPrevOrCollapse,
    PageUp,
    PageDown,
    CapsLockChanged { caps_on: bool },
    /// 系统模式通知、游戏防误触等临时状态，兼容旧版 TSF 的自动切换。
    SetMode { chinese: bool },
    /// 用户在语言栏主动选择，和 ShiftTap 一样按应用持久化。
    ChooseMode { chinese: bool },
    ToggleTraditional,
    SetTraditional { traditional: bool },
    OpenSettings,
    OpenClipboard,
    OpenCustomPhrases,
    OpenSnippets,
    OpenDict,
    ShowTrayMenu { x: i32, y: i32 },
    /// 切入新文档时清理上个输入框，并将工具栏指向新焦点。
    DocumentFocus { in_game: bool },
    FocusLost,
    RevertLastCommit,
    Reselect { deferred: bool },
    ConfirmReselect { written: bool },
    /// 组合态拼音串内光标编辑（Ctrl+←/→、Home/End），不与 ←/→ 选候选冲突
    CursorLeft,
    CursorRight,
    CursorHome,
    CursorEnd,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcRequest {
    Ping,
    HandleChar {
        session_id: u64,
        ch: char,
        shift_held: bool,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    /// 热路径合并按键请求：一次 IPC 同步携带上文、真实焦点句柄与游戏 UI-less 预热提示，减少 2~3 次管道往返
    HandleCharFast {
        session_id: u64,
        ch: char,
        shift_held: bool,
        caret: Option<CaretRect>,
        host_hwnd: usize,
        #[serde(default)]
        focus_hwnd: usize,
        #[serde(default)]
        context_before: Option<String>,
        #[serde(default)]
        ui_less_hint: Option<bool>,
        /// Only an affirmative scope check at composition start permits local ranking logs.
        #[serde(default)]
        learning_allowed: bool,
    },
    HandleSpecial {
        session_id: u64,
        action: SpecialAction,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    SelectCandidate {
        session_id: u64,
        index: usize,
    },
    UpdateCaret {
        session_id: u64,
        caret: CaretRect,
        host_hwnd: usize,
    },
    /// 已上屏的原文由 TSF 在打开前和写入前各核对一次。试探阶段不打开候选窗。
    /// `at_cursor == true` 时无需刚提交记录，直接按光标前已有中文做纯追加续词预览。
    ContinueAfterCommit {
        session_id: u64,
        text: String,
        #[serde(default)]
        typed_before: Option<String>,
        #[serde(default)]
        at_cursor: bool,
        #[serde(default)]
        force_in_code: bool,
        probe: bool,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    SetContextBefore {
        session_id: u64,
        context: String,
    },
    /// 供 TSF 查询是否有来自候选窗鼠标点击产生的待上屏文本
    PollPendingCommit {
        session_id: u64,
    },
    GetMode {
        session_id: u64,
    },
    /// 通知服务端当前会话是否处于 TSF UI-less 模式（全屏游戏内由游戏引擎自绘候选框，隐藏外置浮窗）
    SetUiLess {
        session_id: u64,
        ui_less: bool,
    },
    /// 供独立按需设置进程（tj-settings.exe）读写配置、实时试打与管理词库
    SettingsRpc {
        action: String,
        payload: String,
    },
    /// 免切换延迟转换：将刚直通输入的缓冲区文本（拼音或中英混输）转为中文候选并返回首条原地替换
    DeferredConvert {
        session_id: u64,
        text: String,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    /// 免切换延迟转换：连续按触发键原地循环切换到下一个候选
    DeferredCycle {
        session_id: u64,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    /// 免切换延迟转换：按 Esc 原地还原回刚输入的原始英文/拼音
    DeferredRevert {
        session_id: u64,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    /// 静默观测裸数字/邮箱前缀流（零抢键）：命中已学个人实体时弹 Tab 补全轻胶囊，结束时顺手学习完整号码/邮箱
    ObserveBarePrefix {
        session_id: u64,
        prefix: String,
        #[serde(default)]
        commit_token: Option<String>,
        caret: Option<CaretRect>,
        host_hwnd: usize,
    },
    Shutdown,
}

impl IpcRequest {
    /// 返回绑定到特定输入会话的 `session_id`；全局管理请求返回 `None`
    pub fn session_id(&self) -> Option<u64> {
        match self {
            IpcRequest::Ping | IpcRequest::SettingsRpc { .. } | IpcRequest::Shutdown => None,
            IpcRequest::HandleChar { session_id, .. }
            | IpcRequest::HandleCharFast { session_id, .. }
            | IpcRequest::HandleSpecial { session_id, .. }
            | IpcRequest::SelectCandidate { session_id, .. }
            | IpcRequest::UpdateCaret { session_id, .. }
            | IpcRequest::ContinueAfterCommit { session_id, .. }
            | IpcRequest::SetContextBefore { session_id, .. }
            | IpcRequest::PollPendingCommit { session_id }
            | IpcRequest::GetMode { session_id }
            | IpcRequest::SetUiLess { session_id, .. }
            | IpcRequest::DeferredConvert { session_id, .. }
            | IpcRequest::DeferredCycle { session_id, .. }
            | IpcRequest::DeferredRevert { session_id, .. }
            | IpcRequest::ObserveBarePrefix { session_id, .. } => Some(*session_id),
        }
    }
}

/// 命名管道对端客户端进程身份（用于会话归属校验与沙箱权限隔离）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeClientIdentity {
    pub pid: u32,
    /// 客户端是否处于 AppContainer 或 Low 完整性沙箱中（沙箱进程只允许操作自身输入会话，不可调用管理类接口）
    pub is_sandboxed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutcomeKind {
    Consumed,
    Commit,
    PassThrough,
    Pong,
}

fn default_true_ipc() -> bool {
    true
}

fn default_page_size_ipc() -> usize {
    9
}

/// Windows 候选上屏与独立符号面板共用。每个符号占一个 UTF-16 码元。
pub const SYMBOL_PAIRS: &[&str] = &[
    "（）", "【】", "《》", "“”", "‘’", "「」", "『』", "〈〉", "〔〕", "〖〗",
    "［］", "｛｝", "()", "[]", "{}",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub kind: OutcomeKind,
    pub commit_text: Option<String>,
    /// 剪贴板、短语等按原文插入，即使内容恰好是一对括号也不移动光标。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub literal_commit: bool,
    pub preedit: String,
    pub is_composing: bool,
    pub chinese_mode: bool,
    pub chinese_punctuation: bool,
    #[serde(default)]
    pub traditional_mode: bool,
    #[serde(default = "default_true_ipc")]
    pub auto_pair_punctuation: bool,
    #[serde(default)]
    pub corner_quotes: bool,
    #[serde(default = "default_true_ipc")]
    pub game_mode_guard: bool,
    /// 免切换延迟转换总开关（默认关闭；开启后默认英文直通、按触发键原地转中文）
    #[serde(default)]
    pub deferred_mode: bool,
    /// 免切换延迟转换触发键（0 = Shift + Space，1 = RightAlt）
    #[serde(default)]
    pub deferred_trigger_key: u8,
    /// 原地替换校验期望文本（光标前必须与此文本严格一致才执行替换，防误删）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_expected: Option<String>,
    /// 原地替换目标文本
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_with: Option<String>,
    pub candidate_count: usize,
    /// 仅在 UI-less 模式（独占全屏游戏自绘候选框）下填充当前页候选列表，常规场景零开销跳过序列化
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    #[serde(default)]
    pub selected_index: usize,
    #[serde(default = "default_page_size_ipc")]
    pub page_size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_json: Option<String>,
    /// 命中个人实体前缀补全（如 138 -> 00138000）时返回待按 Tab 原地插入的剩余后缀
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_hint_suffix: Option<String>,
}

impl Default for IpcResponse {
    fn default() -> Self {
        Self {
            kind: OutcomeKind::PassThrough,
            commit_text: None,
            literal_commit: false,
            preedit: String::new(),
            is_composing: false,
            chinese_mode: true,
            chinese_punctuation: true,
            traditional_mode: false,
            auto_pair_punctuation: true,
            corner_quotes: false,
            game_mode_guard: true,
            deferred_mode: false,
            deferred_trigger_key: 0,
            replace_expected: None,
            replace_with: None,
            candidate_count: 0,
            candidates: Vec::new(),
            selected_index: 0,
            page_size: 9,
            rpc_json: None,
            personal_hint_suffix: None,
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// 发送长度前缀 JSON 帧
pub fn write_frame<T: Serialize>(handle: HANDLE, msg: &T) -> Result<(), IpcError> {
    let payload = serde_json::to_vec(msg)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol("frame too large".into()));
    }
    let len_bytes = (payload.len() as u32).to_le_bytes();
    write_all(handle, &len_bytes)?;
    write_all(handle, &payload)?;
    Ok(())
}

/// 读取长度前缀 JSON 帧
pub fn read_frame<T: for<'de> Deserialize<'de>>(handle: HANDLE) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    read_exact(handle, &mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol(format!("invalid frame length {len}")));
    }
    let mut buf = vec![0u8; len];
    read_exact(handle, &mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

fn write_all(handle: HANDLE, mut data: &[u8]) -> Result<(), IpcError> {
    while !data.is_empty() {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                handle,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(IpcError::Win32(unsafe { GetLastError() }));
        }
        if written == 0 {
            return Err(IpcError::Protocol("short write".into()));
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_exact(handle: HANDLE, mut buf: &mut [u8]) -> Result<(), IpcError> {
    while !buf.is_empty() {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                null_mut(),
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                return Err(IpcError::Win32(err));
            }
            return Err(IpcError::Win32(err));
        }
        if read == 0 {
            return Err(IpcError::Protocol("unexpected EOF".into()));
        }
        buf = &mut buf[read as usize..];
    }
    Ok(())
}

/// 查询当前进程所属用户 SID 字符串（如 `S-1-5-21-...`）
fn current_user_sid_string() -> Option<String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_wstr: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid_wstr) == 0 || sid_wstr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *sid_wstr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(sid_wstr, len);
        let sid_str = String::from_utf16_lossy(slice);
        LocalFree(sid_wstr.cast());
        if sid_str.starts_with("S-1-") {
            Some(sid_str)
        } else {
            None
        }
    }
}

/// 构造收窄后的管道安全描述符：
/// - 放行当前登录用户 SID、Built-in Administrators（兼容关闭 UAC / 提权应用）、SYSTEM、AppContainer（Edge/Chrome/UWP/Notepad）
/// - 明确剔除 `WD`（Everyone），阻断同机其他账户越权连接
/// - 附加 Low Mandatory Label，确保 Low 完整性 / 沙箱宿主可读可写
pub fn build_pipe_sddl() -> String {
    let user_ace = current_user_sid_string()
        .map(|sid| format!("(A;;GRGW;;;{sid})"))
        .unwrap_or_else(|| "(A;;GRGW;;;OW)".to_string());
    format!("D:{user_ace}(A;;GRGW;;;AC)(A;;GRGW;;;BA)(A;;GRGW;;;SY)S:(ML;;NW;;;LW)")
}

/// 读取命名管道对端进程 PID 及是否处于低权限/沙箱环境（AppContainer 或 Low Integrity）
pub fn query_pipe_client_identity(pipe: HANDLE) -> PipeClientIdentity {
    const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;
    let mut pid = 0u32;
    let got_pid = unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } != 0;
    if !got_pid || pid == 0 {
        return PipeClientIdentity {
            pid: 0,
            is_sandboxed: true,
        };
    }

    // 尝试以最小查询权限打开对端进程 Token：
    // 若对端是更高权限进程（如管理员提权窗口连到中完整性服务），OpenProcess 返回拒绝访问，
    // 此时对端并非沙箱进程，保持 is_sandboxed = false 避免误伤提权/关闭 UAC 场景。
    let hproc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if hproc.is_null() {
        return PipeClientIdentity {
            pid,
            is_sandboxed: false,
        };
    }
    let mut token: HANDLE = null_mut();
    let tok_ok = unsafe { OpenProcessToken(hproc, TOKEN_QUERY, &mut token) } != 0;
    unsafe {
        CloseHandle(hproc);
    }
    if !tok_ok || token.is_null() {
        return PipeClientIdentity {
            pid,
            is_sandboxed: false,
        };
    }

    let mut is_sandboxed = false;
    unsafe {
        let mut is_ac = 0u32;
        let mut out_len = 0u32;
        if GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&mut is_ac as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
            &mut out_len,
        ) != 0
            && is_ac != 0
        {
            is_sandboxed = true;
        }

        if !is_sandboxed {
            let mut needed = 0u32;
            GetTokenInformation(token, TokenIntegrityLevel, null_mut(), 0, &mut needed);
            if needed >= std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
                let mut buf = vec![0u8; needed as usize];
                if GetTokenInformation(
                    token,
                    TokenIntegrityLevel,
                    buf.as_mut_ptr().cast(),
                    needed,
                    &mut needed,
                ) != 0
                {
                    let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
                    let sid = label.Label.Sid;
                    if !sid.is_null() {
                        let count_ptr = GetSidSubAuthorityCount(sid);
                        if !count_ptr.is_null() && *count_ptr > 0 {
                            let idx = (*count_ptr as u32) - 1;
                            let rid_ptr = GetSidSubAuthority(sid, idx);
                            if !rid_ptr.is_null() && *rid_ptr < SECURITY_MANDATORY_MEDIUM_RID {
                                is_sandboxed = true;
                            }
                        }
                    }
                }
            }
        }
        CloseHandle(token);
    }

    PipeClientIdentity { pid, is_sandboxed }
}

/// 创建允许当前用户、管理员与 AppContainer 沙箱（Edge/Chrome/UWP/Win11 Notepad）读写的本地 Named Pipe 实例
pub fn create_server_pipe(pipe_name: &str) -> Result<HANDLE, IpcError> {
    let wide_name = to_wide(pipe_name);
    let sddl = to_wide(&build_pipe_sddl());
    let mut sd = null_mut();
    let sd_ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    };
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: if sd_ok != 0 { sd } else { null_mut() },
        bInheritHandle: 0,
    };

    let handle = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            if sd_ok != 0 { &mut sa } else { null_mut() },
        )
    };
    if sd_ok != 0 && !sd.is_null() {
        unsafe {
            LocalFree(sd);
        }
    }
    if handle == INVALID_HANDLE_VALUE {
        return Err(IpcError::Win32(unsafe { GetLastError() }));
    }
    Ok(handle)
}

pub fn accept_client(pipe: HANDLE) -> Result<(), IpcError> {
    let ok = unsafe { ConnectNamedPipe(pipe, null_mut()) };
    if ok != 0 {
        return Ok(());
    }
    let err = unsafe { GetLastError() };
    if err == ERROR_PIPE_CONNECTED {
        Ok(())
    } else {
        Err(IpcError::Win32(err))
    }
}

pub fn close_server_pipe(pipe: HANDLE) {
    unsafe {
        let _ = FlushFileBuffers(pipe);
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(pipe);
    }
}

/// 等待异步重叠 I/O 完成；若到达 deadline 仍未完成，取消 I/O 并同步等待内核释放对栈缓冲区的引用。
unsafe fn finish_overlapped(
    handle: HANDLE,
    event: HANDLE,
    ov: &mut OVERLAPPED,
    ok: i32,
    deadline: Instant,
    timeout_ms: u32,
) -> Result<u32, IpcError> {
    let mut transferred = 0u32;
    if ok != 0 {
        if GetOverlappedResult(handle, ov, &mut transferred, 0) == 0 {
            return Err(IpcError::Win32(GetLastError()));
        }
        return Ok(transferred);
    }
    let err = GetLastError();
    if err != ERROR_IO_PENDING {
        return Err(IpcError::Win32(err));
    }
    let rem_ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(u32::MAX as u128) as u32;
    match WaitForSingleObject(event, rem_ms) {
        WAIT_OBJECT_0 => {
            if GetOverlappedResult(handle, ov, &mut transferred, 0) == 0 {
                return Err(IpcError::Win32(GetLastError()));
            }
            Ok(transferred)
        }
        WAIT_TIMEOUT => {
            let _ = CancelIoEx(handle, ov);
            // Completion can win the cancellation race. Preserve bytes already
            // removed from the pipe, including a partial length prefix.
            if GetOverlappedResult(handle, ov, &mut transferred, 1) != 0 {
                return Ok(transferred);
            }
            Err(IpcError::Timeout(timeout_ms))
        }
        _ => {
            let wait_err = GetLastError();
            let _ = CancelIoEx(handle, ov);
            let mut ignored = 0u32;
            let _ = GetOverlappedResult(handle, ov, &mut ignored, 1);
            Err(IpcError::Win32(wait_err))
        }
    }
}

fn write_all_overlapped(
    handle: HANDLE,
    event: HANDLE,
    mut data: &[u8],
    deadline: Instant,
    timeout_ms: u32,
) -> Result<(), IpcError> {
    while !data.is_empty() {
        if Instant::now() >= deadline {
            return Err(IpcError::Timeout(timeout_ms));
        }
        let written = unsafe {
            let _ = ResetEvent(event);
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = event;
            let ok = WriteFile(
                handle,
                data.as_ptr(),
                data.len() as u32,
                null_mut(),
                &mut ov,
            );
            finish_overlapped(handle, event, &mut ov, ok, deadline, timeout_ms)?
        };
        if written == 0 {
            return Err(IpcError::Protocol("short write".into()));
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_some_overlapped(
    handle: HANDLE,
    event: HANDLE,
    buf: &mut [u8],
    deadline: Instant,
    timeout_ms: u32,
) -> Result<usize, IpcError> {
    let read = unsafe {
        let _ = ResetEvent(event);
        let mut ov: OVERLAPPED = std::mem::zeroed();
        ov.hEvent = event;
        let ok = ReadFile(
            handle,
            buf.as_mut_ptr(),
            buf.len() as u32,
            null_mut(),
            &mut ov,
        );
        finish_overlapped(handle, event, &mut ov, ok, deadline, timeout_ms)?
    };
    if read == 0 {
        return Err(IpcError::Protocol("unexpected EOF".into()));
    }
    Ok(read as usize)
}

fn read_exact_overlapped(
    handle: HANDLE,
    event: HANDLE,
    mut buf: &mut [u8],
    deadline: Instant,
    timeout_ms: u32,
) -> Result<(), IpcError> {
    while !buf.is_empty() {
        if Instant::now() >= deadline {
            return Err(IpcError::Timeout(timeout_ms));
        }
        let read = read_some_overlapped(handle, event, buf, deadline, timeout_ms)?;
        buf = &mut buf[read..];
    }
    Ok(())
}

fn write_frame_overlapped<T: Serialize>(
    handle: HANDLE,
    event: HANDLE,
    msg: &T,
    deadline: Instant,
    timeout_ms: u32,
) -> Result<(), IpcError> {
    let payload = serde_json::to_vec(msg)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol("frame too large".into()));
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&payload);
    write_all_overlapped(handle, event, &frame, deadline, timeout_ms)?;
    Ok(())
}

fn read_frame_overlapped<T: for<'de> Deserialize<'de>>(
    handle: HANDLE,
    event: HANDLE,
    deadline: Instant,
    timeout_ms: u32,
) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    read_exact_overlapped(handle, event, &mut len_buf, deadline, timeout_ms)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol(format!("invalid frame length {len}")));
    }
    let mut buf = vec![0u8; len];
    read_exact_overlapped(handle, event, &mut buf, deadline, timeout_ms)?;
    Ok(serde_json::from_slice(&buf)?)
}

/// 轻量客户端连接（基于 `FILE_FLAG_OVERLAPPED` 实现硬读写超时，杜绝后台异常拖死宿主 UI 线程）
pub struct PipeClient {
    handle: HANDLE,
    io_event: HANDLE,
    poisoned: bool,
    pending: Option<(Vec<u8>, usize)>,
}

impl PipeClient {
    pub fn connect(pipe_name: &str, timeout_ms: u32) -> Result<Self, IpcError> {
        let wide_name = to_wide(pipe_name);
        for _ in 0..3 {
            let h = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE {
                let ev = unsafe { CreateEventW(null(), 1, 0, null()) };
                if ev.is_null() {
                    let err = unsafe { GetLastError() };
                    unsafe {
                        CloseHandle(h);
                    }
                    return Err(IpcError::Win32(err));
                }
                return Ok(Self {
                    handle: h,
                    io_event: ev,
                    poisoned: false,
                    pending: None,
                });
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY {
                unsafe {
                    WaitNamedPipeW(wide_name.as_ptr(), timeout_ms);
                }
                continue;
            }
            return Err(IpcError::Win32(err));
        }
        Err(IpcError::Win32(ERROR_PIPE_BUSY))
    }

    /// Send exactly once. No other request can share the pipe until the
    /// matching response has been completely read or the client is dropped.
    pub fn start_key(&mut self, req: &IpcRequest, budget_ms: u32) -> Result<(), IpcError> {
        if self.poisoned || self.pending.is_some() {
            return Err(IpcError::Protocol("pipe unavailable".into()));
        }
        let deadline = Instant::now() + Duration::from_millis(budget_ms as u64);
        self.poisoned = true;
        write_frame_overlapped(self.handle, self.io_event, req, deadline, budget_ms)?;
        self.pending = Some((vec![0; 4], 0));
        self.poisoned = false;
        Ok(())
    }

    /// Yield to the application's message loop on a soft deadline. Never leave
    /// a kernel read outstanding across calls. Keep partial frames in order.
    pub fn poll_key(&mut self, budget_ms: u32) -> Result<Option<IpcResponse>, IpcError> {
        let (mut frame, mut pos) = self.pending.take()
            .ok_or_else(|| IpcError::Protocol("no pending key".into()))?;
        self.poisoned = true;
        let deadline = Instant::now() + Duration::from_millis(budget_ms as u64);
        loop {
            if pos == 4 && frame.len() == 4 {
                let len = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
                if len == 0 || len > MAX_FRAME_BYTES {
                    return Err(IpcError::Protocol(format!("invalid frame length {len}")));
                }
                frame.resize(len + 4, 0);
            }
            if pos == frame.len() {
                let reply = serde_json::from_slice(&frame[4..])?;
                self.poisoned = false;
                return Ok(Some(reply));
            }
            match read_some_overlapped(self.handle, self.io_event, &mut frame[pos..], deadline, budget_ms) {
                Ok(n) => pos += n,
                Err(IpcError::Timeout(_)) => {
                    self.pending = Some((frame, pos));
                    self.poisoned = false;
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn call(&mut self, req: &IpcRequest) -> Result<IpcResponse, IpcError> {
        self.call_with_timeout(req, DEFAULT_CALL_TIMEOUT_MS)
    }

    /// 在 `timeout_ms` 毫秒预算内完成写入与读取；一旦超时或出错即标记连接不可复用，避免半包错位。
    pub fn call_with_timeout(
        &mut self,
        req: &IpcRequest,
        timeout_ms: u32,
    ) -> Result<IpcResponse, IpcError> {
        if self.poisoned || self.pending.is_some() {
            return Err(IpcError::Protocol("pipe connection poisoned".into()));
        }
        let budget = timeout_ms.max(1);
        let deadline = Instant::now() + Duration::from_millis(budget as u64);
        let res = (|| {
            write_frame_overlapped(self.handle, self.io_event, req, deadline, budget)?;
            read_frame_overlapped(self.handle, self.io_event, deadline, budget)
        })();
        if res.is_err() {
            self.poisoned = true;
        }
        res
    }
}

impl Drop for PipeClient {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
        if !self.io_event.is_null() {
            unsafe {
                CloseHandle(self.io_event);
            }
        }
    }
}

/// 静默无黑框拉起守护进程 `tj-win-svc.exe`
pub fn spawn_service_detached(exe_path: &Path) -> Result<(), IpcError> {
    let mut cmd = to_wide(&format!("\"{}\"", exe_path.display()));
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            null(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW | DETACHED_PROCESS,
            null(),
            null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(IpcError::Win32(unsafe { GetLastError() }));
    }
    unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn test_pipe_sddl_excludes_everyone() {
        let sddl = build_pipe_sddl();
        assert!(!sddl.contains(";;;WD)"), "SDDL must not grant Everyone: {sddl}");
        assert!(sddl.contains(";;;AC)"), "SDDL must allow AppContainer: {sddl}");
        assert!(sddl.contains(";;;BA)"), "SDDL must allow Administrators (UAC-off compat): {sddl}");
        assert!(sddl.contains(";;;SY)"), "SDDL must allow SYSTEM: {sddl}");
        assert!(sddl.contains("S:(ML;;NW;;;LW)"), "SDDL must include Low mandatory label: {sddl}");
    }

    #[test]
    fn test_caret_rect_center_point() {
        let c = CaretRect {
            x: 1916,
            y: 400,
            h: 24,
            w: 16,
        };
        assert_eq!(c.center_point(), (1924, 412));
        let narrow = CaretRect {
            x: 100,
            y: 200,
            h: -4,
            w: -8,
        };
        assert_eq!(narrow.center_point(), (100, 200));
    }

    #[test]
    fn test_named_pipe_roundtrip() {
        let test_pipe = r"\\.\pipe\TongjiaRustImeIpcTestV1";
        let expected_pid = std::process::id();
        let server = thread::spawn(move || {
            let h = create_server_pipe(test_pipe).unwrap();
            accept_client(h).unwrap();
            let id = query_pipe_client_identity(h);
            assert_eq!(id.pid, expected_pid);
            assert!(!id.is_sandboxed);
            let req: IpcRequest = read_frame(h).unwrap();
            assert!(matches!(req, IpcRequest::Ping));
            let resp = IpcResponse {
                kind: OutcomeKind::Pong,
                ..Default::default()
            };
            write_frame(h, &resp).unwrap();
            close_server_pipe(h);
        });
        thread::sleep(std::time::Duration::from_millis(50));
        let mut client = PipeClient::connect(test_pipe, 1000).unwrap();
        let resp = client.call(&IpcRequest::Ping).unwrap();
        assert_eq!(resp.kind, OutcomeKind::Pong);
        server.join().unwrap();
    }

    #[test]
    fn slow_key_keeps_partial_header_and_body_without_replaying() {
        let name = r"\\.\pipe\TongjiaInputPartialReplyTest";
        let pipe = create_server_pipe(name).unwrap() as usize;
        let (send, recv) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let h = pipe as HANDLE;
            accept_client(h).unwrap();
            assert!(matches!(read_frame(h).unwrap(), IpcRequest::Ping));
            let reply = IpcResponse { preedit: "yi'ban'ban".into(), ..Default::default() };
            let body = serde_json::to_vec(&reply).unwrap();
            let size = (body.len() as u32).to_le_bytes();
            write_all(h, &size[..2]).unwrap();
            recv.recv().unwrap();
            write_all(h, &size[2..]).unwrap();
            write_all(h, &body[..7]).unwrap();
            recv.recv().unwrap();
            write_all(h, &body[7..]).unwrap();
            assert!(matches!(read_frame(h).unwrap(), IpcRequest::Shutdown));
            write_frame(h, &reply).unwrap();
            close_server_pipe(h);
        });
        let mut c = PipeClient::connect(name, 500).unwrap();
        c.start_key(&IpcRequest::Ping, 100).unwrap();
        for _ in 0..2 {
            assert!(c.poll_key(15).unwrap().is_none());
            assert!(c.call(&IpcRequest::Ping).is_err());
            send.send(()).unwrap();
        }
        assert_eq!(c.poll_key(1000).unwrap().unwrap().preedit, "yi'ban'ban");
        assert_eq!(c.call(&IpcRequest::Shutdown).unwrap().preedit, "yi'ban'ban");
        worker.join().unwrap();
    }

    #[test]
    fn test_call_with_timeout_unblocks_when_server_stalls() {
        use std::sync::{Arc, Condvar, Mutex};

        let test_pipe = r"\\.\pipe\TongjiaRustImeIpcTimeoutTestV1";
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_srv = Arc::clone(&release);

        let server = thread::spawn(move || {
            let h = create_server_pipe(test_pipe).unwrap();
            accept_client(h).unwrap();
            // 故意读完请求后卡住不回包，模拟后台服务突发阻塞
            let _req: Result<IpcRequest, _> = read_frame(h);
            let (lock, cvar) = &*release_srv;
            let mut done = lock.lock().unwrap();
            while !*done {
                done = cvar.wait(done).unwrap();
            }
            close_server_pipe(h);
        });

        thread::sleep(Duration::from_millis(50));
        let mut client = PipeClient::connect(test_pipe, 1000).unwrap();
        let start = Instant::now();
        let err = client
            .call_with_timeout(&IpcRequest::Ping, 60)
            .expect_err("stalled server must trigger timeout");
        let elapsed_ms = start.elapsed().as_millis();
        assert!(matches!(err, IpcError::Timeout(60)), "unexpected error: {err:?}");
        assert!(
            elapsed_ms < 500,
            "timeout must return promptly, took {elapsed_ms}ms"
        );
        // 超时后连接自动毒化，禁止复用产生半包错位
        assert!(client.call_with_timeout(&IpcRequest::Ping, 60).is_err());
        drop(client);

        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
        server.join().unwrap();
    }
}

/// Writable model location shared by Settings and the per-user input service.
pub fn voice_package_dir() -> Option<std::path::PathBuf> {
    let root = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    root.is_absolute().then(|| root.join("Tongjia").join("models").join("voice-v1"))
}
