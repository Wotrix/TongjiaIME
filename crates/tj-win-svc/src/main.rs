#![windows_subsystem = "windows"]

//! 桐家输入法 Rust 常驻守护进程 + 重做版「桐家品牌紫」原生 Win11 候选窗 + 系统托盘
//! - 鼠标点击候选词/单字通过 WM_APP_TSF_SYNC 0.1ms 实时回调 TSF 宿主线程瞬间上屏
//! - 统一选择状态机：紧凑单行条（↑/↓ 选词、=/PageDown/滚轮/⋯ 翻页、1-9 选当前页、Space 上屏高亮、Tab/⊞ 展开）
//!   + 展开 6×5 单字网格（方向键网格导航、1-9 选当前页单字、Space 上屏高亮单字、滚轮/</> 翻页）
//! - Windows 11 原生 DWM 圆角 + 原生淡紫边框 + GDI+ 抗锯齿胶囊 + IDC_HAND 手型指针 + 自动深浅色 + Per-Monitor DPI

mod clip_image;
mod popup_menu;
mod selection_log;
mod learning;
mod settings_ui;
mod symbols;
mod toolbar;
mod backup_file;
mod typing_stats;
mod foreground;
mod popup_render;
mod prefs;
mod voice;
use foreground::*;
use popup_render::*;
use prefs::*;

use anyhow::{Context, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::Instant;
use tj_core::{
    CandidateSource, DeferredTriggerKey, EdgeKind, EngineConfig, FuzzyConfig,
    ShuangpinScheme, SyllableTable, TypoLevel,
};
use tj_dict::TjDict;
use tj_ipc::{
    accept_client, close_server_pipe, create_server_pipe, query_pipe_client_identity, read_frame,
    write_frame, CaretRect, IpcRequest, IpcResponse, OutcomeKind, PipeClientIdentity,
    SpecialAction, PIPE_NAME, WM_APP_TSF_SYNC,
};
use tj_lm::{
    GramLm, NeuralReranker, NnlmModel, SlowPathReranker, SlowRerankRequest, SlowRerankResult,
    SlowScorer,
};
use tj_session::{InputSession, KeyOutcome, SessionSnapshot, WubiBundle};
use tj_userdb::UserDb;
use windows::Win32::Foundation::RECT as WinRect;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC as WinHdc;
use windows_core::PCWSTR as WinPcwstr;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT,
    SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, EndPaint, GdiFlush,
    GetGlyphIndicesW, GetMonitorInfoW, GetTextExtentPoint32W, InvalidateRect, MonitorFromPoint,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    FW_MEDIUM, FW_NORMAL, GGI_MARK_NONEXISTING_GLYPHS, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipSetSmoothingMode,
    GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, GpPath, GpPen,
    GpSolidFill, SmoothingModeAntiAlias, UnitPixel,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardOwner, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, TrackMouseEvent, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    KEYEVENTF_EXTENDEDKEY, MOD_WIN, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_LEFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetAncestor,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, KillTimer, LoadCursorW, LoadIconW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ASFW_ANY, CS_HREDRAW, CS_VREDRAW, GA_ROOT, GUITHREADINFO, GWLP_USERDATA, HICON, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MA_NOACTIVATE, MSG,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SW_HIDE, WM_APP, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const DWMWCP_ROUND: u32 = 2;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMSBT_NONE: u32 = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_ENDSESSION: u32 = 0x0016;
const CF_UNICODETEXT: u32 = 13;
const MAX_CLIPBOARD_HISTORY: usize = 60;
const HOTKEY_INPUT_PANEL_ID: i32 = 101;
const HOTKEY_CLIPBOARD_PANEL_ID: i32 = 102;
const VERT_EXPAND_COLS: usize = 4;
const TOOLS_MENU_COUNT: usize = 6;

const WM_APP_REFRESH: u32 = WM_APP + 1;
const WM_APP_SHUTDOWN: u32 = WM_APP + 3;
const WM_APP_SYNC_HOTKEYS: u32 = WM_APP + 4;

const TIMER_MODE_TOAST_ID: usize = 101;
const MODE_TOAST_DURATION_MS: u32 = 900;
const TIMER_PERSONAL_HINT_ID: usize = 102;
const PERSONAL_HINT_DURATION_MS: u32 = 7000;
const TIMER_ANIM_ID: usize = 103;
const ANIM_FRAME_MS: u32 = 10;
const TIMER_FG_TRACK_ID: usize = 104;
const FG_TRACK_INTERVAL_MS: u32 = 1200;

const IDI_TONGJIA_APP: u16 = 100;

const MENU_PIN_TOP: u32 = 1001;
const MENU_BLOCK_WORD: u32 = 1002;
const MENU_FORGET_USER_WORD: u32 = 1003;
const MENU_UNPIN_TOP: u32 = 1004;

const TRAY_CMD_CHINESE: u32 = 2001;
const TRAY_CMD_ENGLISH: u32 = 2002;
const TRAY_CMD_SIMPLIFIED: u32 = 2003;
const TRAY_CMD_TRADITIONAL: u32 = 2004;
const TRAY_CMD_TOGGLE_PUNCT: u32 = 2005;
const TRAY_CMD_SNIPPETS: u32 = 2006;
const TRAY_CMD_DICT: u32 = 2007;
const TRAY_CMD_SETTINGS: u32 = 2008;
const TRAY_CMD_CLIPBOARD: u32 = 2009;
const TRAY_CMD_TOGGLE_CHINESE: u32 = 2010;
const TRAY_CMD_TOGGLE_TRADITIONAL: u32 = 2011;
const TRAY_CMD_TOGGLE_TOOLBAR: u32 = 2012;
const TRAY_CMD_VOICE: u32 = 2013;
const TRAY_CMD_UPDATES: u32 = 2014;

/// 默认每页候选个数（对齐微信输入法 PC 版图一默认 9 个，可在功能面板切换 9/7/5）
const DEFAULT_PAGE_SIZE: usize = 9;
/// 下拉展开态基准网格：严格对齐微信输入法 5 行 × 6 列（5×6），长词智能跨 2/3/6 格且列线对齐
const EXPANDED_GRID_COLS: usize = 6;
const EXPANDED_VISIBLE_ROWS: usize = 5;
/// 符号/Emoji/颜文字面板顶部 8 分类标签栏高度（dp）
const SYMBOL_TAB_BAR_H: i32 = 36;

static UI_HWND: AtomicIsize = AtomicIsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(true);
pub(crate) static SUPPRESS_CLIP_CAPTURE: AtomicBool = AtomicBool::new(false);
static GLOBAL_CORE: OnceLock<Arc<ServiceCore>> = OnceLock::new();
static VOICE_CTRL: OnceLock<Arc<voice::VoiceController>> = OnceLock::new();

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct Theme {
    pub(crate) surface: u32,
    pub(crate) dwm_border: COLORREF,
    pub(crate) hairline: u32,
    pub(crate) brand: u32,
    pub(crate) brand_strong: u32,
    pub(crate) selected_bg: u32,
    pub(crate) selected_border: u32,
    pub(crate) hover_bg: u32,
    pub(crate) selected_text: COLORREF,
    pub(crate) selected_num: COLORREF,
    pub(crate) cell_bg: u32,
    pub(crate) text: COLORREF,
    pub(crate) text_dim: COLORREF,
    pub(crate) text_dim_argb: u32,
    pub(crate) text_faint: COLORREF,
    pub(crate) toast_bg: u32,
}

impl Theme {
    pub(crate) fn for_accent(accent: u8, light: bool) -> Self {
        let mut t = if light { Self::light() } else { Self::dark() };
        match accent {
            1 => {
                // 浅粉（清透樱花浅粉：浅粉高亮胶囊配深玫红文字，既柔和又高对比）
                if light {
                    t.brand = argb(255, 242, 162, 188);
                    t.brand_strong = argb(255, 194, 72, 114);
                    t.selected_bg = argb(255, 250, 214, 226);
                    t.selected_text = rgb(122, 35, 66);
                    t.selected_num = rgb(156, 62, 96);
                    t.dwm_border = rgb(249, 226, 234);
                    t.hairline = argb(255, 248, 228, 236);
                    t.hover_bg = argb(255, 254, 245, 248);
                } else {
                    t.brand = argb(255, 236, 162, 188);
                    t.brand_strong = argb(255, 246, 186, 208);
                    t.selected_bg = argb(255, 234, 164, 188);
                    t.selected_text = rgb(58, 17, 33);
                    t.selected_num = rgb(92, 34, 56);
                    t.dwm_border = rgb(96, 64, 78);
                }
            }
            2 => {
                // 玫红
                t.brand = argb(255, 208, 84, 122);
                t.brand_strong = argb(255, 192, 68, 106);
                t.selected_bg = argb(255, 208, 84, 122);
                if light {
                    t.dwm_border = rgb(246, 221, 230);
                    t.hairline = argb(255, 246, 226, 234);
                    t.hover_bg = argb(255, 253, 242, 246);
                } else {
                    t.dwm_border = rgb(92, 56, 72);
                }
            }
            3 => {
                // 青色
                t.brand = argb(255, 31, 168, 154);
                t.brand_strong = argb(255, 22, 146, 134);
                t.selected_bg = argb(255, 31, 168, 154);
                if light {
                    t.dwm_border = rgb(214, 239, 236);
                    t.hairline = argb(255, 222, 241, 238);
                    t.hover_bg = argb(255, 238, 250, 248);
                } else {
                    t.dwm_border = rgb(50, 82, 80);
                }
            }
            4 => {
                // 曜石灰
                if light {
                    t.brand = argb(255, 46, 50, 64);
                    t.brand_strong = argb(255, 32, 35, 46);
                    t.selected_bg = argb(255, 46, 50, 64);
                    t.dwm_border = rgb(224, 226, 232);
                    t.hairline = argb(255, 230, 232, 238);
                    t.hover_bg = argb(255, 242, 243, 247);
                } else {
                    t.brand = argb(255, 114, 122, 146);
                    t.brand_strong = argb(255, 138, 146, 170);
                    t.selected_bg = argb(255, 92, 100, 124);
                    t.dwm_border = rgb(72, 76, 88);
                }
            }
            _ => {} // 0: 桐家紫（默认）
        }
        t
    }

    fn light() -> Self {
        Self {
            surface: argb(255, 252, 252, 255),       // #FCFCFF 极纯净微冷霜白毛玻璃基准底
            dwm_border: rgb(224, 220, 240),          // 柔和通透 Win11 淡紫玻璃边
            hairline: argb(255, 230, 225, 243),      // 细腻分隔线
            brand: argb(255, 161, 135, 226),         // #A187E2 桐家品牌紫
            brand_strong: argb(255, 132, 110, 222),  // #846EDE
            selected_bg: argb(255, 161, 135, 226),   // #A187E2
            selected_border: 0,
            hover_bg: argb(255, 243, 239, 252),      // #F3EFFC
            selected_text: rgb(255, 255, 255),
            selected_num: rgb(242, 236, 255),
            cell_bg: argb(255, 248, 247, 253),       // #F8F7FD
            text: rgb(42, 41, 52),                   // #2A2934 高对比清透深墨字
            text_dim: rgb(138, 134, 158),            // #8A869E
            text_dim_argb: argb(255, 138, 134, 158),
            text_faint: rgb(146, 142, 166),
            toast_bg: argb(255, 252, 252, 255),
        }
    }

    fn dark() -> Self {
        Self {
            surface: argb(255, 34, 34, 46),          // #22222E 优雅深烟紫毛玻璃基准底
            dwm_border: rgb(78, 76, 98),
            hairline: argb(255, 66, 64, 80),         // #424050
            brand: argb(255, 161, 135, 226),         // #A187E2
            brand_strong: argb(255, 188, 174, 248),  // #BCAEF8
            selected_bg: argb(255, 161, 135, 226),
            selected_border: 0,
            hover_bg: argb(255, 54, 53, 68),         // #363544
            selected_text: rgb(255, 255, 255),
            selected_num: rgb(242, 236, 255),
            cell_bg: argb(255, 46, 45, 59),          // #2E2D3B
            text: rgb(246, 245, 250),                // #F6F5FA
            text_dim: rgb(174, 171, 188),            // #AEABBC
            text_dim_argb: argb(255, 174, 171, 188),
            text_faint: rgb(144, 141, 158),          // #908D9E
            toast_bg: argb(255, 34, 34, 46),
        }
    }
}

pub(crate) fn is_system_light_theme() -> bool {
    // 2 秒 TTL 缓存系统主题，避免每次击键和 100Hz 动画循环重复查询 Windows 注册表
    static CACHE: OnceLock<Mutex<(std::time::Instant, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new((
            std::time::Instant::now() - std::time::Duration::from_secs(10),
            true,
        ))
    });
    if let Ok(mut guard) = cache.lock() {
        if guard.0.elapsed() < std::time::Duration::from_secs(2) {
            return guard.1;
        }
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let name = to_wide("AppsUseLightTheme");
        let mut val: u32 = 1;
        let mut sz: u32 = std::mem::size_of::<u32>() as u32;
        unsafe {
            let _ = RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                &mut val as *mut u32 as *mut _,
                &mut sz,
            );
        }
        let light = val != 0;
        *guard = (std::time::Instant::now(), light);
        return light;
    }
    true
}

pub(crate) fn resolve_light_theme(theme_mode: &str) -> bool {
    match theme_mode {
        "light" => true,
        "dark" => false,
        _ => is_system_light_theme(),
    }
}

/// 候选浮窗 6 种视图态（参考微信输入法 PC 版）
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PopupView {
    /// 默认紧凑单行：[1..N] | [∨ 下拉] [⋯ 功能]
    #[default]
    Compact,
    /// 图二：5×6 无限往下滑候选面板（极细横分隔线 + 右侧极细圆角滚动条）
    ExpandedList,
    /// 图一：2×4 功能面板（序号 1~8 + 线条矢量小图标 + 品牌紫宽大高亮块）
    ToolsMenu,
    /// 6 列常用符号无限下滑面板
    SymbolPicker,
    /// 本地剪贴板历史（纯内存最近 20 条，5 行下滑列表）
    ClipboardPicker,
    /// 常用语快捷列表（加载自 snippets.txt，支持一键编辑）
    SnippetPicker,
    /// 图一/图二：日期 / 时间 / 星期等二级竖向多格式菜单（按 1..9 或点击直出，Esc/Backspace 退回）
    QuickMenu,
}

impl PopupView {
    fn commits_literal_text(self) -> bool {
        matches!(self, Self::ClipboardPicker | Self::SnippetPicker | Self::QuickMenu)
    }

    #[inline]
    fn is_overlay_panel(self) -> bool {
        matches!(
            self,
            PopupView::ToolsMenu
                | PopupView::SymbolPicker
                | PopupView::ClipboardPicker
                | PopupView::SnippetPicker
                | PopupView::QuickMenu
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
enum HitTarget {
    Candidate {
        cand_index: usize,
        word: String,
        clean_pinyin: String,
    },
    ActionToggleExpand,
    ActionOpenTools,
    ActionPagePrev,
    ActionPageNext,
    ToolItem(usize),
    SymbolTab(usize),
    SymbolItem(usize),
    ClipboardItem(usize),
    SnippetItem(usize),
    SnippetOpenEditor,
    QuickMenuItem(usize),
    ActionAcceptPersonalHint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PersonalHintToast {
    label: String,
    typed_prefix: String,
    suffix: String,
    full_value: String,
}

#[derive(Clone)]
struct HitBox {
    rect: RECT,
    target: HitTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum ModeToastKind {
    Chinese,
    English,
    CapsLockOn,
    /// 免切换延迟转换提示胶囊（如 `1/5 再按切词 · Esc 还原` 或 `已还原原文`）
    DeferredHint(String),
}

/// 鼠标点选 / 右键修改后，投递给 TSF 宿主线程立刻同步的异步结果
#[derive(Clone, Debug)]
enum PendingAsyncSync {
    Candidate(String, Option<String>),
    Commit(String),
    RefreshPreedit,
}

/// 计算单个字符在 19px 基准字号下的视觉宽度权重（10 ≈ 1 个标准半角字母，20 ≈ 1 个汉字）
#[inline]
fn expanded_char_visual_weight(c: char) -> usize {
    if !c.is_ascii() {
        return 20;
    }
    match c {
        'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '1' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => {
            5
        }
        ' ' | '(' | ')' | '[' | ']' | '-' | '/' => 6,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | '#' | '&' => 14,
        _ => 10,
    }
}

/// 按当前候选字号与精细字符宽度计算候选词在 5×6 基准网格中占据的列数（1 / 2 / 3 / 6 格）：
/// - 基准宽 570dp（内容 551dp，单格 91.8dp），已扣除左序号槽 20dp + 右留白 10dp + 格间缝隙 8dp；
/// - 19px 基准下：1~3 汉字稳占 1 格（6 列）；4~7 汉字或 s@qq.com~s@didiglobal.com 邮箱稳占 2 格（3 列）；
///   8~12 汉字或超长邮箱/网址占 3 格（2 列）；超长整句占满 6 格（1 列）。
fn expanded_item_col_span_for_font(text: &str, font_size: u8) -> usize {
    let units: usize = text.chars().map(expanded_char_visual_weight).sum();
    let est_dp = (units as f64) * 0.94 * ((font_size.clamp(15, 27) as f64) / 19.0);
    if est_dp <= 61.0 {
        1
    } else if est_dp <= 152.0 {
        2
    } else if est_dp <= 244.0 {
        3
    } else {
        EXPANDED_GRID_COLS
    }
}

#[inline]
fn current_expanded_font_size() -> u8 {
    GLOBAL_CORE
        .get()
        .map(|c| c.snapshot_prefs().candidate_font_size)
        .unwrap_or(19)
}

/// 将候选列表按 5×6 基准网格切分成行：每行元素为 (cand_index, col_start, col_span)
/// 严格执行列轨对齐（Grid Rail Snapping），确保上下行文字垂直笔直对齐、绝不出现 2+3 / 3+2 错位：
/// - span=1 落 0..6；
/// - span=2 对齐偶数轨 0 / 2 / 4；
/// - span=3 只落 0 / 3，且不与 span=2 同行混排（永不挤歪列线）；
/// - span=6 独占整行 0..6。
fn build_expanded_rows(cands: &[tj_core::Candidate]) -> Vec<Vec<(usize, usize, usize)>> {
    build_expanded_rows_for_font(cands, current_expanded_font_size())
}

fn build_expanded_rows_for_font(
    cands: &[tj_core::Candidate],
    font_size: u8,
) -> Vec<Vec<(usize, usize, usize)>> {
    let mut rows: Vec<Vec<(usize, usize, usize)>> = Vec::new();
    let mut cur_row: Vec<(usize, usize, usize)> = Vec::new();
    let mut col = 0usize;

    for (idx, c) in cands.iter().enumerate() {
        let span = expanded_item_col_span_for_font(&c.text, font_size).min(EXPANDED_GRID_COLS);

        // 根据 span 决定本行合法落点；若无法与本行列轨对齐或超出 6 格则另起一行
        let aligned_col = match span {
            1 => {
                if col + 1 <= EXPANDED_GRID_COLS {
                    Some(col)
                } else {
                    None
                }
            }
            2 => {
                let next_even = col + (col % 2);
                let has_span3 = cur_row.iter().any(|&(_, _, s)| s == 3);
                if !has_span3 && next_even + 2 <= EXPANDED_GRID_COLS {
                    Some(next_even)
                } else {
                    None
                }
            }
            3 => {
                if col == 0 {
                    Some(0)
                } else if col <= 3 && cur_row.iter().all(|&(_, _, s)| s == 3) {
                    Some(3)
                } else {
                    None
                }
            }
            _ => {
                if col == 0 {
                    Some(0)
                } else {
                    None
                }
            }
        };

        let target_col = match aligned_col {
            Some(c_start) => c_start,
            None => {
                if !cur_row.is_empty() {
                    rows.push(std::mem::take(&mut cur_row));
                }
                0
            }
        };

        cur_row.push((idx, target_col, span));
        col = target_col + span;
        if col >= EXPANDED_GRID_COLS {
            rows.push(std::mem::take(&mut cur_row));
            col = 0;
        }
    }
    if !cur_row.is_empty() {
        rows.push(cur_row);
    }
    rows
}

fn find_row_col_of_cand(rows: &[Vec<(usize, usize, usize)>], cand_idx: usize) -> (usize, usize) {
    for (r, row) in rows.iter().enumerate() {
        for &(ci, col_start, _) in row {
            if ci == cand_idx {
                return (r, col_start);
            }
        }
    }
    (0, 0)
}

fn pick_nearest_in_row(row: &[(usize, usize, usize)], target_col: usize) -> usize {
    row.iter()
        .min_by_key(|&&(_, col_start, _)| col_start.abs_diff(target_col))
        .map(|&(ci, _, _)| ci)
        .unwrap_or(0)
}

#[derive(Debug, PartialEq, Eq)]
enum CompactDigit {
    Pick(usize),
    Append,
    Ignore,
}

// digit 是数字键在当前页内的零基序号。空位不能回落到第一页选词。
fn compact_digit(selected: usize, size: usize, total: usize, digit: usize) -> CompactDigit {
    let start = selected / size * size;
    if digit < size && start + digit < total {
        CompactDigit::Pick(start + digit)
    } else if start == 0 && digit >= total {
        CompactDigit::Append
    } else {
        CompactDigit::Ignore
    }
}

struct SessionSlot {
    session: InputSession,
    /// TSF 宿主线程的回调 HWND（用于鼠标点选后 0.1ms 实时上屏）
    host_hwnd: usize,
    /// 宿主真实焦点窗口句柄（区别于线程内固定回调窗 notify_hwnd，用于在同进程切窗/切聊天对象时清空上下文）
    focus_hwnd: usize,
    /// 当前会话最近聚焦的宿主进程名（用于 App-Aware 自动记忆中英文状态）
    app_exe: Option<String>,
    /// 系统模式通知或游戏保护只影响当前焦点，不覆盖应用偏好。
    temporary_mode: bool,
    /// 当前浮窗视图（紧凑单行 / 无限下滑展开 / 2×4 功能面板 / 符号盘）
    view: PopupView,
    /// 当前候选高亮索引
    selected_index: usize,
    /// 下拉展开态当前顶部滚动行号（支持滚轮/方向键一直往下滑）
    scroll_row: usize,
    /// 功能面板（0..8）当前高亮项
    tool_selected: usize,
    /// 符号/Emoji/颜文字面板当前分类、高亮项与滚动行号
    symbol_cat: usize,
    symbol_selected: usize,
    symbol_scroll_row: usize,
    /// 剪贴板 / 常用语 / 二级快捷菜单的高亮项与顶部滚动行号
    list_selected: usize,
    list_scroll_row: usize,
    /// 二级竖向快捷菜单条目（日期/时间/星期多格式）
    quick_menu_items: Vec<String>,
    /// 当前会话是否由宿主游戏接管 UI-less 候选框绘制（为 true 时抑制外置候选窗，防止独占全屏切屏）
    ui_less: bool,
    /// 慢模型回调只能作用于同一版输入。
    input_rev: u64,
    learning_generation: u64,
    pending_learning: Option<learning::Undo>,
    // TSF 会话在同窗换输入框后可能仍沿用同一编号。
    voice_focus: Arc<()>,
    pending_sync: Vec<PendingAsyncSync>,
}

impl SessionSlot {
    /// 先校验输入目标，再接收宿主上文。零句柄表示本次请求没有提供该信息。
    fn update_input_target(&mut self, host: usize, focus: usize) {
        let host_changed = host != 0 && self.host_hwnd != 0 && self.host_hwnd != host;
        let focus_changed = focus != 0 && self.focus_hwnd != 0 && self.focus_hwnd != focus;
        if host_changed || focus_changed {
            self.learning_generation = 0;
            self.session.set_local_ranker(None, 0);
            self.session.reset_input_context();
        }
        if host != 0 {
            self.host_hwnd = host;
        }
        if focus != 0 || host_changed {
            self.focus_hwnd = focus;
        }
    }

    // 键盘、鼠标、横竖排与 TSF 无窗口模式共用分页规则。展开列表保留用户设置。
    fn page_size(&self, configured: usize) -> usize {
        if self.view == PopupView::Compact {
            self.session.compact_page_size(configured)
        } else {
            configured
        }
    }

    /// 先整体切换配置，再重算一次，避免新旧规则在同一组候选中混用。
    fn sync_engine_config(&mut self, config: &EngineConfig) -> bool {
        if self.session.config == *config {
            return false;
        }
        self.session.config.clone_from(config);
        if !self.session.is_composing() {
            return false;
        }
        self.session.refresh_candidates_in_place();
        self.reset_selection();
        true
    }

    fn reset_selection(&mut self) {
        self.selected_index = 0;
        self.scroll_row = 0;
    }

    fn reset_all_ui(&mut self) {
        self.view = PopupView::Compact;
        self.selected_index = 0;
        self.scroll_row = 0;
        self.tool_selected = 0;
        self.symbol_selected = 0;
        self.symbol_scroll_row = 0;
        self.list_selected = 0;
        self.list_scroll_row = 0;
        self.quick_menu_items.clear();
    }

    fn ensure_list_row_visible(&mut self, total: usize) {
        if total == 0 {
            self.list_selected = 0;
            self.list_scroll_row = 0;
            return;
        }
        if self.list_selected >= total {
            self.list_selected = total - 1;
        }
        let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
        if self.list_selected < self.list_scroll_row {
            self.list_scroll_row = self.list_selected;
        } else if self.list_selected >= self.list_scroll_row + EXPANDED_VISIBLE_ROWS {
            self.list_scroll_row = self.list_selected + 1 - EXPANDED_VISIBLE_ROWS;
        }
        self.list_scroll_row = self.list_scroll_row.min(max_scroll);
    }

    fn ensure_selected_row_visible(&mut self, rows: &[Vec<(usize, usize, usize)>]) {
        let total_rows = rows.len().max(1);
        let max_scroll = total_rows.saturating_sub(EXPANDED_VISIBLE_ROWS);
        let (sel_row, _) = find_row_col_of_cand(rows, self.selected_index);
        if sel_row < self.scroll_row {
            self.scroll_row = sel_row;
        } else if sel_row >= self.scroll_row + EXPANDED_VISIBLE_ROWS {
            self.scroll_row = sel_row + 1 - EXPANDED_VISIBLE_ROWS;
        }
        self.scroll_row = self.scroll_row.min(max_scroll);
    }

    fn cycle_panel(&mut self, backwards: bool) {
        let count = self.session.candidates().len().max(1);
        let step = if backwards { count - 1 } else { 1 };
        self.selected_index = (self.selected_index + step) % count;
        if self.view == PopupView::ExpandedList {
            let rows = build_expanded_rows(self.session.candidates());
            self.ensure_selected_row_visible(&rows);
        }
    }

    /// 切入 5×6 展开面板：绝不一次性加载全词典，仅当当前已加载行数偏少时按需预拉 1 批（60 项）
    fn enter_expanded_list(&mut self) -> bool {
        self.view = PopupView::ExpandedList;
        let rows = build_expanded_rows(self.session.candidates());
        let mut loaded = false;
        if rows.len() < EXPANDED_VISIBLE_ROWS + 4 && self.session.has_more_candidates() {
            loaded = self.session.load_more_candidates(60) > 0;
        }
        let rows = build_expanded_rows(self.session.candidates());
        self.ensure_selected_row_visible(&rows);
        loaded
    }

    /// 5×6 展开列表动态流式触底预加载：距离底部 ≤ 4 行时按需动态续拉下一批（60 项 ≈ 10 行）
    fn maybe_load_more_for_scroll(&mut self) -> bool {
        if self.session.is_continuing() || self.session.is_reselecting() || !self.session.has_more_candidates() {
            return false;
        }
        let rows = build_expanded_rows(self.session.candidates());
        let (sel_row, _) = find_row_col_of_cand(&rows, self.selected_index);
        let frontier = (self.scroll_row + EXPANDED_VISIBLE_ROWS).max(sel_row + 1);
        if frontier + 4 >= rows.len() {
            self.session.load_more_candidates(60) > 0
        } else {
            false
        }
    }

    /// 紧凑单行态快翻到末尾页时动态续拉下一批（60 项）
    fn maybe_load_more_for_compact(&mut self, page_size: usize) -> bool {
        if !self.session.has_more_candidates() {
            return false;
        }
        if self.selected_index + page_size * 2 >= self.session.candidates().len() {
            self.session.load_more_candidates(60) > 0
        } else {
            false
        }
    }

    fn ensure_symbol_row_visible(&mut self) {
        let cat = symbols::current_category(self.symbol_cat);
        let cols = cat.cols.max(1);
        let total = cat.items.len();
        if total == 0 {
            self.symbol_selected = 0;
            self.symbol_scroll_row = 0;
            return;
        }
        if self.symbol_selected >= total {
            self.symbol_selected = total - 1;
        }
        let total_rows = total.div_ceil(cols).max(1);
        let max_scroll = total_rows.saturating_sub(EXPANDED_VISIBLE_ROWS);
        let sel_row = self.symbol_selected / cols;
        if sel_row < self.symbol_scroll_row {
            self.symbol_scroll_row = sel_row;
        } else if sel_row >= self.symbol_scroll_row + EXPANDED_VISIBLE_ROWS {
            self.symbol_scroll_row = sel_row + 1 - EXPANDED_VISIBLE_ROWS;
        }
        self.symbol_scroll_row = self.symbol_scroll_row.min(max_scroll);
    }

    fn switch_symbol_cat(&mut self, next_cat: usize) {
        self.symbol_cat = next_cat % symbols::SYMBOL_CATEGORIES.len();
        self.symbol_selected = 0;
        self.symbol_scroll_row = 0;
    }

    fn clamp_selection(&mut self, snap: &SessionSnapshot) {
        if snap.candidates.is_empty() {
            self.selected_index = 0;
            self.scroll_row = 0;
            if matches!(self.view, PopupView::ExpandedList | PopupView::Compact) {
                self.view = PopupView::Compact;
            }
            return;
        }
        if self.selected_index >= snap.candidates.len() {
            self.selected_index = snap.candidates.len() - 1;
        }
        if self.view == PopupView::ExpandedList {
            let rows = build_expanded_rows(&snap.candidates);
            self.ensure_selected_row_visible(&rows);
        }
    }
}

#[derive(Clone)]
struct UiDisplayState {
    visible: bool,
    active_session_id: u64,
    snapshot: Option<SessionSnapshot>,
    show_converted_base: bool,
    caret: CaretRect,
    /// 当前 caret 是否已由 UpdatePreedit 后的精确 UpdateCaret 校准
    caret_confirmed: bool,
    /// 最近一次收到真实光标坐标的时间与所属窗口句柄（避免过期或默认 (200,200) 坐标导致输入板乱漂）
    caret_updated_at: Option<std::time::Instant>,
    caret_hwnd: usize,
    page_size: usize,
    traditional_mode: bool,
    auto_space: bool,
    chinese_punctuation: bool,
    view: PopupView,
    selected_index: usize,
    scroll_row: usize,
    tool_selected: usize,
    symbol_cat: usize,
    symbol_selected: usize,
    symbol_scroll_row: usize,
    list_selected: usize,
    list_scroll_row: usize,
    clipboard_items: Vec<String>,
    snippet_items: Vec<String>,
    quick_menu_items: Vec<String>,
    caps_on: bool,
    chinese_mode: bool,
    mode_toast: Option<ModeToastKind>,
    toast_seq: u64,
    personal_hint: Option<PersonalHintToast>,
    personal_hint_seq: u64,
    hover_idx: Option<usize>,
    hit_boxes: Vec<HitBox>,
    /// 横排紧凑模式本页实际绘制出的可见候选数（防止按数字盲选超出屏幕被截断的不可见候选）
    compact_visible_count: usize,
}

impl Default for UiDisplayState {
    fn default() -> Self {
        Self {
            visible: false,
            active_session_id: 0,
            snapshot: None,
            show_converted_base: false,
            caret: CaretRect { x: 0, y: 0, h: 0, w: 0 },
            caret_confirmed: false,
            caret_updated_at: None,
            caret_hwnd: 0,
            page_size: DEFAULT_PAGE_SIZE,
            traditional_mode: false,
            auto_space: false,
            chinese_punctuation: true,
            view: PopupView::Compact,
            selected_index: 0,
            scroll_row: 0,
            tool_selected: 0,
            symbol_cat: 0,
            symbol_selected: 0,
            symbol_scroll_row: 0,
            list_selected: 0,
            list_scroll_row: 0,
            clipboard_items: Vec::new(),
            snippet_items: Vec::new(),
            quick_menu_items: Vec::new(),
            caps_on: false,
            chinese_mode: true,
            mode_toast: None,
            toast_seq: 0,
            personal_hint: None,
            personal_hint_seq: 0,
            hover_idx: None,
            hit_boxes: Vec::new(),
            compact_visible_count: DEFAULT_PAGE_SIZE,
        }
    }
}

fn post_tsf_sync(host_hwnd: usize) {
    if host_hwnd != 0 {
        unsafe {
            PostMessageW(host_hwnd as HWND, WM_APP_TSF_SYNC, 0, 0);
        }
    }
}

/// 检测当前剪贴板是否携带 Windows 标准隐私/防监控标记（1Password、Bitwarden、KeePass 等密码管理器通用）
unsafe fn clipboard_is_sensitive() -> bool {
    static FMT_EXCLUDE: OnceLock<u32> = OnceLock::new();
    static FMT_CAN_HISTORY: OnceLock<u32> = OnceLock::new();
    static FMT_VIEWER_IGNORE: OnceLock<u32> = OnceLock::new();

    let fmt_exclude = *FMT_EXCLUDE.get_or_init(|| {
        let w = to_wide("ExcludeClipboardContentFromMonitorProcessing");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_exclude != 0 && IsClipboardFormatAvailable(fmt_exclude) != 0 {
        return true;
    }

    let fmt_ignore = *FMT_VIEWER_IGNORE.get_or_init(|| {
        let w = to_wide("Clipboard Viewer Ignore");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_ignore != 0 && IsClipboardFormatAvailable(fmt_ignore) != 0 {
        return true;
    }

    let fmt_history = *FMT_CAN_HISTORY.get_or_init(|| {
        let w = to_wide("CanIncludeInClipboardHistory");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_history != 0 && IsClipboardFormatAvailable(fmt_history) != 0 {
        let handle = GetClipboardData(fmt_history);
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u32;
            let allow = if !ptr.is_null() {
                let v = *ptr;
                GlobalUnlock(handle);
                v != 0
            } else {
                true
            };
            if !allow {
                return true;
            }
        }
    }
    false
}

pub(crate) fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        if clipboard_is_sensitive() {
            CloseClipboard();
            return None;
        }
        let mut result = None;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 4096 && *ptr.add(len) != 0 {
                    len += 1;
                }
                if len > 0 {
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    if !text.trim().is_empty() {
                        result = Some(text);
                    }
                }
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        result
    }
}

fn single_line_preview(text: &str) -> String {
    if let Some((_, w, h)) = clip_image::parse_image_meta(text) {
        return format!("[图片 {w}×{h}]");
    }
    let mut out = String::with_capacity(text.len().min(128));
    let mut prev_space = false;
    for ch in text.trim().chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= 48 {
            out.push('…');
            break;
        }
    }
    out
}

fn load_or_init_snippets(path: &Path) -> Vec<String> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let default_content =
            "# 桐家输入法 · 常用语配置文件（每行一条，# 开头为注释，保存后立即生效）\n";
        let _ = std::fs::write(path, default_content);
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// 解析单行常用语配置：支持 `内容`（默认首字母触发）与 `触发词\t内容`（自定义触发词），
/// 并将存盘转义的 `\\n` 还原为真实换行符
fn parse_snippet_line(raw: &str) -> (String, String) {
    let (trigger, body) = match raw.split_once('\t') {
        Some((t, b)) => (t.trim().to_string(), b.trim().to_string()),
        None => (String::new(), raw.trim().to_string()),
    };
    let text = body.replace("\\n", "\n");
    (trigger, text)
}

fn snippet_commit_text(raw: &str) -> String {
    let (_, text) = parse_snippet_line(raw);
    tj_filter::vmode::expand_macro_vars(&text)
}

/// 为每条常用语建立触发索引：
/// - 若填写了自定义触发词（支持英文/中文/数字，<=8 字），按触发词注册；
/// - 若留空，则自动提取前 2~3 个汉字（或英文）最高频拼音首字母简码（如「桐家输入法…」-> "tjs" / "tj"）
fn build_snippet_triggers(dict: &TjDict, snippets: &[String]) -> Vec<(String, String)> {
    if snippets.is_empty() {
        return Vec::new();
    }
    let parsed: Vec<(String, String)> = snippets.iter().map(|s| parse_snippet_line(s)).collect();
    let mut needed: rustc_hash::FxHashSet<char> = rustc_hash::FxHashSet::default();
    for (trigger, text) in &parsed {
        if !trigger.is_empty() {
            continue;
        }
        for ch in text
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）' | '“' | '”'))
            .take(3)
        {
            if !ch.is_ascii() {
                needed.insert(ch);
            }
        }
    }
    let mut char_initial: FxHashMap<char, (char, u32)> = FxHashMap::default();
    if !needed.is_empty() {
        let tbl = tj_core::SyllableTable::global();
        for b in b'a'..=b'z' {
            let letter = b as char;
            let prefix = [b];
            let p_str = std::str::from_utf8(&prefix).unwrap_or("");
            for &sid in tbl.completions_for_prefix(p_str) {
                for hit in dict.lookup_chars(sid, 256) {
                    let mut chars = hit.word.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        if needed.contains(&c) {
                            let entry = char_initial.entry(c).or_insert((letter, 0));
                            if hit.freq > entry.1 {
                                *entry = (letter, hit.freq);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut pairs = Vec::new();
    for (trigger, text) in parsed {
        if text.is_empty() {
            continue;
        }
        if !trigger.is_empty() {
            let key = if trigger.is_ascii() {
                trigger.to_ascii_lowercase()
            } else {
                trigger
            };
            pairs.push((key, text));
            continue;
        }
        let mut code = String::with_capacity(3);
        for ch in text
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）' | '“' | '”'))
            .take(3)
        {
            if ch.is_ascii_alphabetic() {
                code.push(ch.to_ascii_lowercase());
            } else if let Some(&(init, _)) = char_initial.get(&ch) {
                code.push(init);
            }
        }
        if code.len() >= 2 {
            pairs.push((code.clone(), text.clone()));
            if code.len() >= 3 {
                pairs.push((code[..2].to_string(), text));
            }
        }
    }
    pairs
}

pub(crate) fn open_file_in_notepad(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
}

fn open_snippets_file(path: &Path) {
    let _ = load_or_init_snippets(path);
    open_file_in_notepad(path);
}

fn open_native_settings() {
    if let Some(core) = GLOBAL_CORE.get() {
        settings_ui::open_settings_window(Arc::clone(core));
    }
}

/// 写入系统剪贴板文本（带内部抑制，供长文本/多行代码跨应用粘贴使用）
pub(crate) unsafe fn write_clipboard_text_raw(text: &str) -> bool {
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
    if OpenClipboard(null_mut()) == 0 {
        return false;
    }
    EmptyClipboard();
    let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
    CloseClipboard();
    ok
}

/// 计算当前前台应用的光标/鼠标锚点坐标（供 Alt+V 与工具菜单唤起输入板浮窗定位）
/// 严格过滤默认 (200,200)、过期跨窗口缓存以及 Chromium/Electron (0,0) 假 Caret，避免浮窗乱漂
pub(crate) fn current_panel_anchor_and_target(core: &ServiceCore) -> (i32, i32, isize) {
    unsafe {
        let fg = GetForegroundWindow();
        let target_hwnd = fg as isize;
        let fg_root = if !fg.is_null() {
            let r = GetAncestor(fg, GA_ROOT);
            if r.is_null() { fg } else { r }
        } else {
            null_mut()
        };
        let mut fg_rect: RECT = std::mem::zeroed();
        let has_fg_rect = !fg_root.is_null()
            && GetWindowRect(fg_root, &mut fg_rect) != 0
            && (fg_rect.right - fg_rect.left) >= 64
            && (fg_rect.bottom - fg_rect.top) >= 64;

        let valid_in_fg = |x: i32, y: i32| -> bool {
            if !has_fg_rect {
                return x != 0 || y != 0;
            }
            let in_bounds = x >= fg_rect.left - 12
                && x <= fg_rect.right + 12
                && y >= fg_rect.top - 12
                && y <= fg_rect.bottom + 12;
            // 排除 Chromium/Electron 常见的左上角死角假 Caret
            let is_top_left_corner = x <= fg_rect.left + 8 && y <= fg_rect.top + 8;
            in_bounds && !is_top_left_corner
        };

        // 1. 第一优先：TSF 刚上报的同窗口新鲜光标（12 秒内有效，且坐标确实落在当前前台窗口内）
        {
            let disp = core.display.lock().unwrap();
            let fresh = disp
                .caret_updated_at
                .map(|t| t.elapsed() <= std::time::Duration::from_secs(12))
                .unwrap_or(false);
            if fresh && (disp.caret.x != 0 || disp.caret.y != 0) {
                let same_window = if disp.caret_hwnd != 0 && !fg_root.is_null() {
                    let ch = disp.caret_hwnd as HWND;
                    let cr = GetAncestor(ch, GA_ROOT);
                    ch == fg_root || (!cr.is_null() && cr == fg_root)
                } else {
                    true
                };
                if same_window && valid_in_fg(disp.caret.x, disp.caret.y) {
                    let h = disp.caret.h.clamp(16, 40);
                    return (disp.caret.x, disp.caret.y + h + 6, target_hwnd);
                }
            }
        }

        // 2. 第二优先：原生 Win32 Caret（必须有合理高度且非客户区原点 (0,0) 假 Caret）
        if !fg.is_null() {
            let tid = GetWindowThreadProcessId(fg, null_mut());
            if tid != 0 {
                let mut gti: GUITHREADINFO = std::mem::zeroed();
                gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
                if GetGUIThreadInfo(tid, &mut gti) != 0 && !gti.hwndCaret.is_null() {
                    let caret_h = gti.rcCaret.bottom - gti.rcCaret.top;
                    let has_nonzero_pos = gti.rcCaret.left > 0 || gti.rcCaret.top > 0;
                    if (8..=96).contains(&caret_h) && has_nonzero_pos {
                        let mut pt = POINT {
                            x: gti.rcCaret.left,
                            y: gti.rcCaret.bottom,
                        };
                        if ClientToScreen(gti.hwndCaret, &mut pt) != 0 && valid_in_fg(pt.x, pt.y) {
                            return (pt.x, pt.y + 6, target_hwnd);
                        }
                    }
                }
            }
        }

        // 3. 兜底：鼠标当前实时位置（与 Windows 11 Win+V 在现代应用中的直觉一致）
        let mut pt = POINT { x: 400, y: 300 };
        GetCursorPos(&mut pt);
        (pt.x, pt.y + 14, target_hwnd)
    }
}

/// 符号与光标移动放进同一批，避免焦点回到面板后才收到方向键。
fn panel_text_inputs(text: &str, from_symbols: bool) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(text.len() * 2 + 2);
    let mut key = |vk, scan, flags| {
        for dw_flags in [flags, flags | KEYEVENTF_KEYUP] {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: dw_flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
    };
    for unit in text.encode_utf16() {
        key(0, unit, KEYEVENTF_UNICODE);
    }
    if from_symbols && tj_ipc::SYMBOL_PAIRS.contains(&text) {
        key(VK_LEFT, 0, KEYEVENTF_EXTENDEDKEY);
    }
    inputs
}

/// 跨应用 Win+V 级文本/图片注入引擎：
/// - 归还目标应用前台焦点
/// - 图片条目：写回原图 CF_DIB 到剪贴板并发送 Ctrl+V 原生粘贴
/// - 短文本 / Emoji / 颜文字 / 符号（无换行且 ≤ 48 UTF-16 单元）走 SendInput KEYEVENTF_UNICODE，零污染剪贴板
/// - 含换行或长文本走临时剪贴板 Ctrl+V 粘贴并自动还原原剪贴板
pub(crate) fn inject_text_to_target_window(
    target_hwnd: isize,
    text: String,
    keep_open: bool,
    center_symbols: bool,
    clip_images_dir: Option<PathBuf>,
) {
    if text.is_empty() {
        return;
    }
    thread::spawn(move || unsafe {
        if target_hwnd != 0 {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            SetForegroundWindow(target_hwnd as HWND);
            thread::sleep(std::time::Duration::from_millis(45));
        }

        if clip_image::is_image_entry(&text) {
            if let Some(dir) = clip_images_dir {
                SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);
                let wrote = clip_image::write_image_to_clipboard(&dir, &text);
                if wrote {
                    thread::sleep(std::time::Duration::from_millis(20));
                    let ctrl_v = [
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_CONTROL,
                                    wScan: 0,
                                    dwFlags: 0,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: b'V' as u16,
                                    wScan: 0,
                                    dwFlags: 0,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: b'V' as u16,
                                    wScan: 0,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_CONTROL,
                                    wScan: 0,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                    ];
                    SendInput(
                        ctrl_v.len() as u32,
                        ctrl_v.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                    thread::sleep(std::time::Duration::from_millis(120));
                }
                SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
            }
            if keep_open {
                thread::sleep(std::time::Duration::from_millis(20));
                settings_ui::refocus_input_panel();
            }
            return;
        }

        let has_newline = text.contains('\n') || text.contains('\r');
        if !has_newline && text.encode_utf16().take(49).count() <= 48 {
            let mut center = center_symbols && tj_ipc::SYMBOL_PAIRS.contains(&text.as_str());
            if center {
                // Ctrl+点击支持连续插入。等修饰键松开，避免把左移变成按词跳转或选区。
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                    GetAsyncKeyState, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
                };
                let held = || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter().any(|&vk| GetAsyncKeyState(vk as i32) < 0);
                for _ in 0..30 {
                    if !held() { break; }
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                if target_hwnd == 0 || GetForegroundWindow() as isize != target_hwnd {
                    return;
                }
                center = !held();
            }
            let inputs = panel_text_inputs(&text, center);
            if !inputs.is_empty() {
                SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                );
            }
            if keep_open {
                thread::sleep(std::time::Duration::from_millis(28));
                settings_ui::refocus_input_panel();
            }
            return;
        }

        // 长文本 / 多行代码：临时剪贴板 Ctrl+V 粘贴并静默恢复原剪贴板
        let prev_clip = read_clipboard_text();
        SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);
        let wrote = write_clipboard_text_raw(&text);
        if wrote {
            thread::sleep(std::time::Duration::from_millis(18));
            let ctrl_v = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_CONTROL,
                            wScan: 0,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: b'V' as u16,
                            wScan: 0,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: b'V' as u16,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_CONTROL,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
            ];
            SendInput(
                ctrl_v.len() as u32,
                ctrl_v.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            thread::sleep(std::time::Duration::from_millis(110));
            if let Some(old) = prev_clip {
                let _ = write_clipboard_text_raw(&old);
                thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
        if keep_open {
            thread::sleep(std::time::Duration::from_millis(20));
            settings_ui::refocus_input_panel();
        }
    });
}


#[derive(Default)]
struct TypingModels {
    lm_dir: PathBuf,
    wubi_dir: PathBuf,
    neural: Option<Arc<NeuralReranker>>,
    nnlm: Option<Arc<NnlmModel>>,
    loaded_table_scheme: Option<ShuangpinScheme>,
    wubi: Option<Arc<WubiBundle>>,
}

impl TypingModels {
    fn configure(&mut self, prefs: &UserPrefs) {
        let neural_disabled = !prefs.enable_neural_rerank
            || std::env::var("TJ_DISABLE_NEURAL").as_deref() == Ok("1");
        if neural_disabled {
            self.neural = None;
        } else if self.neural.is_none() {
            self.neural = NeuralReranker::try_open_from_data_dir(
                &self.lm_dir,
                NeuralReranker::recommended_threads(),
            )
            .map(Arc::new);
        }
        if neural_disabled || std::env::var("TJ_DISABLE_NNLM").as_deref() == Ok("1") {
            self.nnlm = None;
        } else if self.nnlm.is_none() {
            self.nnlm = NnlmModel::lazy_from_data_dir(&self.lm_dir, 2).map(Arc::new);
        }
        if !prefs.shuangpin.uses_table_bundle() {
            self.wubi = None;
            self.loaded_table_scheme = None;
        } else if self.loaded_table_scheme != Some(prefs.shuangpin) || self.wubi.is_none() {
            let tables = WubiBundle::load_scheme_from_dir(&self.wubi_dir, prefs.shuangpin);
            self.wubi = tables.has_any().then(|| Arc::new(tables));
            self.loaded_table_scheme = Some(prefs.shuangpin);
        }
    }

    fn attach(&self, session: &mut InputSession) {
        session.set_neural(self.neural.clone());
        session.set_nnlm(self.nnlm.clone());
        session.set_wubi(self.wubi.clone());
    }
}

pub(crate) struct ServiceCore {
    dict: Arc<TjDict>,
    lm: Arc<GramLm>,
    models: RwLock<TypingModels>,
    lm_name: String,
    lm_size_mb: f64,
    pub(crate) userdb: Arc<RwLock<UserDb>>,
    /// 个人词库脏版本号：热路径仅原子递增唤醒后台防抖线程落盘，彻底消除每次上屏同步 fsync 卡顿
    userdb_dirty_gen: AtomicU64,
    /// 记录最近一次同步给 UserDb 的 AppDomain，避免热路径每键抢 userdb.write() 排他锁
    last_userdb_domain: AtomicU8,
    /// 剪贴板后台抓取单槽触发通道（容量 1 自动合并），避免截图/PNG 编码阻塞候选窗 UI 主线程
    clip_tx: OnceLock<std::sync::mpsc::SyncSender<()>>,
    /// NNLM 慢路径异步重排队列（防抖 80ms、可取消、绝不阻塞按键线程）
    slow_reranker: OnceLock<SlowPathReranker>,
    learning: learning::Learning,
    prefs_path: PathBuf,
    app_modes_path: PathBuf,
    pub(crate) snippets_path: PathBuf,
    clipboard_pins_path: PathBuf,
    clipboard_meta_path: PathBuf,
    pub(crate) clipboard_images_dir: PathBuf,
    pub(crate) typing_stats: typing_stats::TypingStatsStore,
    fg_tracker: Mutex<ForegroundTracker>,
    traditional_mode: AtomicBool,
    auto_space: AtomicBool,
    auto_pair_punctuation: AtomicBool,
    app_aware_mode: AtomicBool,
    shared_chinese_mode: AtomicBool,
    game_mode_guard: AtomicBool,
    deferred_mode: AtomicBool,
    deferred_trigger_key: AtomicU8,
    page_size: AtomicUsize,
    prefs: RwLock<UserPrefs>,
    app_modes: Mutex<FxHashMap<String, bool>>,
    config: EngineConfig,
    clipboard_pins: Mutex<Vec<String>>,
    clipboard_history: Mutex<VecDeque<String>>,
    clipboard_meta: Mutex<ClipboardMeta>,
    snippets: Mutex<Vec<String>>,
    sessions: Mutex<FxHashMap<u64, SessionSlot>>,
    /// 记录每个输入会话绑定的合法客户端 PID，防止跨进程伪造 session_id 窃听或清空他人组词
    session_owners: Mutex<FxHashMap<u64, u32>>,
    display: Mutex<UiDisplayState>,
}

impl ServiceCore {
    #[inline]
    fn page_size(&self) -> usize {
        self.page_size.load(Ordering::Relaxed).clamp(5, 9)
    }

    pub(crate) fn snapshot_prefs(&self) -> UserPrefs {
        let mut p = self.prefs.read().unwrap().clone();
        p.traditional_mode = self.traditional_mode.load(Ordering::Relaxed);
        p.auto_space = self.auto_space.load(Ordering::Relaxed);
        p.auto_pair_punctuation = self.auto_pair_punctuation.load(Ordering::Relaxed);
        p.app_aware_mode = self.app_aware_mode.load(Ordering::Relaxed);
        p.game_mode_guard = self.game_mode_guard.load(Ordering::Relaxed);
        p.deferred_mode = self.deferred_mode.load(Ordering::Relaxed);
        p.deferred_trigger_key =
            DeferredTriggerKey::from_u8(self.deferred_trigger_key.load(Ordering::Relaxed));
        p.page_size = self.page_size();
        p
    }

    pub(crate) fn dict_total_entries(&self) -> u64 {
        self.dict.total_entries
    }

    pub(crate) fn lm_info(&self) -> (String, f64) {
        (self.lm_name.clone(), self.lm_size_mb)
    }

    pub(crate) fn neural_info(&self) -> (bool, String) {
        if let Some(ref rr) = self.models.read().unwrap().neural {
            let m = rr.meta();
            (true, format!("rerank-{}x{}", m.layers, m.width))
        } else {
            (false, "未加载".to_string())
        }
    }

    pub(crate) fn neural_telemetry(&self) -> Option<tj_lm::NeuralTelemetry> {
        self.models
            .read()
            .unwrap()
            .neural
            .as_ref()
            .map(|rr| rr.telemetry())
    }

    pub(crate) fn wubi_info(&self) -> (bool, bool) {
        let models = self.models.read().unwrap();
        if let Some(ref wb) = models.wubi {
            (wb.wubi86.is_some(), wb.wubi98.is_some())
        } else {
            // 设置页只检查是否已安装，查看状态不触发对整套码表的解析。
            (models.wubi_dir.join("wubi86.dict.yaml").is_file(),
             models.wubi_dir.join("wubi98.dict.yaml").is_file())
        }
    }

    pub(crate) fn snapshot_clipboard_pins(&self) -> Vec<String> {
        self.clipboard_pins.lock().unwrap().clone()
    }

    pub(crate) fn prefs_dir(&self) -> Option<PathBuf> {
        self.prefs_path.parent().map(Path::to_path_buf)
    }

    /// 设置试打、会话创建及热更新共用同一份引擎配置。
    /// 模糊音总开关关闭时仅禁用匹配，保留用户选中的子项。
    fn engine_config(&self, p: &UserPrefs) -> EngineConfig {
        let mut cfg = self.config.clone();
        cfg.traditional_mode = p.traditional_mode;
        cfg.auto_space_cjk_latin = p.auto_space;
        cfg.auto_pair_punctuation = p.auto_pair_punctuation;
        cfg.slash_to_dunhao = p.slash_to_dunhao;
        cfg.auto_number_punct = p.auto_number_punct;
        cfg.corner_quotes = p.corner_quotes;
        cfg.enable_en_gloss = p.enable_en_gloss;
        cfg.enable_emoji_hint = p.enable_emoji_hint;
        cfg.enable_kaomoji_hint = p.enable_kaomoji_hint;
        cfg.enable_datetime_shortcut = p.enable_datetime_shortcut;
        cfg.enable_offline_translate = p.enable_offline_translate;
        cfg.enable_v_mode = p.enable_v_mode;
        cfg.enable_u_mode = p.enable_u_mode;
        cfg.enable_smart_format = p.enable_smart_format;
        cfg.enable_mixed_english = p.enable_mixed_english;
        cfg.enable_backspace_revert = p.enable_backspace_revert;
        cfg.enable_auto_adapt = p.enable_auto_adapt;
        cfg.enable_neural_rerank = p.enable_neural_rerank;
        cfg.show_correction_pinyin = p.show_correction_pinyin;
        cfg.typo_level = p.typo_level;
        cfg.enable_smart_typo = p.typo_level != TypoLevel::Off;
        cfg.shuangpin = p.shuangpin;
        cfg.wubi_pinyin_mix = p.wubi_pinyin_mix;
        cfg.wubi_auto_commit_unique = p.wubi_auto_commit_unique;
        cfg.fuzzy = if p.fuzzy_enabled {
            p.fuzzy.clone()
        } else {
            FuzzyConfig::default()
        };
        cfg
    }

    pub(crate) fn preview_query(&self, raw: &str, p: &UserPrefs) -> Vec<tj_core::Candidate> {
        if raw.is_empty() {
            return Vec::new();
        }
        let cfg = self.engine_config(p);
        let mut sess = InputSession::new_shared(
            Arc::clone(&self.dict),
            Arc::clone(&self.lm),
            Arc::clone(&self.userdb),
            cfg,
        );
        self.models.read().unwrap().attach(&mut sess);
        sess.query_once(raw, "").into_iter().take(6).collect()
    }

    pub(crate) fn apply_prefs(&self, next: UserPrefs) {
        let _ = self.apply_prefs_checked(next);
    }

    fn apply_prefs_checked(&self, next: UserPrefs) -> std::io::Result<()> {
        try_save_prefs(&self.prefs_path, &next)?;
        self.learning.configure(next.enable_local_learning);
        // 先完成模型切换，避免持有会话锁时读取码表或初始化推理引擎。
        self.models.write().unwrap().configure(&next);
        self.traditional_mode
            .store(next.traditional_mode, Ordering::Relaxed);
        self.auto_space.store(next.auto_space, Ordering::Relaxed);
        self.auto_pair_punctuation
            .store(next.auto_pair_punctuation, Ordering::Relaxed);
        let mode_changed = self.app_aware_mode.swap(next.app_aware_mode, Ordering::Relaxed)
            != next.app_aware_mode;
        self.game_mode_guard
            .store(next.game_mode_guard, Ordering::Relaxed);
        self.deferred_mode
            .store(next.deferred_mode, Ordering::Relaxed);
        self.deferred_trigger_key
            .store(next.deferred_trigger_key.as_u8(), Ordering::Relaxed);
        self.page_size.store(next.page_size, Ordering::Relaxed);
        *self.prefs.write().unwrap() = next.clone();
        if let Some(vc) = VOICE_CTRL.get() {
            vc.sync_hook_from_prefs(&next);
            vc.sync_floating_bar_prefs(&next);
        }

        // 更新全部会话，但只有当前可见的窗口能重绘候选。
        let mut map = self.sessions.lock().unwrap();
        let models = self.models.read().unwrap();
        let config = self.engine_config(&next);
        let (active_id, visible_session) = {
            let display = self.display.lock().unwrap();
            (display.active_session_id, display.visible.then_some(display.active_session_id))
        };
        for (&id, slot) in map.iter_mut() {
            if mode_changed {
                self.restore_app_mode(slot, true);
                if id == active_id {
                    self.display.lock().unwrap().chinese_mode = slot.session.chinese_mode;
                }
            }
            if slot.learning_generation != self.learning.generation() {
                slot.learning_generation = 0;
                slot.session.set_local_ranker(None, 0);
            }
            models.attach(&mut slot.session);
            if slot.sync_engine_config(&config) && visible_session == Some(id) {
                self.sync_display(id, &slot.session.snapshot(), slot, None, None);
            }
        }
        drop(models);
        drop(map);
        let mut disp = self.display.lock().unwrap();
        disp.traditional_mode = next.traditional_mode;
        disp.auto_space = next.auto_space;
        disp.page_size = next.page_size;
        drop(disp);
        self.sync_toolbar_ui();
        notify_ui_refresh();
        Ok(())
    }

    fn persist_prefs(&self) {
        let p = self.snapshot_prefs();
        *self.prefs.write().unwrap() = p.clone();
        save_prefs(&self.prefs_path, &p);
    }

    fn remember_app_mode(&self, exe: Option<&str>, chinese: bool) {
        if !self.app_aware_mode.load(Ordering::Relaxed) {
            // 共用状态只在服务进程内保留，不覆盖各应用原有的选择。
            self.shared_chinese_mode.store(chinese, Ordering::Relaxed);
            return;
        }
        let Some(raw) = exe else {
            return;
        };
        let key = raw.trim().to_ascii_lowercase();
        if !should_remember_app_exe(&key) {
            return;
        }
        // 同一把锁串行写入，避免旧快照覆盖较新的手动切换。
        let mut modes = self.app_modes.lock().unwrap();
        if modes.get(&key).copied() == Some(chinese) {
            return;
        }
        if modes.len() >= 256 && !modes.contains_key(&key) {
            if let Some(evict) = modes.keys().next().cloned() {
                modes.remove(&evict);
            }
        }
        modes.insert(key, chinese);
        let _ = save_app_modes(&self.app_modes_path, &modes);
    }

    fn sync_app_aware_mode(&self, slot: &mut SessionSlot, session_id: u64) {
        // 桌面 TSF 会话的高位 PID 已在 authorize_request 中核对。异步 Shift 和失焦
        // 消息到达时前台可能已切到别的应用，不能借用该应用的身份读写偏好。
        let pid = (session_id >> 32) as u32;
        let exe = if pid == 0 {
            foreground_process_exe()
        } else {
            process_info(pid).map(|(_, exe)| exe)
        };
        if let Ok(mut tr) = self.fg_tracker.lock() {
            tr.poll_foreground();
        }
        if let Some(exe) = exe {
            self.sync_session_app(slot, exe);
        } else if !self.app_aware_mode.load(Ordering::Relaxed) {
            self.restore_app_mode(slot, false);
        }
    }

    #[inline]
    pub(crate) fn mark_userdb_dirty(&self) {
        self.userdb_dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn flush_userdb_now(&self) {
        if let Ok(udb) = self.userdb.read() {
            let _ = udb.save();
        }
    }

    fn sync_session_app(&self, slot: &mut SessionSlot, mut exe: String) {
        exe.make_ascii_lowercase();
        // 词库跨会话共享。仅当 AppDomain 真正变化时才获取 write 锁更新，热路径零写锁竞争。
        let domain = tj_core::AppDomain::from_process_name(&exe);
        slot.session.set_app_domain(domain);
        let dom_code = domain as u8;
        if self.last_userdb_domain.load(Ordering::Relaxed) != dom_code {
            if let Ok(mut udb) = self.userdb.write() {
                udb.set_active_domain(domain);
                self.last_userdb_domain.store(dom_code, Ordering::Relaxed);
            }
        }
        let same_exe = slot.app_exe.as_deref() == Some(exe.as_str());
        if !same_exe {
            slot.temporary_mode = false;
            slot.app_exe = Some(exe);
        }
        self.restore_app_mode(slot, !same_exe);
    }

    fn restore_app_mode(&self, slot: &mut SessionSlot, initialize: bool) {
        if slot.temporary_mode || slot.session.is_composing() {
            return;
        }
        if !self.app_aware_mode.load(Ordering::Relaxed) {
            slot.session.chinese_mode = self.shared_chinese_mode.load(Ordering::Relaxed);
            return;
        }
        let saved = slot.app_exe.as_ref()
            .and_then(|exe| self.app_modes.lock().unwrap().get(exe).copied());
        if initialize || saved.is_some() {
            slot.session.chinese_mode = saved.unwrap_or(true);
        }
    }

    fn cancel_slow_rerank(&self, session_id: u64) {
        if let Some(rr) = self.slow_reranker.get() {
            rr.cancel(session_id);
        }
    }

    /// 按键/上屏/选择后调度异步 NNLM 重排；只排队不推理，绝不阻塞按键线程。
    fn slow_eligible(slot: &SessionSlot) -> bool {
        slot.session.is_composing() && !slot.session.is_reselecting()
            && !slot.session.is_continuing() && slot.selected_index == 0
            && slot.view == PopupView::Compact && !slot.ui_less
            && slot.session.nnlm().is_some()
            && selection_log::allowed(true, slot.app_exe.as_deref())
    }

    fn schedule_slow_rerank(&self, session_id: u64, slot: &SessionSlot) {
        let Some(rr) = self.slow_reranker.get() else { return };
        if !Self::slow_eligible(slot) {
            rr.cancel(session_id);
            return;
        }
        let pool = slot.session.slow_candidates(self.page_size());
        if pool.is_empty() {
            rr.cancel(session_id);
            return;
        }
        rr.schedule(SlowRerankRequest {
            session_id,
            request_id: slot.input_rev,
            context: slot.session.effective_context(),
            candidates: pool.iter().map(|c| c.text.clone()).collect(),
        });
    }

    /// 不主动刷新候选窗，用户下次翻页时才会看到调整过的尾部。
    fn apply_slow_rerank_result(&self, res: SlowRerankResult) {
        if !RUNNING.load(Ordering::SeqCst) { return; }
        let mut map = self.sessions.lock().unwrap();
        let Some(slot) = map.get_mut(&res.session_id) else { return };
        if slot.input_rev == res.request_id && Self::slow_eligible(slot) {
            slot.session.apply_slow_neighbors(self.page_size(), &res.candidates, &res.scores);
        }
    }

    pub(crate) fn clipboard_merged_list(&self) -> Vec<(String, bool)> {
        let pins = self.clipboard_pins.lock().unwrap();
        let hist = self.clipboard_history.lock().unwrap();
        let mut out: Vec<(String, bool)> = Vec::with_capacity(pins.len() + hist.len());
        for p in pins.iter() {
            out.push((p.clone(), true));
        }
        for h in hist.iter() {
            if !pins.iter().any(|p| p == h) {
                out.push((h.clone(), false));
            }
        }
        out
    }

    fn clipboard_items_flat(&self) -> Vec<String> {
        self.clipboard_merged_list()
            .into_iter()
            .map(|(t, _)| t)
            .collect()
    }

    pub(crate) fn toggle_clipboard_pin(&self, text: &str) -> bool {
        let pinned_now = {
            let mut pins = self.clipboard_pins.lock().unwrap();
            if let Some(pos) = pins.iter().position(|p| p == text) {
                pins.remove(pos);
                save_clipboard_pins(&self.clipboard_pins_path, &pins);
                false
            } else {
                pins.insert(0, text.to_string());
                save_clipboard_pins(&self.clipboard_pins_path, &pins);
                true
            }
        };
        let snapshot = self.clipboard_items_flat();
        let mut disp = self.display.lock().unwrap();
        disp.clipboard_items = snapshot;
        let need_redraw = disp.visible && disp.view == PopupView::ClipboardPicker;
        drop(disp);
        if need_redraw {
            notify_ui_refresh();
        }
        pinned_now
    }

    pub(crate) fn delete_clipboard_entry(&self, text: &str) {
        {
            let mut pins = self.clipboard_pins.lock().unwrap();
            let before = pins.len();
            pins.retain(|p| p != text);
            if pins.len() != before {
                save_clipboard_pins(&self.clipboard_pins_path, &pins);
            }
        }
        {
            let mut hist = self.clipboard_history.lock().unwrap();
            hist.retain(|h| h != text);
        }
        let snapshot = self.clipboard_items_flat();
        clip_image::cleanup_unused_images(&self.clipboard_images_dir, &snapshot);
        let mut disp = self.display.lock().unwrap();
        disp.clipboard_items = snapshot;
        let need_redraw = disp.visible && disp.view == PopupView::ClipboardPicker;
        drop(disp);
        if need_redraw {
            notify_ui_refresh();
        }
    }

    pub(crate) fn clear_unpinned_clipboard(&self) -> usize {
        let cleared = {
            let mut hist = self.clipboard_history.lock().unwrap();
            let n = hist.len();
            hist.clear();
            n
        };
        let snapshot = self.clipboard_items_flat();
        clip_image::cleanup_unused_images(&self.clipboard_images_dir, &snapshot);
        let mut disp = self.display.lock().unwrap();
        disp.clipboard_items = snapshot;
        let need_redraw = disp.visible && disp.view == PopupView::ClipboardPicker;
        drop(disp);
        if need_redraw {
            notify_ui_refresh();
        }
        cleared
    }

    pub(crate) fn snapshot_clipboard_meta(&self) -> ClipboardMeta {
        self.clipboard_meta.lock().unwrap().clone()
    }

    pub(crate) fn add_clipboard_category(&self, name: &str) -> Vec<String> {
        let clean: String = name.trim().chars().take(12).collect();
        let mut meta = self.clipboard_meta.lock().unwrap();
        if !clean.is_empty()
            && !matches!(clean.as_str(), "全部" | "文本" | "图片" | "链接" | "代码")
            && !meta.categories.iter().any(|c| c == &clean)
            && meta.categories.len() < 24
        {
            meta.categories.push(clean);
            save_clipboard_meta(&self.clipboard_meta_path, &meta);
        }
        meta.categories.clone()
    }

    pub(crate) fn remove_clipboard_category(&self, name: &str) -> Vec<String> {
        let clean = name.trim();
        let mut meta = self.clipboard_meta.lock().unwrap();
        let before = meta.categories.len();
        meta.categories.retain(|c| c != clean);
        meta.item_categories.retain(|_, v| v != clean);
        if meta.categories.len() != before {
            save_clipboard_meta(&self.clipboard_meta_path, &meta);
        }
        meta.categories.clone()
    }

    pub(crate) fn set_clipboard_item_category(&self, text: &str, category: &str) {
        let cat = category.trim();
        let mut meta = self.clipboard_meta.lock().unwrap();
        if cat.is_empty() {
            meta.item_categories.remove(text);
        } else {
            let clean: String = cat.chars().take(12).collect();
            if !matches!(clean.as_str(), "全部" | "文本" | "图片" | "链接" | "代码")
                && !meta.categories.iter().any(|c| c == &clean)
                && meta.categories.len() < 24
            {
                meta.categories.push(clean.clone());
            }
            meta.item_categories.insert(text.to_string(), clean);
        }
        save_clipboard_meta(&self.clipboard_meta_path, &meta);
    }

    /// 原地编辑剪贴板历史文本（保持置顶状态、分类、来源应用与时间戳同步迁移）
    pub(crate) fn edit_clipboard_entry(&self, old_text: &str, new_text: &str) -> Result<String, String> {
        let trimmed = new_text.trim();
        if trimmed.is_empty() {
            return Err("内容不能为空".to_string());
        }
        if clip_image::parse_image_meta(old_text).is_some() {
            return Err("图片条目暂不支持文本编辑".to_string());
        }
        let updated = new_text.to_string();
        if updated == old_text {
            return Ok(updated);
        }
        {
            let mut pins = self.clipboard_pins.lock().unwrap();
            let mut changed = false;
            for p in pins.iter_mut() {
                if p == old_text {
                    *p = updated.clone();
                    changed = true;
                }
            }
            if changed {
                save_clipboard_pins(&self.clipboard_pins_path, &pins);
            }
        }
        {
            let mut hist = self.clipboard_history.lock().unwrap();
            let mut replaced = false;
            for h in hist.iter_mut() {
                if h == old_text {
                    *h = updated.clone();
                    replaced = true;
                }
            }
            if replaced {
                // 去重（保留编辑后最靠前的一条）
                let mut seen_once = false;
                hist.retain(|item| {
                    if item == &updated {
                        if seen_once {
                            return false;
                        }
                        seen_once = true;
                    }
                    true
                });
            }
        }
        {
            let mut meta = self.clipboard_meta.lock().unwrap();
            let mut dirty = false;
            if let Some(cat) = meta.item_categories.remove(old_text) {
                meta.item_categories.insert(updated.clone(), cat);
                dirty = true;
            }
            if let Some(src) = meta.item_sources.remove(old_text) {
                meta.item_sources.insert(updated.clone(), src);
                dirty = true;
            }
            if let Some(ts) = meta.item_timestamps.remove(old_text) {
                meta.item_timestamps.insert(updated.clone(), ts);
                dirty = true;
            }
            if dirty {
                save_clipboard_meta(&self.clipboard_meta_path, &meta);
            }
        }
        let snapshot = self.clipboard_items_flat();
        let mut disp = self.display.lock().unwrap();
        disp.clipboard_items = snapshot;
        Ok(updated)
    }

    fn resolve_clipboard_source_app(&self, is_image: bool, is_startup: bool) -> String {
        if is_startup {
            // 服务刚启动时首次读取系统已有剪贴板内容，绝不强行贴上当前前台窗口名
            return String::new();
        }
        // 先用 GetClipboardOwner() 获取真正写入剪贴板的进程（比 GetForegroundWindow 准确得多）
        let owner_info = unsafe { hwnd_process_info(GetClipboardOwner()) };
        let fg_info = foreground_process_info();

        if let Some((ref full, ref exe)) = owner_info {
            if !is_screenshot_tool_exe(exe) && !is_shell_or_self_exe(exe) {
                let name = friendly_app_name_with_path(exe, Some(full));
                if !name.is_empty() {
                    return name;
                }
            }
        }

        // 若写入者是截图工具或无 Owner（如 Win+Shift+S / 游戏内截屏 / 微信/QQ 截图），优先溯源被截图的真实应用/游戏
        if is_image {
            let owner_is_snip = owner_info
                .as_ref()
                .is_some_and(|(_, exe)| is_screenshot_tool_exe(exe));
            if let Ok(mut tr) = self.fg_tracker.lock() {
                tr.poll_foreground();
                // 1) 若当前前台本身就是游戏，直接返回该游戏名
                if let Some((ref full, ref exe)) = fg_info {
                    if !is_screenshot_tool_exe(exe)
                        && !is_shell_or_self_exe(exe)
                        && is_likely_game_exe(exe, Some(full))
                    {
                        return friendly_app_name_with_path(exe, Some(full));
                    }
                }
                // 2) 若近期（120 秒内）有活跃游戏进程，且此时刚发生截图/切出（无明确非截图 owner），精准溯源该游戏！
                if let Some((ref game_name, at)) = tr.last_game {
                    if at.elapsed().as_secs() <= 120 {
                        let fg_switched_recently = tr
                            .current_real
                            .as_ref()
                            .is_none_or(|c| c.3.elapsed().as_secs() <= 20);
                        if owner_is_snip || owner_info.is_none() || fg_switched_recently {
                            return game_name.clone();
                        }
                    }
                }
                // 3) 若前台正处于截图遮罩/系统壳，回溯紧邻的上一个真实应用
                let fg_is_tool_or_shell = fg_info
                    .as_ref()
                    .is_none_or(|(_, exe)| is_screenshot_tool_exe(exe) || is_shell_or_self_exe(exe));
                if fg_is_tool_or_shell {
                    if let Some((_, ref name, _, at)) = tr.current_real {
                        if at.elapsed().as_secs() <= 180 {
                            return name.clone();
                        }
                    }
                    if let Some((_, ref name, _, at)) = tr.prev_real {
                        if at.elapsed().as_secs() <= 180 {
                            return name.clone();
                        }
                    }
                    return "系统截图".to_string();
                }
            }
            if owner_is_snip {
                return "系统截图".to_string();
            }
        }

        if let Some((ref full, ref exe)) = fg_info {
            if !is_screenshot_tool_exe(exe) && !is_shell_or_self_exe(exe) {
                return friendly_app_name_with_path(exe, Some(full));
            }
        }
        if is_image {
            "系统截图".to_string()
        } else {
            String::new()
        }
    }

    fn capture_clipboard(&self) {
        self.capture_clipboard_with_startup(false);
    }

    fn clipboard_capture_enabled(&self) -> bool {
        self.prefs.read().unwrap().clipboard_history_enabled
    }

    fn capture_clipboard_with_startup(&self, is_startup: bool) {
        if !self.clipboard_capture_enabled() || SUPPRESS_CLIP_CAPTURE.load(Ordering::SeqCst) {
            return;
        }
        let (entry, is_image) = if let Some(text) = read_clipboard_text() {
            (text, false)
        } else if let Some(img_key) = clip_image::capture_clipboard_image(
            &self.clipboard_images_dir,
            || unsafe { clipboard_is_sensitive() },
        ) {
            (img_key, true)
        } else {
            return;
        };

        let mut is_new_top = true;
        let mut evicted_any = false;
        {
            let mut hist = self.clipboard_history.lock().unwrap();
            if hist.front().is_some_and(|top| top == &entry) {
                is_new_top = false;
            } else {
                hist.retain(|item| item != &entry);
                hist.push_front(entry.clone());
                while hist.len() > MAX_CLIPBOARD_HISTORY {
                    hist.pop_back();
                    evicted_any = true;
                }
            }
        }
        if !is_new_top {
            return;
        }
        // 记录本地来源应用名与捕获时间戳（纯本地存储，不上传；启动首读不覆盖来源）
        {
            let src_app = self.resolve_clipboard_source_app(is_image, is_startup);
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let mut meta = self.clipboard_meta.lock().unwrap();
            if !src_app.is_empty() && src_app != "Tj-settings" && src_app != "Tj-win-svc" {
                meta.item_sources.insert(entry.clone(), src_app);
            }
            if now_sec > 0 {
                meta.item_timestamps.insert(entry.clone(), now_sec);
            }
            // 控制元数据规模，清理已淘汰条目
            if meta.item_sources.len() > 160 || meta.item_timestamps.len() > 160 {
                let keep: FxHashSet<String> = self.clipboard_items_flat().into_iter().collect();
                meta.item_sources.retain(|k, _| keep.contains(k));
                meta.item_timestamps.retain(|k, _| keep.contains(k));
            }
            save_clipboard_meta(&self.clipboard_meta_path, &meta);
        }
        // 剪贴板仅保留在剪贴板历史中，绝不静默写入「个人智能记忆」，避免把复制的临时链接/他人信息混入个人常用项
        let snapshot = self.clipboard_items_flat();
        if evicted_any {
            clip_image::cleanup_unused_images(&self.clipboard_images_dir, &snapshot);
        }
        let mut disp = self.display.lock().unwrap();
        disp.clipboard_items = snapshot;
        let need_redraw = disp.visible && disp.view == PopupView::ClipboardPicker;
        drop(disp);
        if need_redraw {
            notify_ui_refresh();
        }
    }

    fn sync_snippet_triggers(&self, items: &[String]) {
        let pairs = build_snippet_triggers(&self.dict, items);
        let mut udb = self.userdb.write().unwrap();
        udb.set_snippet_triggers(pairs);
        let mut learned = false;
        for raw in items {
            if udb.import_snippet_text(&snippet_commit_text(raw)) {
                learned = true;
            }
        }
        if learned {
            self.mark_userdb_dirty();
        }
    }

    fn reload_snippets(&self) -> Vec<String> {
        let items = load_or_init_snippets(&self.snippets_path);
        *self.snippets.lock().unwrap() = items.clone();
        self.sync_snippet_triggers(&items);
        items
    }

    pub(crate) fn snapshot_snippets(&self) -> Vec<String> {
        self.snippets.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn get_or_create_session<'a>(
        &self,
        map: &'a mut FxHashMap<u64, SessionSlot>,
        session_id: u64,
    ) -> &'a mut SessionSlot {
        let p = self.snapshot_prefs();
        let cfg = self.engine_config(&p);
        let slot = map.entry(session_id).or_insert_with(|| {
            let mut session = InputSession::new_shared(
                Arc::clone(&self.dict),
                Arc::clone(&self.lm),
                Arc::clone(&self.userdb),
                cfg.clone(),
            );
            self.models.read().unwrap().attach(&mut session);
            SessionSlot {
                session,
                host_hwnd: 0,
                focus_hwnd: 0,
                app_exe: None,
                temporary_mode: false,
                view: PopupView::Compact,
                selected_index: 0,
                scroll_row: 0,
                tool_selected: 0,
                symbol_cat: 0,
                symbol_selected: 0,
                symbol_scroll_row: 0,
                list_selected: 0,
                list_scroll_row: 0,
                quick_menu_items: Vec::new(),
                ui_less: false,
                input_rev: 0,
                learning_generation: 0,
                pending_learning: None,
                voice_focus: Arc::new(()),
                pending_sync: Vec::new(),
            }
        });
        slot.sync_engine_config(&cfg);
        // 组词中连续按键时前景进程未变且已同步过，跳过内核 OpenProcess 系统调用以降低单键热路径延迟
        if !slot.session.is_composing() || slot.app_exe.is_none() {
            self.sync_app_aware_mode(slot, session_id);
        }
        slot
    }

    fn authorize_request(&self, req: &IpcRequest, client: Option<PipeClientIdentity>) -> bool {
        let Some(client) = client else {
            return true;
        };
        match req {
            IpcRequest::Ping => true,
            IpcRequest::SettingsRpc { .. } | IpcRequest::Shutdown => !client.is_sandboxed,
            IpcRequest::HandleSpecial {
                session_id: 0,
                action: SpecialAction::OpenSettings,
                ..
            } => !client.is_sandboxed,
            _ => {
                let Some(sid) = req.session_id() else {
                    return true;
                };
                if client.pid == 0 {
                    return false;
                }
                // TSF 客户端生成的 session_id 高 32 位为进程 PID，必须与管道对端真实 PID 一致
                let encoded_pid = (sid >> 32) as u32;
                if encoded_pid != 0 && encoded_pid != client.pid {
                    return false;
                }
                let mut owners = self.session_owners.lock().unwrap();
                match owners.get(&sid).copied() {
                    Some(owner_pid) => owner_pid == client.pid,
                    None => {
                        owners.insert(sid, client.pid);
                        true
                    }
                }
            }
        }
    }

    #[cfg(test)]
    fn handle_request(self: &Arc<Self>, req: IpcRequest) -> IpcResponse {
        self.handle_request_from_client(req, None)
    }

    fn handle_request_from_client(
        self: &Arc<Self>,
        req: IpcRequest,
        client: Option<PipeClientIdentity>,
    ) -> IpcResponse {
        if !self.authorize_request(&req, client) {
            return IpcResponse::default();
        }
        let req = match req {
            IpcRequest::HandleChar {
                session_id,
                ch,
                shift_held,
                caret,
                host_hwnd,
            } => IpcRequest::HandleCharFast {
                session_id,
                ch,
                shift_held,
                caret,
                host_hwnd,
                focus_hwnd: 0,
                context_before: None,
                ui_less_hint: None,
                learning_allowed: false,
            },
            other => other,
        };
        match req {
            IpcRequest::Ping => IpcResponse {
                kind: OutcomeKind::Pong,
                ..Default::default()
            },
            IpcRequest::Shutdown => {
                self.flush_userdb_now();
                RUNNING.store(false, Ordering::SeqCst);
                let hwnd = UI_HWND.load(Ordering::SeqCst) as HWND;
                if !hwnd.is_null() {
                    unsafe {
                        PostMessageW(hwnd, WM_APP_SHUTDOWN, 0, 0);
                    }
                }
                IpcResponse {
                    kind: OutcomeKind::Pong,
                    ..Default::default()
                }
            }
            IpcRequest::HandleChar { .. } => unreachable!(),
            IpcRequest::HandleCharFast {
                session_id,
                ch,
                shift_held,
                caret,
                host_hwnd,
                focus_hwnd,
                context_before,
                ui_less_hint,
                learning_allowed,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.update_input_target(host_hwnd, focus_hwnd);
                if !slot.session.is_composing() {
                    let generation = if ch.is_ascii_lowercase() && !shift_held && slot.session.chinese_mode {
                        self.learning.begin(learning_allowed, slot.app_exe.as_deref())
                    } else { None };
                    if let Some(generation) = generation {
                        slot.learning_generation = generation;
                        slot.session.set_local_ranker(self.learning.snapshot(generation), self.page_size());
                    } else {
                        slot.learning_generation = 0;
                        slot.session.set_local_ranker(None, 0);
                    }
                }
                if let Some(ref ctx) = context_before {
                    slot.session.set_context_before(ctx);
                }
                if let Some(ul) = ui_less_hint {
                    slot.ui_less = ul;
                }
                // 续词预览中继续拼音或输入标点，先原样恢复输入和高亮。
                if !matches!(ch, ' ' | '1'..='9') {
                    if let Some(index) = slot.session.cancel_continuation() {
                        slot.reset_all_ui();
                        slot.selected_index = index;
                    }
                }
                // 提交键始终引用已经展示的候选，不在按键前重新排序。
                slot.input_rev = slot.input_rev.wrapping_add(1);

                let snap_before = slot.session.snapshot();
                let is_vmode = !slot.session.config.shuangpin.is_shuangpin()
                    && !slot.session.config.shuangpin.is_shape_code()
                    && snap_before.raw_active_input.starts_with('v')
                    && (snap_before.raw_active_input.len() == 1
                        || snap_before
                            .raw_active_input
                            .as_bytes()
                            .get(1)
                            .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'(' | b'-' | b'.')));
                let psize = slot.page_size(self.page_size());
                let cur_prefs = self.snapshot_prefs();
                let literal_commit = slot.view.commits_literal_text();
                let raw_is_en_or_format = snap_before.raw_active_input.eq_ignore_ascii_case("www")
                    || snap_before.raw_active_input.bytes().any(|b| {
                        b.is_ascii_uppercase()
                            || b.is_ascii_digit()
                            || matches!(b, b'@' | b'.' | b':' | b'/')
                    })
                    || snap_before.candidates.first().is_some_and(|c| {
                        c.source == tj_core::CandidateSource::English
                            || (c.text.is_ascii()
                                && c.text.bytes().any(|b| b.is_ascii_alphabetic()))
                    });
                let has_multi_page = snap_before.candidates.len() > psize;
                let allow_comma_period_page =
                    cur_prefs.page_key_comma_period && !raw_is_en_or_format && has_multi_page;
                let is_page_next = (ch == '=' && cur_prefs.page_key_minus_eq)
                    || (ch == ']' && cur_prefs.page_key_brackets)
                    || (ch == '.' && allow_comma_period_page);
                let is_page_prev = (ch == '-' && cur_prefs.page_key_minus_eq)
                    || (ch == '[' && cur_prefs.page_key_brackets)
                    || (ch == ',' && allow_comma_period_page);

                let outcome = if slot.session.is_reselecting() {
                    let idx = match ch {
                        ' ' => slot.selected_index,
                        '1'..='9' if (ch as usize - '1' as usize) < psize =>
                            slot.selected_index / psize * psize + (ch as usize - '1' as usize),
                        _ => usize::MAX,
                    };
                    slot.session.select_candidate(idx)
                } else if slot.view == PopupView::ToolsMenu {
                    // 按 `v` 呼出 3×2 工具菜单后：若紧接着敲数字 `0..=9`（如 v12*3、v2026.12.6、v37.5c），
                    // 立即退出工具菜单并无缝进入 V 模式计算/日期/单位换算，绝不劫持吞数字或误切繁体！
                    // 方向键 + 空格/回车、鼠标点击均可选择工具项。
                    if ch == ' ' {
                        let idx = slot.tool_selected.min(TOOLS_MENU_COUNT - 1);
                        self.run_tool_in_slot(slot, idx)
                    } else {
                        slot.view = PopupView::Compact;
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.view == PopupView::SymbolPicker {
                    let cat = symbols::current_category(slot.symbol_cat);
                    let cols = cat.cols.max(1);
                    let total = cat.items.len();
                    if ch == ' ' {
                        let sym = cat
                            .items
                            .get(slot.symbol_selected)
                            .copied()
                            .unwrap_or("✓")
                            .to_string();
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        KeyOutcome::Commit(sym)
                    } else if ch == ']' {
                        slot.switch_symbol_cat(slot.symbol_cat + 1);
                        KeyOutcome::Consumed
                    } else if ch == '[' {
                        let ncat = symbols::SYMBOL_CATEGORIES.len();
                        slot.switch_symbol_cat((slot.symbol_cat + ncat - 1) % ncat);
                        KeyOutcome::Consumed
                    } else if ch == '=' {
                        let total_rows = total.div_ceil(cols);
                        let max_scroll = total_rows.saturating_sub(EXPANDED_VISIBLE_ROWS);
                        slot.symbol_scroll_row =
                            (slot.symbol_scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                        slot.symbol_selected =
                            (slot.symbol_scroll_row * cols).min(total.saturating_sub(1));
                        KeyOutcome::Consumed
                    } else if ch == '-' {
                        slot.symbol_scroll_row =
                            slot.symbol_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                        slot.symbol_selected =
                            (slot.symbol_scroll_row * cols).min(total.saturating_sub(1));
                        KeyOutcome::Consumed
                    } else if ('1'..='6').contains(&ch) {
                        let col = (ch as u8 - b'1') as usize;
                        if col < cols {
                            let active_row = slot.symbol_selected / cols;
                            let idx = active_row * cols + col;
                            if let Some(&sym) = cat.items.get(idx) {
                                slot.session.handle_escape();
                                slot.reset_all_ui();
                                KeyOutcome::Commit(sym.to_string())
                            } else {
                                KeyOutcome::Consumed
                            }
                        } else {
                            KeyOutcome::Consumed
                        }
                    } else {
                        slot.view = PopupView::Compact;
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.view == PopupView::ClipboardPicker {
                    let items: Vec<String> = self.clipboard_items_flat();
                    let total = items.len();
                    if ch == ' ' && total > 0 {
                        let chosen = items[slot.list_selected.min(total - 1)].clone();
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        KeyOutcome::Commit(chosen)
                    } else if ch == '=' {
                        if total > EXPANDED_VISIBLE_ROWS {
                            let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            slot.list_scroll_row =
                                (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                            slot.list_selected = slot.list_scroll_row.min(total - 1);
                        }
                        KeyOutcome::Consumed
                    } else if ch == '-' {
                        if total > 0 {
                            slot.list_scroll_row =
                                slot.list_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            slot.list_selected = slot.list_scroll_row.min(total - 1);
                        }
                        KeyOutcome::Consumed
                    } else if ('1'..='5').contains(&ch) && total > 0 {
                        let offset = (ch as u8 - b'1') as usize;
                        let idx = slot.list_scroll_row + offset;
                        if let Some(chosen) = items.get(idx).cloned() {
                            slot.session.handle_escape();
                            slot.reset_all_ui();
                            KeyOutcome::Commit(chosen)
                        } else {
                            KeyOutcome::Consumed
                        }
                    } else {
                        slot.view = PopupView::Compact;
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.view == PopupView::SnippetPicker {
                    let items = self.snippets.lock().unwrap().clone();
                    let total = items.len() + 1; // 末项固定为「编辑常用语」
                    if ch == ' ' {
                        let sel = slot.list_selected.min(total - 1);
                        if sel < items.len() {
                            let chosen = snippet_commit_text(&items[sel]);
                            slot.session.handle_escape();
                            slot.reset_all_ui();
                            KeyOutcome::Commit(chosen)
                        } else {
                            open_snippets_file(&self.snippets_path);
                            slot.view = PopupView::Compact;
                            KeyOutcome::Consumed
                        }
                    } else if ch == '=' {
                        if total > EXPANDED_VISIBLE_ROWS {
                            let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            slot.list_scroll_row =
                                (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                            slot.list_selected = slot.list_scroll_row.min(total - 1);
                        }
                        KeyOutcome::Consumed
                    } else if ch == '-' {
                        slot.list_scroll_row =
                            slot.list_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                        slot.list_selected = slot.list_scroll_row.min(total - 1);
                        KeyOutcome::Consumed
                    } else if ('1'..='5').contains(&ch) {
                        let offset = (ch as u8 - b'1') as usize;
                        let idx = slot.list_scroll_row + offset;
                        if idx < items.len() {
                            let chosen = snippet_commit_text(&items[idx]);
                            slot.session.handle_escape();
                            slot.reset_all_ui();
                            KeyOutcome::Commit(chosen)
                        } else if idx == items.len() {
                            open_snippets_file(&self.snippets_path);
                            slot.view = PopupView::Compact;
                            KeyOutcome::Consumed
                        } else {
                            KeyOutcome::Consumed
                        }
                    } else {
                        slot.view = PopupView::Compact;
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.view == PopupView::QuickMenu {
                    let items = slot.quick_menu_items.clone();
                    let total = items.len();
                    if ch == ' ' && total > 0 {
                        let chosen = items[slot.list_selected.min(total - 1)].clone();
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        KeyOutcome::Commit(chosen)
                    } else if ('1'..='9').contains(&ch) {
                        let idx = (ch as u8 - b'1') as usize;
                        if let Some(chosen) = items.get(idx).cloned() {
                            slot.session.handle_escape();
                            slot.reset_all_ui();
                            KeyOutcome::Commit(chosen)
                        } else {
                            KeyOutcome::Consumed
                        }
                    } else {
                        slot.view = PopupView::Compact;
                        slot.quick_menu_items.clear();
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.session.is_composing() && !is_vmode && ch == ' ' {
                    // 空格永远精准上屏当前高亮项（若为图标动作入口则原地展开二级菜单/内置面板）
                    let out = self.select_candidate_or_action(session_id, slot, slot.selected_index);
                    if slot.view == PopupView::Compact {
                        slot.reset_selection();
                    }
                    out
                } else if slot.session.is_composing()
                    && !is_vmode
                    && cur_prefs.quick_select_semicolon
                    && (ch == ';' || ch == '\'')
                    && !(ch == ';'
                        && slot.session.config.shuangpin == ShuangpinScheme::Microsoft
                        && snap_before.raw_active_input.len() % 2 == 1)
                {
                    // 分号 `;` 快速选当前页第 2 位，引号 `'` 快速选当前页第 3 位（微软双拼韵母位放行 `;`）
                    let eff_psize = if !cur_prefs.vertical_candidates && slot.view == PopupView::Compact {
                        let vis = self.display.lock().unwrap().compact_visible_count;
                        if vis > 0 && vis < psize { vis } else { psize }
                    } else {
                        psize
                    };
                    let cur_page = slot.selected_index / psize;
                    let offset = if ch == ';' { 1 } else { 2 };
                    let target = cur_page * psize + offset;
                    if offset < eff_psize && target < slot.session.candidates().len() {
                        let out = self.select_candidate_or_action(session_id, slot, target);
                        if slot.view == PopupView::Compact {
                            slot.reset_selection();
                        }
                        out
                    } else {
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.session.is_composing() && !is_vmode && is_page_next {
                    // 下翻页（支持 `=` / `]` / `.` 按设置勾选生效）：触底时动态流式加载下一批
                    if slot.view == PopupView::ExpandedList {
                        slot.maybe_load_more_for_scroll();
                        if cur_prefs.vertical_candidates {
                            let step = psize.clamp(5, 9) * VERT_EXPAND_COLS;
                            let total = slot.session.candidates().len();
                            let next_start = (slot.selected_index / step + 1) * step;
                            if next_start < total {
                                slot.selected_index = next_start;
                            }
                        } else {
                            let rows = build_expanded_rows(slot.session.candidates());
                            let max_scroll = rows.len().saturating_sub(EXPANDED_VISIBLE_ROWS);
                            if slot.scroll_row < max_scroll {
                                slot.scroll_row =
                                    (slot.scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                                if let Some(first_row) = rows.get(slot.scroll_row) {
                                    if let Some(&(ci, _, _)) = first_row.first() {
                                        slot.selected_index = ci;
                                    }
                                }
                            }
                        }
                        slot.maybe_load_more_for_scroll();
                    } else {
                        slot.maybe_load_more_for_compact(psize);
                        let eff_psize = if !cur_prefs.vertical_candidates {
                            let vis = self.display.lock().unwrap().compact_visible_count;
                            if vis > 0 && vis < psize { vis } else { psize }
                        } else {
                            psize
                        };
                        let total = slot.session.candidates().len();
                        let cur_start = slot.selected_index / psize * psize;
                        let next_start = if eff_psize < psize {
                            (cur_start + eff_psize).min(total.saturating_sub(1))
                        } else {
                            let pages = total.div_ceil(psize).max(1);
                            let cur_page = slot.selected_index / psize;
                            if cur_page + 1 < pages {
                                (cur_page + 1) * psize
                            } else {
                                slot.selected_index
                            }
                        };
                        if next_start > slot.selected_index && next_start < total {
                            slot.selected_index = next_start;
                        }
                        slot.maybe_load_more_for_compact(psize);
                    }
                    KeyOutcome::Consumed
                } else if slot.session.is_composing() && !is_vmode && is_page_prev {
                    // 上翻页（支持 `-` / `[` / `,` 按设置勾选生效）
                    if slot.view == PopupView::ExpandedList {
                        if cur_prefs.vertical_candidates {
                            let step = psize.clamp(5, 9) * VERT_EXPAND_COLS;
                            let cur_block = slot.selected_index / step;
                            if cur_block > 0 {
                                slot.selected_index = (cur_block - 1) * step;
                            }
                        } else {
                            let rows = build_expanded_rows(&snap_before.candidates);
                            slot.scroll_row = slot.scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            if let Some(first_row) = rows.get(slot.scroll_row) {
                                if let Some(&(ci, _, _)) = first_row.first() {
                                    slot.selected_index = ci;
                                }
                            }
                        }
                    } else {
                        let cur_page = slot.selected_index / psize;
                        if cur_page > 0 {
                            slot.selected_index = (cur_page - 1) * psize;
                        } else if slot.selected_index > 0 {
                            slot.selected_index = 0;
                        }
                    }
                    KeyOutcome::Consumed
                } else if slot.session.is_composing() && !is_vmode && (ch == '[' || ch == ']') {
                    // 以词定字（当未勾选 `[ ]` 翻页时生效）：`[` 选高亮词首字，`]` 选末字
                    if let Some(out) = slot
                        .session
                        .select_candidate_char(slot.selected_index, ch == '[')
                    {
                        slot.reset_selection();
                        out
                    } else {
                        slot.reset_selection();
                        slot.session.handle_char(ch, shift_held)
                    }
                } else if slot.session.is_composing()
                    && !is_vmode
                    && ch.is_ascii_digit()
                    && ch != '0'
                {
                    let digit = (ch as u8 - b'1') as usize;
                    if slot.view == PopupView::ExpandedList {
                        if cur_prefs.vertical_candidates {
                            // 竖版向右展开态：1..=psize 精准选中当前激活列的第 digit 项！
                            let v_rows = psize.clamp(5, 9);
                            let active_col = slot.selected_index / v_rows;
                            let target_idx = active_col * v_rows + digit;
                            if digit < v_rows && target_idx < snap_before.candidates.len() {
                                let out = self.select_candidate_or_action(session_id, slot, target_idx);
                                if slot.view == PopupView::Compact {
                                    slot.reset_selection();
                                }
                                out
                            } else {
                                KeyOutcome::Consumed
                            }
                        } else {
                            // 横版展开态下 1..6 精准选中当前带序号那一行的对应候选！
                            let rows = build_expanded_rows(&snap_before.candidates);
                            let (active_row, _) = find_row_col_of_cand(&rows, slot.selected_index);
                            if let Some(row_items) = rows.get(active_row) {
                                if let Some(&(target_idx, _, _)) = row_items.get(digit) {
                                    let out = self.select_candidate_or_action(session_id, slot, target_idx);
                                    if slot.view == PopupView::Compact {
                                        slot.reset_selection();
                                    }
                                    out
                                } else {
                                    KeyOutcome::Consumed
                                }
                            } else {
                                KeyOutcome::Consumed
                            }
                        }
                    } else {
                        // 横排紧凑模式优先遵循实际屏幕可见候选数，绝不盲选被宽度截断的不可见候选
                        let eff_psize = if !cur_prefs.vertical_candidates {
                            let vis = self.display.lock().unwrap().compact_visible_count;
                            if vis > 0 && vis < psize { vis } else { psize }
                        } else {
                            psize
                        };
                        let pick = if digit >= eff_psize && eff_psize < psize && digit < snap_before.candidates.len() {
                            CompactDigit::Ignore
                        } else {
                            compact_digit(slot.selected_index, psize, snap_before.candidates.len(), digit)
                        };
                        match pick {
                            CompactDigit::Pick(target_idx) => {
                                let out = self.select_candidate_or_action(session_id, slot, target_idx);
                                if slot.view == PopupView::Compact {
                                    slot.reset_selection();
                                }
                                out
                            }
                            CompactDigit::Append => slot.session.handle_char(ch, shift_held),
                            CompactDigit::Ignore => KeyOutcome::Consumed,
                        }
                    }
                } else if !slot.session.is_composing()
                    && slot.session.chinese_mode
                    && cur_prefs.enable_v_mode
                    && ch == 'v'
                    && !shift_held
                    && !slot.session.config.shuangpin.uses_table_bundle()
                    && !slot.session.config.shuangpin.is_shuangpin()
                {
                    // 单按 v 键：光标处保留 v 组合串并直接弹出 3×2 快捷工具菜单（参考微信输入法 v 键交互）
                    // 1..6 选择工具。默认高亮计算，空格确认后再输入完整算式。
                    let out = slot.session.handle_char('v', false);
                    slot.view = PopupView::ToolsMenu;
                    slot.tool_selected = 0;
                    out
                } else {
                    slot.view = PopupView::Compact;
                    slot.session.set_highlighted(slot.selected_index);
                    slot.reset_selection();
                    if snap_before.raw_active_input.is_empty() && ch.is_ascii_lowercase()
                        && !shift_held && slot.session.chinese_mode
                        && slot.session.config.enable_neural_rerank
                    {
                        if let Some(model) = self.models.read().unwrap().neural.as_ref() {
                            model.warm_after_idle();
                        }
                    }
                    slot.session.handle_char(ch, shift_held)
                };

                if matches!(outcome, KeyOutcome::Commit(_)) {
                    self.mark_userdb_dirty();
                    if slot.session.is_composing() {
                        // 五笔四码顶字上屏：前词已提交且第 5 键已开启新编码，保持候选窗显示并同步行内 preedit
                        slot.view = PopupView::Compact;
                        slot.reset_selection();
                        slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                        if slot.host_hwnd != 0 {
                            post_tsf_sync(slot.host_hwnd);
                        }
                    } else {
                        slot.reset_all_ui();
                    }
                } else if !slot.session.is_composing() && !slot.view.is_overlay_panel() {
                    slot.reset_all_ui();
                }
                let snap = slot.session.snapshot();
                slot.clamp_selection(&snap);
                let mut resp = self.attach_ui_less_candidates(build_response(&snap, outcome), &snap, slot);
                resp.literal_commit = literal_commit && resp.kind == OutcomeKind::Commit;
                self.sync_display(session_id, &snap, slot, caret, None);
                self.schedule_slow_rerank(session_id, slot);
                resp
            }
            IpcRequest::HandleSpecial {
                session_id,
                action,
                caret,
                host_hwnd,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let sync_trad_to_all: Option<bool> = match action {
                    SpecialAction::ToggleTraditional => {
                        let next = !self.traditional_mode.load(Ordering::Relaxed);
                        self.traditional_mode.store(next, Ordering::Relaxed);
                        self.persist_prefs();
                        for s in map.values_mut() {
                            s.session.set_traditional_mode(next);
                        }
                        Some(next)
                    }
                    SpecialAction::SetTraditional { traditional } => {
                        self.traditional_mode.store(traditional, Ordering::Relaxed);
                        self.persist_prefs();
                        for s in map.values_mut() {
                            s.session.set_traditional_mode(traditional);
                        }
                        Some(traditional)
                    }
                    _ => None,
                };
                let slot = self.get_or_create_session(&mut map, session_id);
                if let Some(t) = sync_trad_to_all {
                    slot.session.set_traditional_mode(t);
                }
                slot.input_rev = slot.input_rev.wrapping_add(1);
                slot.update_input_target(host_hwnd, 0);
                let snap_before = slot.session.snapshot();
                let toast: Option<ModeToastKind> = None;
                let literal_commit = slot.view.commits_literal_text();

                if slot.session.is_continuing() && !matches!(action,
                    SpecialAction::TabToggleExpand
                    | SpecialAction::ContinueHighlighted
                    | SpecialAction::GridPrevOrCollapse
                    | SpecialAction::Left
                    | SpecialAction::Right
                    | SpecialAction::Up | SpecialAction::Down | SpecialAction::PageUp
                    | SpecialAction::PageDown | SpecialAction::Enter | SpecialAction::Escape
                    | SpecialAction::Backspace)
                {
                    slot.session.cancel_continuation();
                    slot.reset_all_ui();
                }
                let mut reselect_expected = None;
                let outcome = match action {
                    SpecialAction::Reselect { deferred } => {
                        slot.reset_all_ui();
                        reselect_expected = slot.session.begin_reselect(deferred);
                        if reselect_expected.is_some() { KeyOutcome::Consumed } else { KeyOutcome::PassThrough }
                    }
                    SpecialAction::ConfirmReselect { written } => {
                        let old_id = slot.session.undo_id();
                        if !written {
                            slot.session.discard_reselect();
                        } else if slot.session.confirm_reselect() {
                            if let Some(undo) = slot.pending_learning.take().filter(|u| u.commit == old_id) {
                                undo.revoke();
                            }
                            self.mark_userdb_dirty();
                        }
                        KeyOutcome::Consumed
                    }
                    SpecialAction::Backspace => {
                        if let Some(index) = slot.session.cancel_continuation() {
                            slot.reset_all_ui();
                            slot.selected_index = index;
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::QuickMenu {
                            slot.view = PopupView::Compact;
                            slot.quick_menu_items.clear();
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::SymbolPicker {
                            slot.view = PopupView::Compact;
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::ToolsMenu {
                            slot.view = PopupView::Compact;
                            slot.reset_selection();
                            if snap_before.raw_active_input == "v" {
                                slot.session.handle_backspace()
                            } else {
                                KeyOutcome::Consumed
                            }
                        } else {
                            slot.reset_selection();
                            slot.session.handle_backspace()
                        }
                    }
                    SpecialAction::Enter => {
                        if slot.session.is_reselecting() || slot.session.is_continuing() {
                            slot.session.select_candidate(slot.selected_index)
                        } else if slot.view == PopupView::ToolsMenu {
                            let idx = slot.tool_selected.min(TOOLS_MENU_COUNT - 1);
                            self.run_tool_in_slot(slot, idx)
                        } else if slot.view == PopupView::SymbolPicker {
                            let cat = symbols::current_category(slot.symbol_cat);
                            let sym = cat
                                .items
                                .get(slot.symbol_selected)
                                .copied()
                                .unwrap_or("✓")
                                .to_string();
                            slot.session.handle_escape();
                            slot.reset_all_ui();
                            KeyOutcome::Commit(sym)
                        } else if slot.view == PopupView::ClipboardPicker {
                            let chosen = self.clipboard_items_flat().get(slot.list_selected).cloned();
                            if let Some(txt) = chosen {
                                slot.session.handle_escape();
                                slot.reset_all_ui();
                                KeyOutcome::Commit(txt)
                            } else {
                                slot.view = PopupView::Compact;
                                KeyOutcome::Consumed
                            }
                        } else if slot.view == PopupView::SnippetPicker {
                            let items = self.snippets.lock().unwrap().clone();
                            let sel = slot.list_selected.min(items.len());
                            if sel < items.len() {
                                let txt = snippet_commit_text(&items[sel]);
                                slot.session.handle_escape();
                                slot.reset_all_ui();
                                KeyOutcome::Commit(txt)
                            } else {
                                open_snippets_file(&self.snippets_path);
                                slot.view = PopupView::Compact;
                                KeyOutcome::Consumed
                            }
                        } else if slot.view == PopupView::QuickMenu {
                            let total = slot.quick_menu_items.len();
                            if total > 0 {
                                let txt = slot.quick_menu_items[slot.list_selected.min(total - 1)].clone();
                                slot.session.handle_escape();
                                slot.reset_all_ui();
                                KeyOutcome::Commit(txt)
                            } else {
                                slot.view = PopupView::Compact;
                                KeyOutcome::Consumed
                            }
                        } else {
                            slot.reset_all_ui();
                            slot.session.handle_enter()
                        }
                    }
                    SpecialAction::Escape => {
                        if slot.session.is_reselecting() {
                            slot.reset_all_ui();
                            slot.session.handle_escape()
                        } else if let Some(index) = slot.session.cancel_continuation() {
                            slot.reset_all_ui();
                            slot.selected_index = index;
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::ToolsMenu && snap_before.raw_active_input == "v" {
                            slot.reset_all_ui();
                            slot.session.handle_escape()
                        } else if slot.view != PopupView::Compact {
                            slot.view = PopupView::Compact;
                            KeyOutcome::Consumed
                        } else {
                            slot.reset_all_ui();
                            slot.session.handle_escape()
                        }
                    }
                    SpecialAction::FocusLost | SpecialAction::DocumentFocus { .. } => {
                        self.cancel_slow_rerank(session_id);
                        slot.learning_generation = 0;
                        slot.session.set_local_ranker(None, 0);
                        slot.reset_all_ui();
                        slot.ui_less = false;
                        slot.voice_focus = Arc::new(());
                        slot.pending_sync.clear();
                        slot.session.clear_deferred();
                        slot.session.reset_input_context();
                        let outcome = slot.session.handle_escape();
                        slot.session.release_idle_memory();
                        let focused = matches!(action, SpecialAction::DocumentFocus { .. });
                        if let SpecialAction::DocumentFocus { in_game } = action {
                            // 进入此分支时旧文档可能仍在组词，须在清理之后才能恢复记忆。
                            let reset = slot.temporary_mode
                                && !(in_game && self.game_mode_guard.load(Ordering::Relaxed));
                            if reset {
                                slot.temporary_mode = false;
                            }
                            self.restore_app_mode(slot, reset);
                        }
                        let snap = slot.session.snapshot();
                        // 旧窗口失焦通知可能晚于新窗口的首键，不能覆盖新窗口的候选。
                        if focused && (client.is_none() || session_is_foreground(session_id)) {
                            self.sync_display(session_id, &snap, slot, None, None);
                        } else if self.display.lock().unwrap().active_session_id == session_id {
                            popup_menu::hide_popup_menu();
                            self.sync_display(0, &snap, slot, None, None);
                        }
                        // TSF Deactivate 会销毁回调窗口并以 0 通知。保留旧版共享小编号。
                        if !focused && host_hwnd == 0 && session_id >> 32 != 0 {
                            map.remove(&session_id);
                            self.session_owners.lock().unwrap().remove(&session_id);
                        }
                        return build_response(&snap, outcome);
                    }
                    SpecialAction::Left => match slot.view {
                        PopupView::ToolsMenu => {
                            if slot.tool_selected > 0 {
                                slot.tool_selected -= 1;
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SymbolPicker => {
                            if slot.symbol_selected > 0 {
                                slot.symbol_selected -= 1;
                                slot.ensure_symbol_row_visible();
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ExpandedList if slot.session.is_composing() => {
                            if self.snapshot_prefs().vertical_candidates {
                                // 竖版向右展开态按 ←：向左切列；已在最左列则丝滑收起回单列竖排！
                                let v_rows = self.page_size().clamp(5, 9);
                                if slot.selected_index >= v_rows {
                                    slot.selected_index -= v_rows;
                                } else {
                                    slot.view = PopupView::Compact;
                                }
                            } else if slot.selected_index > 0 {
                                slot.selected_index -= 1;
                                let rows = build_expanded_rows(&snap_before.candidates);
                                slot.ensure_selected_row_visible(&rows);
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::Compact if slot.session.is_composing() => {
                            if self.snapshot_prefs().vertical_candidates {
                                // 竖向模式按 ←：向前翻一页
                                let psize = slot.page_size(self.page_size());
                                let cur_page = slot.selected_index / psize;
                                if cur_page > 0 {
                                    slot.selected_index = (cur_page - 1) * psize;
                                }
                            } else if slot.selected_index > 0 {
                                // 横向模式按 ←：向左滑动选中上一个候选
                                slot.selected_index -= 1;
                            }
                            KeyOutcome::Consumed
                        }
                        _ => slot.session.handle_left(),
                    },
                    SpecialAction::Right => match slot.view {
                        PopupView::ToolsMenu => {
                            if slot.tool_selected + 1 < TOOLS_MENU_COUNT {
                                slot.tool_selected += 1;
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SymbolPicker => {
                            let total = symbols::current_category(slot.symbol_cat).items.len();
                            if slot.symbol_selected + 1 < total {
                                slot.symbol_selected += 1;
                                slot.ensure_symbol_row_visible();
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ExpandedList if slot.session.is_composing() => {
                            slot.maybe_load_more_for_scroll();
                            if self.snapshot_prefs().vertical_candidates {
                                // 竖版向右展开态按 →：向右切到下一列同行（到底自动续拉）
                                let v_rows = self.page_size().clamp(5, 9);
                                let total = slot.session.candidates().len();
                                if total > 0 {
                                    let next_idx = (slot.selected_index + v_rows).min(total - 1);
                                    slot.selected_index = next_idx;
                                    slot.maybe_load_more_for_scroll();
                                }
                            } else if slot.selected_index + 1 < slot.session.candidates().len() {
                                slot.selected_index += 1;
                                let rows = build_expanded_rows(slot.session.candidates());
                                slot.ensure_selected_row_visible(&rows);
                                slot.maybe_load_more_for_scroll();
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::Compact if slot.session.is_composing() => {
                            let psize = slot.page_size(self.page_size());
                            slot.maybe_load_more_for_compact(psize);
                            if self.snapshot_prefs().vertical_candidates {
                                // 竖向模式按 →：向右平滑展开 4 列竖排（与横版按 ↓ 向下展开完全镜像对称！）
                                let _ = slot.enter_expanded_list();
                            } else if slot.selected_index + 1 < slot.session.candidates().len() {
                                // 横向模式按 →：向右滑动选中下一个候选
                                slot.selected_index += 1;
                                slot.maybe_load_more_for_compact(psize);
                            }
                            KeyOutcome::Consumed
                        }
                        _ => slot.session.handle_right(),
                    },
                    SpecialAction::Up => match slot.view {
                        PopupView::ToolsMenu => {
                            if slot.tool_selected >= 2 {
                                slot.tool_selected -= 2;
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SymbolPicker => {
                            let cols = symbols::current_category(slot.symbol_cat).cols.max(1);
                            if slot.symbol_selected >= cols {
                                slot.symbol_selected -= cols;
                                slot.ensure_symbol_row_visible();
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ClipboardPicker => {
                            let total = self.clipboard_items_flat().len();
                            if slot.list_selected > 0 {
                                slot.list_selected -= 1;
                                slot.ensure_list_row_visible(total);
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SnippetPicker => {
                            let total = self.snippets.lock().unwrap().len() + 1;
                            if slot.list_selected > 0 {
                                slot.list_selected -= 1;
                                slot.ensure_list_row_visible(total);
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::QuickMenu => {
                            let total = slot.quick_menu_items.len();
                            if total > 0 {
                                slot.list_selected = if slot.list_selected > 0 {
                                    slot.list_selected - 1
                                } else {
                                    total - 1
                                };
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ExpandedList => {
                            if !slot.session.is_composing() {
                                KeyOutcome::PassThrough
                            } else if self.snapshot_prefs().vertical_candidates {
                                // 竖版向右展开态按 ↑：列内上移
                                if slot.selected_index > 0 {
                                    slot.selected_index -= 1;
                                }
                                KeyOutcome::Consumed
                            } else {
                                let rows = build_expanded_rows(&snap_before.candidates);
                                let (r, col) = find_row_col_of_cand(&rows, slot.selected_index);
                                if r > 0 {
                                    slot.selected_index = pick_nearest_in_row(&rows[r - 1], col);
                                    slot.ensure_selected_row_visible(&rows);
                                } else {
                                    // 顶行再按 ↑ 丝滑收起回单行紧凑候选窗
                                    slot.view = PopupView::Compact;
                                }
                                KeyOutcome::Consumed
                            }
                        }
                        PopupView::Compact => {
                            if !slot.session.is_composing() {
                                KeyOutcome::PassThrough
                            } else if self.snapshot_prefs().vertical_candidates {
                                // 竖向模式按 ↑：向上逐行选中上一个候选
                                if slot.selected_index > 0 {
                                    slot.selected_index -= 1;
                                }
                                KeyOutcome::Consumed
                            } else {
                                // 横向单行态按 ↑：已在首页则稳稳停住；若处于后续页则向前翻回上一页
                                let psize = slot.page_size(self.page_size());
                                let cur_page = slot.selected_index / psize;
                                if cur_page > 0 {
                                    slot.selected_index = (cur_page - 1) * psize;
                                }
                                KeyOutcome::Consumed
                            }
                        }
                    },
                    SpecialAction::Down => match slot.view {
                        PopupView::ToolsMenu => {
                            if slot.tool_selected + 2 < TOOLS_MENU_COUNT {
                                slot.tool_selected += 2;
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SymbolPicker => {
                            let cat = symbols::current_category(slot.symbol_cat);
                            let cols = cat.cols.max(1);
                            if slot.symbol_selected + cols < cat.items.len() {
                                slot.symbol_selected += cols;
                                slot.ensure_symbol_row_visible();
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ClipboardPicker => {
                            let total = self.clipboard_items_flat().len();
                            if slot.list_selected + 1 < total {
                                slot.list_selected += 1;
                                slot.ensure_list_row_visible(total);
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::SnippetPicker => {
                            let total = self.snippets.lock().unwrap().len() + 1;
                            if slot.list_selected + 1 < total {
                                slot.list_selected += 1;
                                slot.ensure_list_row_visible(total);
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::QuickMenu => {
                            let total = slot.quick_menu_items.len();
                            if total > 0 {
                                slot.list_selected = (slot.list_selected + 1) % total;
                            }
                            KeyOutcome::Consumed
                        }
                        PopupView::ExpandedList => {
                            if !slot.session.is_composing() {
                                KeyOutcome::PassThrough
                            } else if self.snapshot_prefs().vertical_candidates {
                                // 竖版向右展开态按 ↓：列内下移（跨列/续拉自然衔接）
                                slot.maybe_load_more_for_scroll();
                                if slot.selected_index + 1 < slot.session.candidates().len() {
                                    slot.selected_index += 1;
                                    slot.maybe_load_more_for_scroll();
                                }
                                KeyOutcome::Consumed
                            } else {
                                slot.maybe_load_more_for_scroll();
                                let rows = build_expanded_rows(slot.session.candidates());
                                let (r, col) = find_row_col_of_cand(&rows, slot.selected_index);
                                if r + 1 < rows.len() {
                                    slot.selected_index = pick_nearest_in_row(&rows[r + 1], col);
                                    slot.ensure_selected_row_visible(&rows);
                                    slot.maybe_load_more_for_scroll();
                                }
                                KeyOutcome::Consumed
                            }
                        }
                        PopupView::Compact => {
                            if !slot.session.is_composing() {
                                KeyOutcome::PassThrough
                            } else if self.snapshot_prefs().vertical_candidates {
                                // 竖向模式按 ↓：向下逐行选中下一个候选（跨页自动衔接并动态续拉）
                                let psize = slot.page_size(self.page_size());
                                slot.maybe_load_more_for_compact(psize);
                                if slot.selected_index + 1 < slot.session.candidates().len() {
                                    slot.selected_index += 1;
                                    slot.maybe_load_more_for_compact(psize);
                                }
                                KeyOutcome::Consumed
                            } else {
                                // 横向单行态按 ↓ 轻快展开 5×6 列表
                                let _ = slot.enter_expanded_list();
                                KeyOutcome::Consumed
                            }
                        }
                    },
                    SpecialAction::ContinueHighlighted => {
                        if slot.session.is_composing()
                            && !slot.session.is_continuing()
                            && !slot.session.is_reselecting()
                            && !slot.view.is_overlay_panel()
                            && slot.session.begin_continuation(slot.selected_index)
                        {
                            slot.reset_all_ui();
                            slot.view = PopupView::Compact;
                            KeyOutcome::Consumed
                        } else {
                            KeyOutcome::PassThrough
                        }
                    }
                    SpecialAction::TabToggleExpand => {
                        if slot.view == PopupView::SymbolPicker {
                            // 符号面板中再按 Tab 顺次切换下一个分类（常用/Emoji/颜文字/标点/数学/序号/箭头/希腊）
                            slot.switch_symbol_cat(slot.symbol_cat + 1);
                            KeyOutcome::Consumed
                        } else if slot.session.is_continuing() || slot.session.is_reselecting()
                            || slot.view == PopupView::ExpandedList {
                            slot.cycle_panel(false);
                            KeyOutcome::Consumed
                        } else if slot.session.is_composing() && !slot.view.is_overlay_panel() {
                            // 首次 Tab 展开。没有可信续词时保持当前拼音和原候选。
                            if slot.session.begin_continuation(slot.selected_index) {
                                slot.reset_all_ui();
                                slot.view = PopupView::ExpandedList;
                            } else {
                                slot.enter_expanded_list();
                            }
                            KeyOutcome::Consumed
                        } else if slot.view.is_overlay_panel() {
                            slot.view = PopupView::SymbolPicker;
                            slot.switch_symbol_cat(0);
                            KeyOutcome::Consumed
                        } else {
                            KeyOutcome::PassThrough
                        }
                    }
                    SpecialAction::PageDown | SpecialAction::GridExpandOrNext => {
                        if slot.view == PopupView::SymbolPicker {
                            if matches!(action, SpecialAction::GridExpandOrNext) {
                                // 符号面板按 Tab 切换下一个分类（常用/Emoji/颜文字/标点/数学/序号/箭头/希腊）
                                slot.switch_symbol_cat(slot.symbol_cat + 1);
                            } else {
                                let cat = symbols::current_category(slot.symbol_cat);
                                let cols = cat.cols.max(1);
                                let total = cat.items.len();
                                let total_rows = total.div_ceil(cols);
                                let max_scroll = total_rows.saturating_sub(EXPANDED_VISIBLE_ROWS);
                                slot.symbol_scroll_row =
                                    (slot.symbol_scroll_row + EXPANDED_VISIBLE_ROWS)
                                        .min(max_scroll);
                                slot.symbol_selected =
                                    (slot.symbol_scroll_row * cols).min(total.saturating_sub(1));
                            }
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::ClipboardPicker {
                            let total = self.clipboard_items_flat().len();
                            if total > 0 {
                                let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                                slot.list_scroll_row =
                                    (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                                slot.list_selected = slot.list_scroll_row.min(total - 1);
                            }
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::SnippetPicker {
                            let total = self.snippets.lock().unwrap().len() + 1;
                            let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            slot.list_scroll_row =
                                (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                            slot.list_selected = slot.list_scroll_row.min(total - 1);
                            KeyOutcome::Consumed
                        } else if !slot.session.is_composing() {
                            KeyOutcome::PassThrough
                        } else if slot.view == PopupView::ExpandedList {
                            slot.maybe_load_more_for_scroll();
                            if self.snapshot_prefs().vertical_candidates {
                                let step = self.page_size().clamp(5, 9) * VERT_EXPAND_COLS;
                                let total = slot.session.candidates().len();
                                let next_start = (slot.selected_index / step + 1) * step;
                                if next_start < total {
                                    slot.selected_index = next_start;
                                }
                            } else {
                                let rows = build_expanded_rows(slot.session.candidates());
                                let max_scroll = rows.len().saturating_sub(EXPANDED_VISIBLE_ROWS);
                                slot.scroll_row =
                                    (slot.scroll_row + EXPANDED_VISIBLE_ROWS).min(max_scroll);
                                if let Some(first_row) = rows.get(slot.scroll_row) {
                                    if let Some(&(ci, _, _)) = first_row.first() {
                                        slot.selected_index = ci;
                                    }
                                }
                            }
                            slot.maybe_load_more_for_scroll();
                            KeyOutcome::Consumed
                        } else {
                            // 紧凑态按 PageDown 轻快展开 5×6 面板
                            let _ = slot.enter_expanded_list();
                            KeyOutcome::Consumed
                        }
                    }
                    SpecialAction::PageUp | SpecialAction::GridPrevOrCollapse => {
                        if action == SpecialAction::GridPrevOrCollapse && (slot.view == PopupView::ExpandedList
                            || slot.session.is_continuing() || slot.session.is_reselecting()) {
                            slot.cycle_panel(true);
                            KeyOutcome::Consumed
                        } else if action == SpecialAction::GridPrevOrCollapse && slot.session.is_composing()
                            && !slot.session.is_reselecting() && !slot.view.is_overlay_panel()
                        {
                            slot.view = PopupView::SymbolPicker;
                            slot.switch_symbol_cat(0);
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::SymbolPicker {
                            if matches!(action, SpecialAction::GridPrevOrCollapse) {
                                let ncat = symbols::SYMBOL_CATEGORIES.len();
                                slot.switch_symbol_cat((slot.symbol_cat + ncat - 1) % ncat);
                            } else {
                                let cat = symbols::current_category(slot.symbol_cat);
                                let cols = cat.cols.max(1);
                                let total = cat.items.len();
                                slot.symbol_scroll_row =
                                    slot.symbol_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                                slot.symbol_selected =
                                    (slot.symbol_scroll_row * cols).min(total.saturating_sub(1));
                            }
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::ClipboardPicker {
                            let total = self.clipboard_items_flat().len();
                            slot.list_scroll_row =
                                slot.list_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            if total > 0 {
                                slot.list_selected = slot.list_scroll_row.min(total - 1);
                            }
                            KeyOutcome::Consumed
                        } else if slot.view == PopupView::SnippetPicker {
                            let total = self.snippets.lock().unwrap().len() + 1;
                            slot.list_scroll_row =
                                slot.list_scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                            slot.list_selected = slot.list_scroll_row.min(total - 1);
                            KeyOutcome::Consumed
                        } else if !slot.session.is_composing() {
                            KeyOutcome::PassThrough
                        } else if slot.view == PopupView::ExpandedList {
                            if self.snapshot_prefs().vertical_candidates {
                                let step = self.page_size().clamp(5, 9) * VERT_EXPAND_COLS;
                                let cur_block = slot.selected_index / step;
                                if cur_block > 0 {
                                    slot.selected_index = (cur_block - 1) * step;
                                }
                            } else {
                                let rows = build_expanded_rows(&snap_before.candidates);
                                slot.scroll_row =
                                    slot.scroll_row.saturating_sub(EXPANDED_VISIBLE_ROWS);
                                if let Some(first_row) = rows.get(slot.scroll_row) {
                                    if let Some(&(ci, _, _)) = first_row.first() {
                                        slot.selected_index = ci;
                                    }
                                }
                            }
                            KeyOutcome::Consumed
                        } else {
                            let psize = slot.page_size(self.page_size());
                            let cur_page = slot.selected_index / psize;
                            if cur_page > 0 {
                                slot.selected_index = (cur_page - 1) * psize;
                            }
                            KeyOutcome::Consumed
                        }
                    }
                    SpecialAction::ShiftTap => {
                        let out = slot.session.handle_shift_tap();
                        slot.reset_all_ui();
                        slot.temporary_mode = false;
                        self.remember_app_mode(slot.app_exe.as_deref(), slot.session.chinese_mode);
                        out
                    }
                    SpecialAction::SetMode { chinese } => {
                        slot.session.chinese_mode = chinese;
                        slot.temporary_mode = true;
                        KeyOutcome::Consumed
                    }
                    SpecialAction::ChooseMode { chinese } => {
                        let out = if slot.session.chinese_mode != chinese {
                            slot.session.handle_shift_tap()
                        } else {
                            KeyOutcome::Consumed
                        };
                        slot.reset_all_ui();
                        slot.temporary_mode = false;
                        self.remember_app_mode(slot.app_exe.as_deref(), chinese);
                        out
                    }
                    SpecialAction::CapsLockChanged { caps_on } => {
                        self.display.lock().unwrap().caps_on = caps_on;
                        if caps_on && slot.session.is_composing() {
                            slot.reset_all_ui();
                            slot.session.handle_enter()
                        } else {
                            KeyOutcome::Consumed
                        }
                    }
                    SpecialAction::TogglePunct => {
                        slot.session.toggle_punctuation_mode();
                        KeyOutcome::Consumed
                    }
                    SpecialAction::ToggleTraditional | SpecialAction::SetTraditional { .. } => {
                        KeyOutcome::Consumed
                    }
                    SpecialAction::CursorLeft => slot.session.handle_left(),
                    SpecialAction::CursorRight => slot.session.handle_right(),
                    SpecialAction::CursorHome => slot.session.handle_home(),
                    SpecialAction::CursorEnd => slot.session.handle_end(),
                    SpecialAction::OpenSettings => {
                        open_native_settings();
                        KeyOutcome::Consumed
                    }
                    SpecialAction::OpenClipboard => {
                        self.capture_clipboard();
                        slot.view = PopupView::ClipboardPicker;
                        slot.list_selected = 0;
                        slot.list_scroll_row = 0;
                        KeyOutcome::Consumed
                    }
                    SpecialAction::OpenCustomPhrases => {
                        if let Some(cp) = self.userdb.read().unwrap().custom_phrases_path() {
                            open_file_in_notepad(&cp);
                        }
                        KeyOutcome::Consumed
                    }
                    SpecialAction::OpenSnippets => {
                        if let Some(core) = GLOBAL_CORE.get() {
                            settings_ui::open_settings_window_tab(Arc::clone(core), Some("snippets"));
                        }
                        KeyOutcome::Consumed
                    }
                    SpecialAction::OpenDict => {
                        if let Some(core) = GLOBAL_CORE.get() {
                            settings_ui::open_settings_window_tab(Arc::clone(core), Some("dict"));
                        }
                        KeyOutcome::Consumed
                    }
                    SpecialAction::ShowTrayMenu { x, y } => {
                        let target_sid = session_id;
                        let target_hh = if host_hwnd != 0 { host_hwnd } else { slot.host_hwnd };
                        self.open_tray_menu(
                            target_sid,
                            target_hh,
                            slot.session.chinese_mode,
                            slot.session.chinese_punctuation,
                            x,
                            y,
                            true,
                        );
                        KeyOutcome::Consumed
                    }
                    SpecialAction::RevertLastCommit => {
                        if let Some(undo) = slot.pending_learning.take() {
                            if undo.commit == slot.session.undo_id() {
                                undo.revoke();
                            }
                        }
                        if slot.session.revert_last_commit().is_some() {
                            self.mark_userdb_dirty();
                        }
                        KeyOutcome::PassThrough
                    }
                };

                if !slot.session.is_composing() && !slot.view.is_overlay_panel() {
                    slot.reset_all_ui();
                }
                let snap = slot.session.snapshot();
                slot.clamp_selection(&snap);
                let mut resp = self.attach_ui_less_candidates(build_response(&snap, outcome), &snap, slot);
                resp.literal_commit = literal_commit && resp.kind == OutcomeKind::Commit;
                if reselect_expected.is_some() { resp.replace_expected = reselect_expected; }
                let mode_event = matches!(action, SpecialAction::SetMode { .. }
                    | SpecialAction::ChooseMode { .. } | SpecialAction::ShiftTap
                    | SpecialAction::CapsLockChanged { .. });
                if !mode_event || client.is_none() || session_is_foreground(session_id) {
                    self.sync_display(session_id, &snap, slot, caret, toast);
                }
                self.schedule_slow_rerank(session_id, slot);
                resp
            }
            IpcRequest::SelectCandidate { session_id, index } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                let outcome = self.select_candidate_or_action(session_id, slot, index);
                if matches!(outcome, KeyOutcome::Commit(_))
                    || (!slot.session.is_composing() && !slot.view.is_overlay_panel())
                {
                    slot.reset_all_ui();
                    if matches!(outcome, KeyOutcome::Commit(_)) {
                        self.mark_userdb_dirty();
                    }
                } else if slot.view == PopupView::Compact {
                    slot.reset_selection();
                }
                let snap = slot.session.snapshot();
                slot.clamp_selection(&snap);
                let resp = self.attach_ui_less_candidates(build_response(&snap, outcome), &snap, slot);
                self.sync_display(session_id, &snap, slot, None, None);
                self.schedule_slow_rerank(session_id, slot);
                resp
            }
            IpcRequest::UpdateCaret {
                session_id,
                caret,
                host_hwnd,
            } => {
                if host_hwnd != 0 {
                    let mut map = self.sessions.lock().unwrap();
                    let slot = self.get_or_create_session(&mut map, session_id);
                    slot.update_input_target(host_hwnd, 0);
                }
                let mut disp = self.display.lock().unwrap();
                if disp.active_session_id == session_id {
                    disp.caret = caret;
                    disp.caret_confirmed = true;
                    disp.caret_updated_at = Some(std::time::Instant::now());
                    if host_hwnd != 0 {
                        disp.caret_hwnd = host_hwnd;
                    }
                    if disp.visible || disp.mode_toast.is_some() {
                        notify_ui_refresh();
                    }
                }
                IpcResponse {
                    kind: OutcomeKind::Consumed,
                    ..Default::default()
                }
            }
            IpcRequest::ContinueAfterCommit {
                session_id,
                text,
                typed_before,
                at_cursor,
                force_in_code,
                probe,
                caret,
                host_hwnd,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = if let Some(slot) = map.get_mut(&session_id) {
                    slot
                } else if at_cursor || typed_before.is_some() {
                    self.get_or_create_session(&mut map, session_id)
                } else {
                    return IpcResponse::default();
                };
                if slot.view != PopupView::Compact {
                    return IpcResponse::default();
                }
                let available = if at_cursor {
                    slot.session.continue_at_cursor(&text, force_in_code, probe)
                } else if let Some(before) = typed_before {
                    slot.session.continue_typed(&text, &before, probe)
                } else {
                    slot.session.continue_after_commit(&text, probe)
                };
                if !available {
                    return IpcResponse::default();
                }
                if probe {
                    return IpcResponse { kind: OutcomeKind::Consumed, ..Default::default() };
                }
                slot.input_rev = slot.input_rev.wrapping_add(1);
                slot.update_input_target(host_hwnd, 0);
                slot.reset_all_ui();
                slot.view = PopupView::Compact;
                let snap = slot.session.snapshot();
                let mut resp = self.attach_ui_less_candidates(
                    build_response(&snap, KeyOutcome::Consumed), &snap, slot);
                resp.replace_expected = Some(if at_cursor { String::new() } else { text });
                self.sync_display(session_id, &snap, slot, caret, None);
                resp
            }
            IpcRequest::SetContextBefore {
                session_id,
                context,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.session.set_context_before(&context);
                IpcResponse {
                    kind: OutcomeKind::Consumed,
                    ..Default::default()
                }
            }
            IpcRequest::PollPendingCommit { session_id } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                if !slot.pending_sync.is_empty() {
                    let item = slot.pending_sync.remove(0);
                    let snap = slot.session.snapshot();
                    return match item {
                        PendingAsyncSync::Candidate(text, expected) => IpcResponse {
                            replace_expected: expected,
                            ..build_response(&snap, KeyOutcome::Commit(text))
                        },
                        PendingAsyncSync::Commit(text) => IpcResponse {
                            literal_commit: true,
                            ..build_response(&snap, KeyOutcome::Commit(text))
                        },
                        PendingAsyncSync::RefreshPreedit => {
                            build_response(&snap, KeyOutcome::Consumed)
                        }
                    };
                }
                let snap = slot.session.snapshot();
                build_response(&snap, KeyOutcome::PassThrough)
            }
            IpcRequest::GetMode { session_id } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                // TSF 激活或重新获焦。清除本窗口的临时覆盖，包括没有历史记录的应用。
                if slot.temporary_mode && !slot.session.is_composing() {
                    slot.temporary_mode = false;
                    self.restore_app_mode(slot, true);
                }
                let snap = slot.session.snapshot();
                if client.is_some() && session_is_foreground(session_id) {
                    self.sync_display(session_id, &snap, slot, None, None);
                }
                build_response(&snap, KeyOutcome::Consumed)
            }
            IpcRequest::SetUiLess {
                session_id,
                ui_less,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.ui_less = ui_less;
                let snap = slot.session.snapshot();
                let resp = self.attach_ui_less_candidates(
                    build_response(&snap, KeyOutcome::Consumed),
                    &snap,
                    slot,
                );
                // 游戏结束自绘或放弃接管时，只允许当前会话恢复外置候选窗。
                if ui_less || self.display.lock().unwrap().active_session_id == session_id {
                    self.sync_display(session_id, &snap, slot, None, None);
                }
                resp
            }
            IpcRequest::SettingsRpc { action, payload } => {
                let rpc_json = settings_ui::handle_settings_rpc(self, &action, &payload);
                IpcResponse {
                    kind: OutcomeKind::Pong,
                    rpc_json: Some(rpc_json),
                    ..Default::default()
                }
            }
            IpcRequest::ObserveBarePrefix {
                session_id,
                prefix,
                commit_token,
                caret,
                host_hwnd,
            } => {
                if let Some(tok) = commit_token {
                    let mut udb = self.userdb.write().unwrap();
                    if udb.observe_personal_text(&tok) {
                        self.mark_userdb_dirty();
                    }
                }
                {
                    let mut map = self.sessions.lock().unwrap();
                    let slot = self.get_or_create_session(&mut map, session_id);
                    slot.update_input_target(host_hwnd, 0);
                }
                let trimmed = prefix.trim();
                let mut matched_hint: Option<PersonalHintToast> = None;
                let mut suffix_out: Option<String> = None;
                if trimmed.len() >= 3 {
                    let udb = self.userdb.read().unwrap();
                    if let Some(ent) = udb.lookup_personal_prefix(trimmed, 1).into_iter().next() {
                        let pref_chars = trimmed.chars().count();
                        let split_byte = ent
                            .value
                            .char_indices()
                            .nth(pref_chars)
                            .map(|(idx, _)| idx)
                            .unwrap_or(ent.value.len());
                        let suffix = ent.value[split_byte..].to_string();
                        if !suffix.is_empty() {
                            suffix_out = Some(suffix.clone());
                            matched_hint = Some(PersonalHintToast {
                                label: ent.kind.label().to_string(),
                                typed_prefix: ent.value[..split_byte].to_string(),
                                suffix,
                                full_value: ent.value.clone(),
                            });
                        }
                    }
                }
                let need_refresh = {
                    let mut disp = self.display.lock().unwrap();
                    if let Some(c) = caret {
                        if c.x != 0 || c.y != 0 {
                            disp.caret = c;
                            disp.caret_confirmed = true;
                            disp.caret_updated_at = Some(std::time::Instant::now());
                            if host_hwnd != 0 {
                                disp.caret_hwnd = host_hwnd;
                            }
                        }
                    }
                    if disp.visible {
                        let changed = disp.personal_hint.is_some();
                        disp.personal_hint = None;
                        changed
                    } else {
                        let changed = disp.personal_hint != matched_hint;
                        if matched_hint.is_some() {
                            disp.active_session_id = session_id;
                            disp.mode_toast = None;
                            disp.personal_hint_seq = disp.personal_hint_seq.wrapping_add(1);
                        }
                        disp.personal_hint = matched_hint;
                        changed
                    }
                };
                if need_refresh {
                    notify_ui_refresh();
                }
                IpcResponse {
                    kind: OutcomeKind::PassThrough,
                    personal_hint_suffix: suffix_out,
                    ..Default::default()
                }
            }
            IpcRequest::DeferredConvert {
                session_id,
                text,
                caret,
                host_hwnd,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.update_input_target(host_hwnd, 0);
                let res = slot.session.deferred_convert(&text);
                let snap = slot.session.snapshot();
                let mut resp = build_response(&snap, KeyOutcome::Consumed);
                let toast = res.as_ref().map(|r| {
                    let msg = if r.total > 1 {
                        format!("{}/{} 再按切词 · Esc 还原", r.index + 1, r.total)
                    } else {
                        "已转换 · Esc 还原".to_string()
                    };
                    ModeToastKind::DeferredHint(msg)
                });
                if let Some(r) = res {
                    resp.replace_expected = Some(r.expected);
                    resp.replace_with = Some(r.replacement);
                }
                self.sync_display(session_id, &snap, slot, caret, toast);
                resp
            }
            IpcRequest::DeferredCycle {
                session_id,
                caret,
                host_hwnd,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.update_input_target(host_hwnd, 0);
                let res = slot.session.deferred_cycle();
                let snap = slot.session.snapshot();
                let mut resp = build_response(&snap, KeyOutcome::Consumed);
                let toast = res.as_ref().map(|r| {
                    ModeToastKind::DeferredHint(format!(
                        "{}/{} 再按切词 · Esc 还原",
                        r.index + 1,
                        r.total
                    ))
                });
                if let Some(r) = res {
                    resp.replace_expected = Some(r.expected);
                    resp.replace_with = Some(r.replacement);
                }
                self.sync_display(session_id, &snap, slot, caret, toast);
                resp
            }
            IpcRequest::DeferredRevert {
                session_id,
                caret,
                host_hwnd,
            } => {
                let mut map = self.sessions.lock().unwrap();
                let slot = self.get_or_create_session(&mut map, session_id);
                slot.update_input_target(host_hwnd, 0);
                let res = slot.session.deferred_revert();
                let snap = slot.session.snapshot();
                let mut resp = build_response(&snap, KeyOutcome::Consumed);
                let toast = res
                    .as_ref()
                    .map(|_| ModeToastKind::DeferredHint("已还原原文".to_string()));
                if let Some(r) = res {
                    resp.replace_expected = Some(r.expected);
                    resp.replace_with = Some(r.replacement);
                }
                self.sync_display(session_id, &snap, slot, caret, toast);
                resp
            }
        }
    }

    /// 执行 3×2 功能面板里的 6 项快捷能力（键盘 1..6 与鼠标点击共享同一逻辑）
    /// 0: 计算 / 1: 剪贴板（输入板） / 2: 常用语 / 3: 简繁切换 / 4: 符号（输入板） / 5: 设置
    fn run_tool_in_slot(&self, slot: &mut SessionSlot, idx: usize) -> KeyOutcome {
        match idx {
            0 => {
                // 1 计算：切入 V 模式四则运算/人民币大写
                slot.session.handle_escape();
                slot.reset_all_ui();
                slot.session.handle_char('v', false);
                KeyOutcome::Consumed
            }
            1 => {
                // 2 剪贴板：清空当前 v 组合区并打开独立「输入板」浮窗（定位至剪贴板 Tab）
                self.capture_clipboard();
                slot.session.handle_escape();
                slot.reset_all_ui();
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_input_panel(Arc::clone(core), Some("clipboard"));
                }
                KeyOutcome::Consumed
            }
            2 => {
                // 3 常用语：实时重载 snippets.txt 并打开快捷列表
                let _ = self.reload_snippets();
                slot.view = PopupView::SnippetPicker;
                slot.list_selected = 0;
                slot.list_scroll_row = 0;
                KeyOutcome::Consumed
            }
            3 => {
                // 4 简繁切换
                let next = !self.traditional_mode.load(Ordering::Relaxed);
                self.traditional_mode.store(next, Ordering::Relaxed);
                self.persist_prefs();
                slot.session.set_traditional_mode(next);
                if slot.session.snapshot().raw_active_input == "v" {
                    slot.session.handle_escape();
                    slot.reset_all_ui();
                } else {
                    slot.view = PopupView::Compact;
                }
                KeyOutcome::Consumed
            }
            4 => {
                // 5 符号：清空当前 v 组合区并打开独立「输入板」浮窗（定位至符号 Tab）
                slot.session.handle_escape();
                slot.reset_all_ui();
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_input_panel(Arc::clone(core), Some("symbols"));
                }
                KeyOutcome::Consumed
            }
            5 => {
                // 6 设置：清空当前 v 组合区并打开独立设置中心
                slot.session.handle_escape();
                slot.reset_all_ui();
                open_native_settings();
                KeyOutcome::Consumed
            }
            _ => KeyOutcome::Consumed,
        }
    }

    /// 仅在 UI-less 模式（独占全屏/DX 自绘游戏）下把当前页候选列表打包给 TSF，常规场景零拷贝零分配
    fn attach_ui_less_candidates(
        &self,
        mut resp: IpcResponse,
        snap: &SessionSnapshot,
        slot: &SessionSlot,
    ) -> IpcResponse {
        if resp.kind == OutcomeKind::Commit {
            resp.replace_expected = slot.session.pending_reselect_original();
        }
        if !slot.ui_less || !resp.is_composing || snap.candidates.is_empty() {
            return resp;
        }
        let psize = slot.page_size(self.page_size());
        let total = snap.candidates.len();
        let sel = slot.selected_index.min(total.saturating_sub(1));
        let page_start = (sel / psize) * psize;
        let page_end = (page_start + psize).min(total);
        resp.candidates = snap.candidates[page_start..page_end]
            .iter()
            .map(|c| c.text.clone())
            .collect();
        resp.selected_index = sel.saturating_sub(page_start);
        resp.page_size = psize;
        resp
    }

    /// 统一选词入口：若目标候选是带 `\x01ACTION:` 标记的图标功能入口，则原地展开二级竖向菜单或对应内置面板
    fn select_candidate_or_action(&self, session_id: u64, slot: &mut SessionSlot, cand_idx: usize) -> KeyOutcome {
        slot.input_rev = slot.input_rev.wrapping_add(1);
        self.cancel_slow_rerank(session_id);
        let action = slot
            .session
            .candidates()
            .get(cand_idx)
            .and_then(|c| tj_filter::vmode::parse_action_tag(c.comment.as_deref()));
        if let Some(act) = action {
            if let Some(items) = tj_filter::vmode::build_quick_menu(act) {
                if !items.is_empty() {
                    slot.quick_menu_items = items;
                    slot.view = PopupView::QuickMenu;
                    slot.list_selected = 0;
                    slot.list_scroll_row = 0;
                    return KeyOutcome::Consumed;
                }
            }
            match act {
                tj_filter::vmode::QuickAction::PanelSymbols => {
                    slot.session.handle_escape();
                    slot.view = PopupView::SymbolPicker;
                    slot.switch_symbol_cat(0);
                    return KeyOutcome::Consumed;
                }
                tj_filter::vmode::QuickAction::PanelEmoji => {
                    slot.session.handle_escape();
                    slot.view = PopupView::SymbolPicker;
                    slot.switch_symbol_cat(1);
                    return KeyOutcome::Consumed;
                }
                tj_filter::vmode::QuickAction::PanelKaomoji => {
                    slot.session.handle_escape();
                    slot.view = PopupView::SymbolPicker;
                    slot.switch_symbol_cat(2);
                    return KeyOutcome::Consumed;
                }
                tj_filter::vmode::QuickAction::PanelClipboard => {
                    slot.session.handle_escape();
                    slot.view = PopupView::ClipboardPicker;
                    slot.list_selected = 0;
                    slot.list_scroll_row = 0;
                    return KeyOutcome::Consumed;
                }
                tj_filter::vmode::QuickAction::PanelSnippets => {
                    slot.session.handle_escape();
                    slot.view = PopupView::SnippetPicker;
                    slot.list_selected = 0;
                    slot.list_scroll_row = 0;
                    return KeyOutcome::Consumed;
                }
                _ => {}
            }
        }
        if slot.session.is_reselecting() || slot.session.is_continuing() {
            return slot.session.select_candidate(cand_idx);
        }
        let snap_pre = slot.session.snapshot();
        let ctx_tail = slot.session.context_before().to_string();
        let psize = slot.page_size(self.page_size());
        let learning = slot.learning_generation != 0 && slot.learning_generation == self.learning.generation();
        let same_target = learning && selection_log::allowed(true, slot.app_exe.as_deref())
            && foreground_process_exe().is_some_and(|exe| slot.app_exe.as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&exe)));
        let event = if same_target && cand_idx < psize && slot.selected_index < psize
            && snap_pre.confirmed_prefix.is_empty()
        {
            slot.session.selection_event(cand_idx)
        } else { None };
        let outcome = slot.session.select_candidate(cand_idx);
        if let KeyOutcome::Commit(ref committed) = outcome {
            let app_label = slot
                .app_exe
                .as_deref()
                .map(friendly_app_name)
                .filter(|s| !s.is_empty())
                .or_else(current_foreground_app_name);
            self.typing_stats
                .record_keyboard_commit(committed, Some(cand_idx), app_label.as_deref());
            if snap_pre.confirmed_prefix.is_empty() && !snap_pre.raw_active_input.is_empty() {
                record_local_usage_sample(
                    &snap_pre.raw_active_input,
                    committed,
                    &ctx_tail,
                    cand_idx / psize,
                    cand_idx,
                );
                if learning && event.is_none() {
                    self.learning.skipped_selection(slot.learning_generation, same_target);
                }
                slot.pending_learning = event.and_then(|e|
                    self.learning.record(slot.learning_generation, e, slot.session.undo_id()));
            }
        }
        outcome
    }

    fn sync_display(
        &self,
        session_id: u64,
        snap: &SessionSnapshot,
        slot: &SessionSlot,
        caret: Option<CaretRect>,
        toast: Option<ModeToastKind>,
    ) {
        let psize = slot.page_size(self.page_size());
        let trad = self.traditional_mode.load(Ordering::Relaxed);
        let auto_sp = self.auto_space.load(Ordering::Relaxed);
        let clip_items: Vec<String> = if slot.view == PopupView::ClipboardPicker {
            self.clipboard_items_flat()
        } else {
            Vec::new()
        };
        let snip_items: Vec<String> = if slot.view == PopupView::SnippetPicker {
            self.snippets
                .lock()
                .unwrap()
                .iter()
                .map(|raw| parse_snippet_line(raw).1)
                .collect()
        } else {
            Vec::new()
        };
        let mut disp = self.display.lock().unwrap();
        let session_switched = disp.active_session_id != session_id;
        let toolbar_changed = session_switched || disp.chinese_mode != snap.chinese_mode;
        // 若宿主游戏处于 TSF UI-less 模式，彻底抑制外置候选窗与模式提示，避免打断独占全屏！
        let show = !slot.ui_less
            && (slot.view.is_overlay_panel()
                || (!snap.preedit_display.is_empty() && !snap.candidates.is_empty()));
        let newly_visible = show && !disp.visible;
        disp.active_session_id = session_id;
        disp.chinese_mode = snap.chinese_mode;
        disp.chinese_punctuation = snap.chinese_punctuation;
        disp.traditional_mode = trad;
        disp.auto_space = auto_sp;
        if session_switched || disp.page_size != psize || disp.view != slot.view
            || disp.snapshot.as_ref().map(|last| &last.raw_active_input) != Some(&snap.raw_active_input)
        {
            // 新输入在下一帧绘制前不能沿用上一次的横排宽度。
            disp.compact_visible_count = psize;
        }
        disp.page_size = psize;
        if session_switched || !show || newly_visible {
            disp.caret_confirmed = false;
        }
        if let Some(c) = caret {
            // 仅在尚未收到精确 UpdateCaret 校准（或跨行变化）时采纳按键前预查坐标，
            // 防止滞后旧坐标把已精确校准的预编辑起点拉偏！
            if !disp.caret_confirmed || (c.y - disp.caret.y).abs() > 14 {
                disp.caret = c;
            }
            if c.x != 0 || c.y != 0 {
                disp.caret_updated_at = Some(std::time::Instant::now());
                if slot.host_hwnd != 0 {
                    disp.caret_hwnd = slot.host_hwnd;
                }
            }
        }
        disp.visible = show;
        voice::hook::set_suppress_active(show && slot.session.is_composing());
        disp.view = slot.view;
        disp.selected_index = slot.selected_index;
        disp.scroll_row = slot.scroll_row;
        disp.tool_selected = slot.tool_selected;
        disp.symbol_cat = slot.symbol_cat;
        disp.symbol_selected = slot.symbol_selected;
        disp.symbol_scroll_row = slot.symbol_scroll_row;
        disp.list_selected = slot.list_selected;
        disp.list_scroll_row = slot.list_scroll_row;
        if slot.view == PopupView::ClipboardPicker {
            disp.clipboard_items = clip_items;
        }
        if slot.view == PopupView::SnippetPicker {
            disp.snippet_items = snip_items;
        }
        if slot.view == PopupView::QuickMenu {
            disp.quick_menu_items = slot.quick_menu_items.clone();
        }
        disp.hover_idx = None;
        // 直通拼音仍留在宿主中，候选窗需展示将要写入的中文。
        disp.show_converted_base = show && slot.session.is_typed_continuation();
        disp.snapshot = if show { Some(snap.clone()) } else { None };
        if show || slot.ui_less {
            disp.mode_toast = None;
            disp.personal_hint = None;
        } else if let Some(t) = toast {
            disp.personal_hint = None;
            disp.mode_toast = Some(t);
            disp.toast_seq = disp.toast_seq.wrapping_add(1);
        }
        drop(disp);
        // Toolbar settings and voice activity have their own notifications.
        // A new syllable alone needs neither a theme lookup nor a toolbar paint.
        if toolbar_changed {
            self.sync_toolbar_ui();
        }
        notify_ui_refresh();
    }

    fn on_ui_wheel(&self, delta: i16) {
        let sid = { self.display.lock().unwrap().active_session_id };
        if sid == 0 {
            return;
        }
        let mut map = self.sessions.lock().unwrap();
        let Some(slot) = map.get_mut(&sid) else {
            return;
        };
        let mut need_refresh_snap = false;
        match slot.view {
            PopupView::SymbolPicker => {
                let cat = symbols::current_category(slot.symbol_cat);
                let cols = cat.cols.max(1);
                let total = cat.items.len();
                let total_rows = total.div_ceil(cols);
                let max_scroll = total_rows.saturating_sub(EXPANDED_VISIBLE_ROWS);
                if delta < 0 && slot.symbol_scroll_row < max_scroll {
                    slot.symbol_scroll_row += 1;
                } else if delta > 0 && slot.symbol_scroll_row > 0 {
                    slot.symbol_scroll_row -= 1;
                }
                let cur_row = slot.symbol_selected / cols;
                let cur_col = slot.symbol_selected % cols;
                if cur_row < slot.symbol_scroll_row {
                    slot.symbol_selected =
                        (slot.symbol_scroll_row * cols + cur_col).min(total.saturating_sub(1));
                } else if cur_row >= slot.symbol_scroll_row + EXPANDED_VISIBLE_ROWS {
                    let nr = slot.symbol_scroll_row + EXPANDED_VISIBLE_ROWS - 1;
                    slot.symbol_selected =
                        (nr * cols + cur_col).min(total.saturating_sub(1));
                }
            }
            PopupView::ExpandedList => {
                if !slot.session.is_composing() || slot.session.candidates().is_empty() {
                    return;
                }
                if delta < 0 && slot.maybe_load_more_for_scroll() {
                    need_refresh_snap = true;
                }
                if self.snapshot_prefs().vertical_candidates {
                    // 竖版向右展开态：滚轮在多列屏之间平滑前后翻页
                    let v_rows = self.page_size().clamp(5, 9);
                    let page_cap = v_rows * VERT_EXPAND_COLS;
                    let total = slot.session.candidates().len();
                    let cur_block = slot.selected_index / page_cap;
                    if delta < 0 {
                        let next_start = (cur_block + 1) * page_cap;
                        if next_start < total {
                            slot.selected_index = next_start;
                        }
                    } else if cur_block > 0 {
                        slot.selected_index = (cur_block - 1) * page_cap;
                    }
                } else {
                    let rows = build_expanded_rows(slot.session.candidates());
                    let max_scroll = rows.len().saturating_sub(EXPANDED_VISIBLE_ROWS);
                    if delta < 0 && slot.scroll_row < max_scroll {
                        slot.scroll_row += 1;
                    } else if delta > 0 && slot.scroll_row > 0 {
                        slot.scroll_row -= 1;
                    }
                    let (cur_row, cur_col) = find_row_col_of_cand(&rows, slot.selected_index);
                    if cur_row < slot.scroll_row {
                        if let Some(row) = rows.get(slot.scroll_row) {
                            slot.selected_index = pick_nearest_in_row(row, cur_col);
                        }
                    } else if cur_row >= slot.scroll_row + EXPANDED_VISIBLE_ROWS {
                        let nr = slot.scroll_row + EXPANDED_VISIBLE_ROWS - 1;
                        if let Some(row) = rows.get(nr) {
                            slot.selected_index = pick_nearest_in_row(row, cur_col);
                        }
                    }
                }
                if delta < 0 && slot.maybe_load_more_for_scroll() {
                    need_refresh_snap = true;
                }
            }
            PopupView::Compact => {
                if !slot.session.is_composing() || slot.session.candidates().is_empty() {
                    return;
                }
                // 微信输入法经典手感：在紧凑单行往下滚轮，轻快展开 5×6 列表，后续往下滑动态续拉！
                if delta < 0 {
                    let loaded = slot.enter_expanded_list();
                    need_refresh_snap = loaded;
                } else {
                    let psize = slot.page_size(self.page_size());
                    let cur_page = slot.selected_index / psize;
                    if cur_page > 0 {
                        slot.selected_index = (cur_page - 1) * psize;
                    }
                }
            }
            PopupView::ClipboardPicker => {
                let total = self.clipboard_items_flat().len();
                let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                if delta < 0 && slot.list_scroll_row < max_scroll {
                    slot.list_scroll_row += 1;
                } else if delta > 0 && slot.list_scroll_row > 0 {
                    slot.list_scroll_row -= 1;
                }
                if total > 0 {
                    if slot.list_selected < slot.list_scroll_row {
                        slot.list_selected = slot.list_scroll_row;
                    } else if slot.list_selected >= slot.list_scroll_row + EXPANDED_VISIBLE_ROWS {
                        slot.list_selected =
                            (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS - 1).min(total - 1);
                    }
                }
            }
            PopupView::SnippetPicker => {
                let total = self.snippets.lock().unwrap().len() + 1;
                let max_scroll = total.saturating_sub(EXPANDED_VISIBLE_ROWS);
                if delta < 0 && slot.list_scroll_row < max_scroll {
                    slot.list_scroll_row += 1;
                } else if delta > 0 && slot.list_scroll_row > 0 {
                    slot.list_scroll_row -= 1;
                }
                if slot.list_selected < slot.list_scroll_row {
                    slot.list_selected = slot.list_scroll_row;
                } else if slot.list_selected >= slot.list_scroll_row + EXPANDED_VISIBLE_ROWS {
                    slot.list_selected =
                        (slot.list_scroll_row + EXPANDED_VISIBLE_ROWS - 1).min(total - 1);
                }
            }
            PopupView::QuickMenu => {
                let total = slot.quick_menu_items.len();
                if total > 0 {
                    if delta < 0 && slot.list_selected + 1 < total {
                        slot.list_selected += 1;
                    } else if delta > 0 && slot.list_selected > 0 {
                        slot.list_selected -= 1;
                    }
                }
            }
            PopupView::ToolsMenu => return,
        }
        if need_refresh_snap {
            let snap = slot.session.snapshot();
            self.sync_display(sid, &snap, slot, None, None);
        } else {
            let mut disp = self.display.lock().unwrap();
            disp.view = slot.view;
            disp.selected_index = slot.selected_index;
            disp.scroll_row = slot.scroll_row;
            disp.symbol_selected = slot.symbol_selected;
            disp.symbol_scroll_row = slot.symbol_scroll_row;
            disp.list_selected = slot.list_selected;
            disp.list_scroll_row = slot.list_scroll_row;
            disp.hover_idx = None;
            drop(disp);
            notify_ui_refresh();
        }
    }

    fn on_ui_click_target(&self, target: HitTarget) {
        let sid = { self.display.lock().unwrap().active_session_id };
        if sid == 0 {
            return;
        }
        let mut notify_host_hwnd = 0usize;
        {
            let mut map = self.sessions.lock().unwrap();
            let Some(slot) = map.get_mut(&sid) else {
                return;
            };
            match target {
                HitTarget::Candidate { cand_index, .. } => {
                    let outcome = self.select_candidate_or_action(sid, slot, cand_index);
                    match outcome {
                        KeyOutcome::Commit(text) => {
                            slot.pending_sync.push(PendingAsyncSync::Candidate(text, slot.session.pending_reselect_original()));
                            slot.reset_all_ui();
                            self.mark_userdb_dirty();
                        }
                        KeyOutcome::Consumed => {
                            slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                            if slot.view == PopupView::Compact {
                                slot.reset_selection();
                            }
                        }
                        KeyOutcome::PassThrough => {}
                    }
                    notify_host_hwnd = slot.host_hwnd;
                }
                HitTarget::ActionToggleExpand => {
                    if slot.view == PopupView::ExpandedList {
                        slot.view = PopupView::Compact;
                    } else {
                        let _ = slot.enter_expanded_list();
                    }
                }
                HitTarget::ActionOpenTools => {
                    if slot.view == PopupView::ToolsMenu {
                        slot.view = PopupView::Compact;
                    } else {
                        slot.view = PopupView::ToolsMenu;
                        slot.tool_selected = 0;
                    }
                }
                HitTarget::ActionPagePrev => {
                    let psize = slot.page_size(self.page_size());
                    let step = if slot.view == PopupView::ExpandedList
                        && self.snapshot_prefs().vertical_candidates
                    {
                        psize * VERT_EXPAND_COLS
                    } else {
                        psize
                    };
                    let cur_page = slot.selected_index / step;
                    if cur_page > 0 {
                        slot.selected_index = (cur_page - 1) * step;
                    }
                }
                HitTarget::ActionPageNext => {
                    let psize = slot.page_size(self.page_size());
                    let is_vert_exp = slot.view == PopupView::ExpandedList
                        && self.snapshot_prefs().vertical_candidates;
                    if is_vert_exp {
                        slot.maybe_load_more_for_scroll();
                    } else {
                        slot.maybe_load_more_for_compact(psize);
                    }
                    let step = if is_vert_exp {
                        psize * VERT_EXPAND_COLS
                    } else {
                        psize
                    };
                    let total = slot.session.candidates().len();
                    let next_start = (slot.selected_index / step + 1) * step;
                    if next_start < total {
                        slot.selected_index = next_start;
                    }
                }
                HitTarget::ToolItem(idx) => {
                    // 简繁切换跨会话广播同步；剪贴板/符号/设置清空 v 组合区并通知宿主 TSF
                    if idx == 3 {
                        let next = !self.traditional_mode.load(Ordering::Relaxed);
                        self.traditional_mode.store(next, Ordering::Relaxed);
                        self.persist_prefs();
                        for s in map.values_mut() {
                            s.session.set_traditional_mode(next);
                        }
                        if let Some(s) = map.get_mut(&sid) {
                            if s.session.snapshot().raw_active_input == "v" {
                                s.session.handle_escape();
                                s.reset_all_ui();
                            } else {
                                s.view = PopupView::Compact;
                            }
                            s.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                            notify_host_hwnd = s.host_hwnd;
                        }
                    } else {
                        let outcome = self.run_tool_in_slot(slot, idx);
                        match outcome {
                            KeyOutcome::Commit(text) => {
                                slot.pending_sync.push(PendingAsyncSync::Commit(text));
                                notify_host_hwnd = slot.host_hwnd;
                            }
                            KeyOutcome::Consumed if matches!(idx, 0 | 1 | 4 | 5) => {
                                slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                                notify_host_hwnd = slot.host_hwnd;
                            }
                            _ => {}
                        }
                    }
                }
                HitTarget::SymbolTab(cat_idx) => {
                    slot.switch_symbol_cat(cat_idx);
                }
                HitTarget::SymbolItem(idx) => {
                    let cat = symbols::current_category(slot.symbol_cat);
                    if let Some(&sym) = cat.items.get(idx) {
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        slot.pending_sync
                            .push(PendingAsyncSync::Candidate(sym.to_string(), None));
                        notify_host_hwnd = slot.host_hwnd;
                    }
                }
                HitTarget::ClipboardItem(idx) => {
                    let chosen = self.clipboard_items_flat().get(idx).cloned();
                    if let Some(text) = chosen {
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        slot.pending_sync.push(PendingAsyncSync::Commit(text));
                        notify_host_hwnd = slot.host_hwnd;
                    }
                }
                HitTarget::SnippetItem(idx) => {
                    let chosen = self
                        .snippets
                        .lock()
                        .unwrap()
                        .get(idx)
                        .map(|raw| snippet_commit_text(raw));
                    if let Some(text) = chosen {
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        slot.pending_sync.push(PendingAsyncSync::Commit(text));
                        notify_host_hwnd = slot.host_hwnd;
                    }
                }
                HitTarget::SnippetOpenEditor => {
                    open_snippets_file(&self.snippets_path);
                    slot.view = PopupView::Compact;
                }
                HitTarget::QuickMenuItem(idx) => {
                    let chosen = slot.quick_menu_items.get(idx).cloned();
                    if let Some(text) = chosen {
                        slot.session.handle_escape();
                        slot.reset_all_ui();
                        slot.pending_sync.push(PendingAsyncSync::Commit(text));
                        notify_host_hwnd = slot.host_hwnd;
                    }
                }
                HitTarget::ActionAcceptPersonalHint => {
                    let hint_opt = {
                        let mut d = self.display.lock().unwrap();
                        d.personal_hint.take()
                    };
                    if let Some(hint) = hint_opt {
                        {
                            let mut udb = self.userdb.write().unwrap();
                            if udb.observe_personal_text(&hint.full_value) {
                                self.mark_userdb_dirty();
                            }
                        }
                        slot.pending_sync
                            .push(PendingAsyncSync::Commit(hint.suffix));
                        notify_host_hwnd = slot.host_hwnd;
                    }
                }
            }
            if let Some(slot) = map.get_mut(&sid) {
                let snap = slot.session.snapshot();
                slot.clamp_selection(&snap);
                self.sync_display(sid, &snap, slot, None, None);
                self.schedule_slow_rerank(sid, slot);
            }
        }
        if notify_host_hwnd != 0 {
            post_tsf_sync(notify_host_hwnd);
        }
    }

    fn on_ui_candidate_action(&self, clean_py: &str, word: &str, menu_cmd: u32) {
        let sid = { self.display.lock().unwrap().active_session_id };
        if sid == 0 {
            return;
        }
        let mut notify_host_hwnd = 0usize;
        {
            let mut map = self.sessions.lock().unwrap();
            if let Some(slot) = map.get_mut(&sid) {
                match menu_cmd {
                    MENU_PIN_TOP => slot.session.userdb_mut().pin_word(clean_py, word, 0),
                    MENU_UNPIN_TOP => slot.session.userdb_mut().unpin_word(clean_py, word),
                    MENU_FORGET_USER_WORD => {
                        slot.session.userdb_mut().forget_word(word);
                    }
                    MENU_BLOCK_WORD => slot.session.userdb_mut().block_word(clean_py, word),
                    _ => return,
                }
                self.mark_userdb_dirty();
                // 原地重算当前未定稿候选（完整保留用户已定稿的前半句！）
                slot.session.refresh_candidates_in_place();
                slot.reset_selection();
                let updated = slot.session.snapshot();
                slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                notify_host_hwnd = slot.host_hwnd;
                self.sync_display(sid, &updated, slot, None, None);
            }
        }
        if notify_host_hwnd != 0 {
            post_tsf_sync(notify_host_hwnd);
        }
    }

    pub(crate) fn sync_toolbar_ui(&self) {
        let prefs = self.snapshot_prefs();
        let chinese = {
            let disp = self.display.lock().unwrap();
            disp.chinese_mode
        };
        let saved_pos = match (prefs.toolbar_x, prefs.toolbar_y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        };
        toolbar::sync_toolbar(toolbar::ToolbarState {
            visible: prefs.show_toolbar,
            chinese,
            voice_recording: voice::hook::is_recording_flag(),
            accent: prefs.accent_theme,
            light: resolve_light_theme(&prefs.theme_mode),
            saved_pos,
        });
    }

    fn open_tray_menu(
        &self,
        session_id: u64,
        host_hwnd: usize,
        chinese: bool,
        cn_punct: bool,
        x: i32,
        y: i32,
        prefer_above: bool,
    ) {
        let traditional = self.traditional_mode.load(Ordering::Relaxed);
        let prefs = self.snapshot_prefs();
        let light = resolve_light_theme(&prefs.theme_mode);
        let accent = prefs.accent_theme;
        let voice_recording = voice::hook::is_recording_flag();
        if let Some(core) = GLOBAL_CORE.get() {
            let core_cb = Arc::clone(core);
            let entries = vec![
                popup_menu::MenuEntry::QuickRow(vec![
                    popup_menu::QuickTile {
                        id: TRAY_CMD_TOGGLE_CHINESE,
                        glyph: if chinese { "中" } else { "英" }.to_string(),
                        caption: if chinese { "中文" } else { "英文" }.to_string(),
                        active: chinese,
                    },
                    popup_menu::QuickTile {
                        id: TRAY_CMD_TOGGLE_TRADITIONAL,
                        glyph: if traditional { "繁" } else { "简" }.to_string(),
                        caption: if traditional { "繁体" } else { "简体" }.to_string(),
                        active: traditional,
                    },
                    popup_menu::QuickTile {
                        id: TRAY_CMD_TOGGLE_PUNCT,
                        glyph: if cn_punct { "。，" } else { ".," }.to_string(),
                        caption: if cn_punct { "中文标点" } else { "英文标点" }.to_string(),
                        active: cn_punct,
                    },
                ]),
                popup_menu::MenuEntry::Separator,
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_TOGGLE_TOOLBAR,
                    label: "显示工具栏".to_string(),
                    shortcut: String::new(),
                    icon: popup_menu::MenuIcon::Toolbar,
                    danger: false,
                    checked: false,
                    toggle: Some(prefs.show_toolbar),
                },
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_VOICE,
                    label: if voice_recording {
                        "停止语音输入"
                    } else {
                        "语音输入"
                    }
                    .to_string(),
                    shortcut: "右 Alt".to_string(),
                    icon: popup_menu::MenuIcon::Voice,
                    danger: false,
                    checked: voice_recording,
                    toggle: None,
                },
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_SNIPPETS,
                    label: "输入板".to_string(),
                    shortcut: prefs.panel_hotkey.clone(),
                    icon: popup_menu::MenuIcon::Panel,
                    danger: false,
                    checked: false,
                    toggle: None,
                },
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_CLIPBOARD,
                    label: "剪贴板".to_string(),
                    shortcut: prefs.clipboard_hotkey.clone(),
                    icon: popup_menu::MenuIcon::Clipboard,
                    danger: false,
                    checked: false,
                    toggle: None,
                },
                popup_menu::MenuEntry::Separator,
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_DICT,
                    label: "个人中心".to_string(),
                    shortcut: String::new(),
                    icon: popup_menu::MenuIcon::User,
                    danger: false,
                    checked: false,
                    toggle: None,
                },
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_SETTINGS,
                    label: "设置".to_string(),
                    shortcut: String::new(),
                    icon: popup_menu::MenuIcon::Settings,
                    danger: false,
                    checked: false,
                    toggle: None,
                },
                popup_menu::MenuEntry::Item {
                    id: TRAY_CMD_UPDATES,
                    label: "更新和反馈".to_string(),
                    shortcut: env!("TJ_BUILD_VERSION").to_string(),
                    icon: popup_menu::MenuIcon::Info,
                    danger: false,
                    checked: false,
                    toggle: None,
                },
            ];
            popup_menu::show_popup_menu(popup_menu::MenuRequest {
                x,
                y,
                prefer_above,
                accent,
                light,
                entries,
                on_pick: Arc::new(move |cmd| {
                    core_cb.on_tray_menu_cmd(session_id, host_hwnd, cmd);
                }),
            });
        }
    }

    fn on_toolbar_action(&self, action: toolbar::ToolbarAction, x: i32, y: i32) {
        match action {
            toolbar::ToolbarAction::OpenMenu => {
                let (sid, chinese, cn_punct) = {
                    let disp = self.display.lock().unwrap();
                    (
                        disp.active_session_id,
                        disp.chinese_mode,
                        disp.chinese_punctuation,
                    )
                };
                self.open_tray_menu(sid, 0, chinese, cn_punct, x, y, true);
            }
            toolbar::ToolbarAction::ToggleChinese => {
                self.on_tray_menu_cmd(0, 0, TRAY_CMD_TOGGLE_CHINESE);
            }
            toolbar::ToolbarAction::Voice => {
                self.on_tray_menu_cmd(0, 0, TRAY_CMD_VOICE);
            }
            toolbar::ToolbarAction::InputPanel => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::toggle_input_panel(Arc::clone(core), None);
                }
            }
            toolbar::ToolbarAction::Clipboard => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::toggle_clipboard_panel(Arc::clone(core), None);
                }
            }
            toolbar::ToolbarAction::Settings => {
                self.on_tray_menu_cmd(0, 0, TRAY_CMD_SETTINGS);
            }
        }
    }

    fn on_toolbar_pos_saved(&self, x: i32, y: i32) {
        let mut p = self.snapshot_prefs();
        if p.toolbar_x == Some(x) && p.toolbar_y == Some(y) {
            return;
        }
        p.toolbar_x = Some(x);
        p.toolbar_y = Some(y);
        *self.prefs.write().unwrap() = p.clone();
        save_prefs(&self.prefs_path, &p);
    }

    fn on_tray_menu_cmd(&self, session_id: u64, host_hwnd: usize, cmd: u32) {
        match cmd {
            TRAY_CMD_SETTINGS => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_settings_window(Arc::clone(core));
                }
            }
            TRAY_CMD_CLIPBOARD => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_clipboard_panel(Arc::clone(core), None);
                }
            }
            TRAY_CMD_SNIPPETS => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_input_panel(Arc::clone(core), None);
                }
            }
            TRAY_CMD_DICT => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_settings_window_tab(Arc::clone(core), Some("dict"));
                }
            }
            TRAY_CMD_UPDATES => {
                if let Some(core) = GLOBAL_CORE.get() {
                    settings_ui::open_settings_window_tab(Arc::clone(core), Some("updates"));
                }
            }
            TRAY_CMD_TOGGLE_TOOLBAR => {
                let mut p = self.snapshot_prefs();
                p.show_toolbar = !p.show_toolbar;
                self.apply_prefs(p);
            }
            TRAY_CMD_VOICE => {
                if let (Some(vc), Some(core)) = (VOICE_CTRL.get(), GLOBAL_CORE.get()) {
                    vc.toggle_dictation(core);
                }
            }
            TRAY_CMD_CHINESE | TRAY_CMD_ENGLISH | TRAY_CMD_TOGGLE_CHINESE => {
                let mut notify_hh = host_hwnd;
                let new_cn;
                {
                    let mut map = self.sessions.lock().unwrap();
                    let sid = if session_id != 0 {
                        session_id
                    } else {
                        self.display.lock().unwrap().active_session_id
                    };
                    let cur_cn = map
                        .get(&sid)
                        .map(|s| s.session.chinese_mode)
                        .unwrap_or_else(|| self.display.lock().unwrap().chinese_mode);
                    new_cn = match cmd {
                        TRAY_CMD_CHINESE => true,
                        TRAY_CMD_ENGLISH => false,
                        _ => !cur_cn,
                    };
                    let mut remembered_exe: Option<String> = None;
                    if let Some(slot) = map.get_mut(&sid) {
                        slot.session.chinese_mode = new_cn;
                        slot.temporary_mode = false;
                        remembered_exe = slot.app_exe.clone();
                        slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                        if notify_hh == 0 {
                            notify_hh = slot.host_hwnd;
                        }
                    }
                    self.remember_app_mode(remembered_exe.as_deref(), new_cn);
                    if let Some(ref exe) = remembered_exe {
                        for other in map.values_mut() {
                            if other.app_exe.as_deref() == Some(exe.as_str())
                                && !other.temporary_mode
                                && !other.session.is_composing()
                            {
                                other.session.chinese_mode = new_cn;
                            }
                        }
                    }
                }
                {
                    let mut disp = self.display.lock().unwrap();
                    disp.chinese_mode = new_cn;
                }
                self.sync_toolbar_ui();
                if notify_hh != 0 {
                    post_tsf_sync(notify_hh);
                }
            }
            TRAY_CMD_SIMPLIFIED | TRAY_CMD_TRADITIONAL | TRAY_CMD_TOGGLE_TRADITIONAL => {
                let cur_trad = self.traditional_mode.load(Ordering::Relaxed);
                let want_trad = match cmd {
                    TRAY_CMD_TRADITIONAL => true,
                    TRAY_CMD_SIMPLIFIED => false,
                    _ => !cur_trad,
                };
                let mut p = self.snapshot_prefs();
                p.traditional_mode = want_trad;
                self.apply_prefs(p);
                let mut notify_hh = host_hwnd;
                {
                    let mut map = self.sessions.lock().unwrap();
                    let sid = if session_id != 0 {
                        session_id
                    } else {
                        self.display.lock().unwrap().active_session_id
                    };
                    if let Some(slot) = map.get_mut(&sid) {
                        slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                        if notify_hh == 0 {
                            notify_hh = slot.host_hwnd;
                        }
                    }
                }
                if notify_hh != 0 {
                    post_tsf_sync(notify_hh);
                }
            }
            TRAY_CMD_TOGGLE_PUNCT => {
                let mut notify_hh = host_hwnd;
                let new_punct;
                {
                    let mut map = self.sessions.lock().unwrap();
                    let sid = if session_id != 0 {
                        session_id
                    } else {
                        self.display.lock().unwrap().active_session_id
                    };
                    if let Some(slot) = map.get_mut(&sid) {
                        slot.session.toggle_punctuation_mode();
                        new_punct = slot.session.chinese_punctuation;
                        slot.pending_sync.push(PendingAsyncSync::RefreshPreedit);
                        if notify_hh == 0 {
                            notify_hh = slot.host_hwnd;
                        }
                    } else {
                        new_punct = !self.display.lock().unwrap().chinese_punctuation;
                    }
                }
                {
                    let mut disp = self.display.lock().unwrap();
                    disp.chinese_punctuation = new_punct;
                }
                self.sync_toolbar_ui();
                if notify_hh != 0 {
                    post_tsf_sync(notify_hh);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn sync_global_toolbar() {
    if let Some(core) = GLOBAL_CORE.get() {
        core.sync_toolbar_ui();
    }
}

fn build_response(snap: &SessionSnapshot, outcome: KeyOutcome) -> IpcResponse {
    let (kind, commit_text) = match outcome {
        KeyOutcome::Consumed => (OutcomeKind::Consumed, None),
        KeyOutcome::Commit(t) => (OutcomeKind::Commit, Some(t)),
        KeyOutcome::PassThrough => (OutcomeKind::PassThrough, None),
    };
    let (auto_pair, corner_q, game_guard, deferred_on, deferred_trig, psize) = GLOBAL_CORE
        .get()
        .map(|c| {
            let p = c.snapshot_prefs();
            (
                c.auto_pair_punctuation.load(Ordering::Relaxed),
                p.corner_quotes,
                c.game_mode_guard.load(Ordering::Relaxed),
                c.deferred_mode.load(Ordering::Relaxed),
                c.deferred_trigger_key.load(Ordering::Relaxed),
                c.page_size(),
            )
        })
        .unwrap_or((true, false, true, false, 0, DEFAULT_PAGE_SIZE));
    IpcResponse {
        kind,
        commit_text,
        literal_commit: false,
        preedit: snap.preedit_display.clone(),
        is_composing: !snap.preedit_display.is_empty(),
        chinese_mode: snap.chinese_mode,
        chinese_punctuation: snap.chinese_punctuation,
        traditional_mode: snap.traditional_mode,
        auto_pair_punctuation: auto_pair,
        corner_quotes: corner_q,
        game_mode_guard: game_guard,
        deferred_mode: deferred_on,
        deferred_trigger_key: deferred_trig,
        replace_expected: None,
        replace_with: None,
        candidate_count: snap.candidates.len(),
        candidates: Vec::new(),
        selected_index: 0,
        page_size: psize,
        rpc_json: None,
        personal_hint_suffix: None,
    }
}

fn notify_ui_refresh() {
    let hwnd = UI_HWND.load(Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, WM_APP_REFRESH, 0, 0);
        }
    }
}

pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub(crate) const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub(crate) const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline]
pub(crate) fn dp(val: i32, dpi: u32) -> i32 {
    ((val as f32) * (dpi as f32) / 96.0).round() as i32
}

#[inline]
fn locate_assets() -> Result<(PathBuf, PathBuf, PathBuf)> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let env_data_dir = std::env::var_os("TJ_DATA_DIR").map(PathBuf::from);
    let mut dict_candidates = Vec::new();
    let mut lm_candidates = Vec::new();
    if let Some(ref d) = env_data_dir {
        dict_candidates.push(d.join("tongjia.tjdict"));
        lm_candidates.push(d.join("wanxiang-lts-zh-hans.gram"));
        lm_candidates.push(d.join("tons.gram"));
    }
    dict_candidates.extend([
        exe_dir.join("data").join("tongjia.tjdict"),
        exe_dir.join("tongjia.tjdict"),
        exe_dir.join("..").join("data").join("tongjia.tjdict"),
        exe_dir.join("..").join("..").join("data").join("tongjia.tjdict"),
    ]);
    lm_candidates.extend([
        exe_dir.join("data").join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("..").join("data").join("wanxiang-lts-zh-hans.gram"),
        exe_dir
            .join("..")
            .join("..")
            .join("data")
            .join("wanxiang-lts-zh-hans.gram"),
        exe_dir.join("data").join("tons.gram"),
        exe_dir.join("tons.gram"),
        exe_dir.join("..").join("data").join("tons.gram"),
        exe_dir.join("..").join("..").join("data").join("tons.gram"),
    ]);

    let dict_path = dict_candidates
        .into_iter()
        .find(|p| p.exists())
        .context("cannot locate tongjia.tjdict")?;
    let lm_path = lm_candidates
        .into_iter()
        .find(|p| p.exists())
        .context("cannot locate language model (.gram)")?;

    let userdb_path = std::env::var_os("APPDATA")
        .map(|d| {
            let new_dir = Path::new(&d).join("Tongjia");
            let old_dir = Path::new(&d).join("TongjiaRustIME");
            if !new_dir.exists() && old_dir.exists() {
                let _ = std::fs::rename(&old_dir, &new_dir);
            }
            new_dir.join("userdb.json")
        })
        .unwrap_or_else(|| exe_dir.join("userdb.json"));

    Ok((dict_path, lm_path, userdb_path))
}

/// 独立低优先级后台初始化与预热：服务主线程先建管道实现 <30ms 极速就绪，
/// 本线程异步加载神经重排/NNLM/形码模型并热挂载到已有会话，随后预热热点 mmap 页与剪贴板清理。
fn spawn_background_warmup(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-warmup".into())
        .spawn(move || {
            let prefs = core.snapshot_prefs();
            // 1. 锁外构造并加载耗时的 ORT 神经模型与形码表，避免阻塞启动建管与按键热路径
            let mut loaded_models = {
                let guard = core.models.read().unwrap();
                TypingModels {
                    lm_dir: guard.lm_dir.clone(),
                    wubi_dir: guard.wubi_dir.clone(),
                    ..Default::default()
                }
            };
            loaded_models.configure(&prefs);
            if !RUNNING.load(Ordering::SeqCst) {
                return;
            }
            {
                let mut guard = core.models.write().unwrap();
                if guard.neural.is_none() {
                    guard.neural = loaded_models.neural.clone();
                }
                if guard.nnlm.is_none() {
                    guard.nnlm = loaded_models.nnlm.clone();
                }
                if guard.wubi.is_none() {
                    guard.wubi = loaded_models.wubi.clone();
                    guard.loaded_table_scheme = loaded_models.loaded_table_scheme;
                }
            }
            // 将异步加载完成的模型热挂载到服务启动早期已创建的会话
            {
                let models = core.models.read().unwrap();
                let mut map = core.sessions.lock().unwrap();
                for slot in map.values_mut() {
                    models.attach(&mut slot.session);
                }
            }
            let init_clip_pins = core.clipboard_pins.lock().unwrap().clone();
            clip_image::cleanup_unused_images(&core.clipboard_images_dir, &init_clip_pins);

            let mut cfg = core.config.clone();
            cfg.enable_en_gloss = prefs.enable_en_gloss;
            cfg.enable_u_mode = prefs.enable_u_mode;
            cfg.enable_neural_rerank = prefs.enable_neural_rerank;
            let warm_sess = InputSession::new(
                Arc::clone(&core.dict),
                Arc::clone(&core.lm),
                UserDb::in_memory(),
                cfg,
            )
            .with_neural(core.models.read().unwrap().neural.clone());
            for (sample, ctx_before) in [
                ("nihao", ""),
                ("jintiantianqizhenbucuo", ""),
                ("womingtianyaoqushanghaichishengjianbao", ""),
                ("gongshi", "敌军趁夜对阵地发起了猛烈的"),
                ("chanpnm", ""),
                ("apple", ""),
                ("umumu", ""),
            ] {
                if !RUNNING.load(Ordering::SeqCst) {
                    return;
                }
                let _ = warm_sess.query_once(sample, ctx_before);
            }
            if prefs.traditional_mode {
                let _ = tj_filter::s2t::global();
            }
        });
}

/// 独立后台防抖持久化线程：将个人词库的磁盘序列化与 fsync 彻底移出按键上屏热路径。
/// 每次上屏仅原子递增 `userdb_dirty_gen`；停顿约 1.8s 后合并落盘（持续打字最多 8s 强制落盘一次），服务退出前必定同步刷盘。
fn spawn_userdb_persister(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-userdb-save".into())
        .spawn(move || {
            let mut saved_gen = core.userdb_dirty_gen.load(Ordering::Acquire);
            let mut first_dirty_at: Option<std::time::Instant> = None;
            let mut last_change_at: Option<std::time::Instant> = None;
            let mut observed_gen = saved_gen;
            let mut backup_check = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while RUNNING.load(Ordering::SeqCst) {
                thread::sleep(std::time::Duration::from_millis(250));
                let cur = core.userdb_dirty_gen.load(Ordering::Acquire);
                if cur == saved_gen && std::time::Instant::now() >= backup_check {
                    backup_check = std::time::Instant::now() + std::time::Duration::from_secs(300);
                    settings_ui::backup::tick(&core);
                }
                if cur != observed_gen {
                    observed_gen = cur;
                    let now = std::time::Instant::now();
                    if first_dirty_at.is_none() {
                        first_dirty_at = Some(now);
                    }
                    last_change_at = Some(now);
                }
                if cur != saved_gen {
                    let quiet_enough = last_change_at
                        .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(1800));
                    let max_age_reached = first_dirty_at
                        .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(8));
                    if quiet_enough || max_age_reached {
                        core.flush_userdb_now();
                        saved_gen = cur;
                        first_dirty_at = None;
                        last_change_at = None;
                    }
                }
            }
            if core.userdb_dirty_gen.load(Ordering::Acquire) != saved_gen {
                core.flush_userdb_now();
            }
        });
}

/// 剪贴板后台抓取线程：把截图 DIB 拷贝、双线性缩放、PNG 编码写盘彻底移出候选窗 UI 主线程，避免截图后打字卡死。
fn spawn_clipboard_worker(core: Arc<ServiceCore>) {
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let _ = core.clip_tx.set(tx);
    let _ = thread::Builder::new()
        .name("tj-clip-worker".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                if !RUNNING.load(Ordering::SeqCst) {
                    break;
                }
                core.capture_clipboard();
            }
        });
}

/// 快慢双阶段可取消神经重排后台线程：高速盲打中间前缀自动跳过神经推理，停顿 35ms 后仅对最新 `input_rev` 补跑神经精排并原地刷新候选窗。
/// 仅按需从当前模型集读取 NNLM 并计算慢路径候选分数；模型未加载时返回 None。
struct ServiceNnlmScorer {
    core: std::sync::Weak<ServiceCore>,
}

impl SlowScorer for ServiceNnlmScorer {
    fn score_batch(&self, context: &str, candidates: &[String]) -> Option<Vec<Option<f32>>> {
        let core = self.core.upgrade()?;
        let model = core.models.read().ok()?.nnlm.clone()?;
        let scores = model.score_candidates(context, candidates)?;
        Some(
            scores
                .into_iter()
                .map(|s| s.is_valid().then_some(s.norm_score))
                .collect(),
        )
    }
}

/// 端侧 NNLM 慢路径异步重排线程：80ms 防抖、按会话合并最新版本、继续敲键/上屏立即作废旧结果。
fn spawn_nnlm_slow_worker(core: Arc<ServiceCore>) {
    let scorer: Arc<dyn SlowScorer> = Arc::new(ServiceNnlmScorer {
        core: Arc::downgrade(&core),
    });
    let cb_core = Arc::downgrade(&core);
    let reranker = SlowPathReranker::start(
        scorer,
        std::time::Duration::from_millis(80),
        move |res| {
            if let Some(core) = cb_core.upgrade() {
                core.apply_slow_rerank_result(res);
            }
        },
    );
    if let Ok(rr) = reranker {
        let _ = core.slow_reranker.set(rr);
    }
}

fn spawn_neural_idle_worker(core: Arc<ServiceCore>) {
    let _ = thread::Builder::new()
        .name("tj-neural-idle".into())
        .spawn(move || {
            while RUNNING.load(Ordering::SeqCst) {
                thread::sleep(std::time::Duration::from_secs(15));
                let (neural, nnlm) = {
                    let models = core.models.read().unwrap();
                    (models.neural.clone(), models.nnlm.clone())
                };
                if let Some(model) = nnlm {
                    model.release_if_idle(std::time::Duration::from_secs(120));
                }
                if let Some(model) = neural {
                    model.release_if_idle(std::time::Duration::from_secs(300));
                }
            }
        });
}

fn serve_pipe_client(core: &Arc<ServiceCore>, pipe: windows_sys::Win32::Foundation::HANDLE) {
    let client_id = query_pipe_client_identity(pipe);
    while RUNNING.load(Ordering::SeqCst) {
        let Ok(req) = read_frame::<IpcRequest>(pipe) else {
            break;
        };
        let is_shutdown = matches!(req, IpcRequest::Shutdown);
        let resp = core.handle_request_from_client(req, Some(client_id));
        if write_frame(pipe, &resp).is_err() {
            break;
        }
        if is_shutdown && resp.kind == OutcomeKind::Pong {
            break;
        }
    }
    close_server_pipe(pipe);
}

fn spawn_pipe_server(core: Arc<ServiceCore>) {
    thread::spawn(move || {
        while RUNNING.load(Ordering::SeqCst) {
            let Ok(pipe) = create_server_pipe(PIPE_NAME) else {
                thread::sleep(std::time::Duration::from_millis(50));
                continue;
            };
            if accept_client(pipe).is_err() {
                close_server_pipe(pipe);
                continue;
            }
            let core_clone = Arc::clone(&core);
            let pipe_raw = pipe as usize;
            thread::spawn(move || {
                let pipe = pipe_raw as windows_sys::Win32::Foundation::HANDLE;
                serve_pipe_client(&core_clone, pipe);
            });
        }
    });
}

pub(crate) fn crash_log_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Tongjia").join("logs").join("crash.log")
}

fn install_crash_hook(component: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        let log_path = crash_log_path();
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&log_path) {
            if meta.len() > 512 * 1024 {
                let rotated = log_path.with_extension("log.1");
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(&log_path, &rotated);
            }
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = info.location().map_or(0, |loc| loc.line());
        // Panic messages and backtraces can contain host text and user paths.
        let entry = format!("[{ts}] [{component}] {} panic line {line}\n", env!("TJ_BUILD_VERSION"));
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

fn main() -> Result<()> {
    install_crash_hook("tj-win-svc");
    let open_settings_arg = std::env::args().any(|a| a == "--open-settings");
    let mutex_name = to_wide("Local\\TongjiaRustImeSvcMutexV1");
    let mutex = unsafe { CreateMutexW(null(), 1, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(mutex);
        }
        if open_settings_arg {
            if let Ok(mut client) = tj_ipc::PipeClient::connect(PIPE_NAME, 500) {
                let _ = client.call(&IpcRequest::HandleSpecial {
                    session_id: 0,
                    action: SpecialAction::OpenSettings,
                    caret: None,
                    host_hwnd: 0,
                });
            }
        }
        return Ok(());
    }

    let (dict_path, lm_path, userdb_path) = locate_assets()?;
    if let Some(data_dir) = dict_path.parent() {
        tj_filter::umode::set_data_dir(data_dir);
        tj_filter::engloss::set_data_dir(data_dir);
    }
    let dict = Arc::new(TjDict::open(&dict_path, false)?);
    let lm_name = lm_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown.gram")
        .to_string();
    let lm_size_mb = std::fs::metadata(&lm_path)
        .map(|m| ((m.len() as f64) / (1024.0 * 1024.0) * 10.0).round() / 10.0)
        .unwrap_or(0.0);
    let lm = Arc::new(GramLm::open(&lm_path)?);
    let models = TypingModels {
        lm_dir: lm_path.parent().context("missing model directory")?.to_owned(),
        wubi_dir: dict_path.parent().context("missing dictionary directory")?.join("wubi"),
        ..Default::default()
    };

    let prefs_path = userdb_path
        .parent()
        .map(|p| p.join("prefs.ini"))
        .unwrap_or_else(|| PathBuf::from("prefs.ini"));
    let snippets_path = userdb_path
        .parent()
        .map(|p| p.join("snippets.txt"))
        .unwrap_or_else(|| PathBuf::from("snippets.txt"));
    let clipboard_pins_path = userdb_path
        .parent()
        .map(|p| p.join("clipboard_pins.json"))
        .unwrap_or_else(|| PathBuf::from("clipboard_pins.json"));
    let clipboard_meta_path = userdb_path
        .parent()
        .map(|p| p.join("clipboard_meta.json"))
        .unwrap_or_else(|| PathBuf::from("clipboard_meta.json"));
    let app_modes_path = userdb_path
        .parent()
        .map(|p| p.join("app_modes.ini"))
        .unwrap_or_else(|| PathBuf::from("app_modes.ini"));
    let clipboard_images_dir = userdb_path
        .parent()
        .map(|p| p.join("clipboard_images"))
        .unwrap_or_else(|| PathBuf::from("clipboard_images"));
    let init_prefs = load_prefs(&prefs_path);
    let init_app_modes = load_app_modes(&app_modes_path);
    let init_snippets = load_or_init_snippets(&snippets_path);
    let init_clip_pins = load_clipboard_pins(&clipboard_pins_path);
    let init_clip_meta = load_clipboard_meta(&clipboard_meta_path);
    let mut init_udb = UserDb::open(&userdb_path).unwrap_or_else(|_| UserDb::in_memory());
    init_udb.set_snippet_triggers(build_snippet_triggers(&dict, &init_snippets));
    let mut init_learned = false;
    for raw in &init_snippets {
        if init_udb.import_snippet_text(&snippet_commit_text(raw)) {
            init_learned = true;
        }
    }
    if init_learned {
        let _ = init_udb.save();
    }
    let shared_userdb = Arc::new(RwLock::new(init_udb));
    let typing_stats = typing_stats::TypingStatsStore::load(prefs_path.parent());

    let core = Arc::new(ServiceCore {
        dict,
        lm,
        models: RwLock::new(models),
        lm_name,
        lm_size_mb,
        userdb: shared_userdb,
        userdb_dirty_gen: AtomicU64::new(0),
        last_userdb_domain: AtomicU8::new(u8::MAX),
        clip_tx: OnceLock::new(),
        slow_reranker: OnceLock::new(),
        learning: learning::Learning::start(init_prefs.enable_local_learning),
        prefs_path,
        app_modes_path,
        snippets_path,
        clipboard_pins_path,
        clipboard_meta_path,
        clipboard_images_dir,
        typing_stats,
        fg_tracker: Mutex::new(ForegroundTracker::default()),
        traditional_mode: AtomicBool::new(init_prefs.traditional_mode),
        auto_space: AtomicBool::new(init_prefs.auto_space),
        auto_pair_punctuation: AtomicBool::new(init_prefs.auto_pair_punctuation),
        app_aware_mode: AtomicBool::new(init_prefs.app_aware_mode),
        shared_chinese_mode: AtomicBool::new(true),
        game_mode_guard: AtomicBool::new(init_prefs.game_mode_guard),
        deferred_mode: AtomicBool::new(init_prefs.deferred_mode),
        deferred_trigger_key: AtomicU8::new(init_prefs.deferred_trigger_key.as_u8()),
        page_size: AtomicUsize::new(init_prefs.page_size),
        prefs: RwLock::new(init_prefs),
        app_modes: Mutex::new(init_app_modes),
        config: EngineConfig::default(),
        clipboard_pins: Mutex::new(init_clip_pins),
        clipboard_history: Mutex::new(VecDeque::with_capacity(MAX_CLIPBOARD_HISTORY)),
        clipboard_meta: Mutex::new(init_clip_meta),
        snippets: Mutex::new(init_snippets),
        sessions: Mutex::new(FxHashMap::default()),
        session_owners: Mutex::new(FxHashMap::default()),
        display: Mutex::new(UiDisplayState::default()),
    });
    let _ = GLOBAL_CORE.set(Arc::clone(&core));

    spawn_pipe_server(Arc::clone(&core));
    spawn_background_warmup(Arc::clone(&core));
    spawn_userdb_persister(Arc::clone(&core));
    spawn_clipboard_worker(Arc::clone(&core));
    spawn_neural_idle_worker(Arc::clone(&core));
    spawn_nnlm_slow_worker(Arc::clone(&core));

    unsafe {
        let mut gdip_token: usize = 0;
        let gdip_input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        GdiplusStartup(&mut gdip_token, &gdip_input, null_mut());

        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(null());
        let app_icon = LoadImageW(
            hinst,
            IDI_TONGJIA_APP as usize as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        ) as HICON;
        let tray_icon = if !app_icon.is_null() {
            app_icon
        } else {
            LoadIconW(null_mut(), IDI_APPLICATION)
        };

        let cls = to_wide("TongjiaRustCandidatePopupV3");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: tray_icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            to_wide("TongjiaCandidate").as_ptr(),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            320,
            52,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );
        UI_HWND.store(hwnd as isize, Ordering::SeqCst);

        // Windows 11 原生系统圆角 + 纯色实底 + 柔和系统阴影
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let init_margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &init_margins);
        let none_bd = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &none_bd as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let dpi = GetDpiForWindow(hwnd).max(96);

        let init_font_sz = core.snapshot_prefs().candidate_font_size as i32;
        let mut ctx = Box::new(WindowCtx::new(Arc::clone(&core), dpi, init_font_sz));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *ctx as *mut WindowCtx as isize);
        // 初始化现代自绘 Win11 圆角右键菜单窗口（复用当前 UI 消息循环与 GDI+）
        popup_menu::init_popup_menu_window();
        // 初始化 Win11 Acrylic 悬浮工具栏窗口（不抢焦点、可自由拖动、状态毫秒级同步）
        let tb_core_act = Arc::clone(&core);
        let tb_core_pos = Arc::clone(&core);
        toolbar::init_toolbar_window(
            Arc::new(move |act, x, y| tb_core_act.on_toolbar_action(act, x, y)),
            Arc::new(move |x, y| tb_core_pos.on_toolbar_pos_saved(x, y)),
        );
        core.sync_toolbar_ui();
        // 初始化语音输入浮窗与全局右 Alt 钩子（其他输入法下也能随时按住右 Alt 说话）
        voice::overlay::init_overlay_window(hinst);
        let voice_data_dir = dict_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("data"));
        let voice_key_path = core
            .prefs_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("voice_api_key.bin");
        let voice_ctrl = Arc::new(voice::VoiceController::new(
            voice_data_dir,
            voice_key_path,
            hwnd as isize,
        ));
        let _ = VOICE_CTRL.set(Arc::clone(&voice_ctrl));
        let init_voice_prefs = core.snapshot_prefs();
        voice_ctrl.sync_hook_from_prefs(&init_voice_prefs);
        voice_ctrl.sync_floating_bar(&core);
        voice::hook::start_global_hook(hwnd as isize);
        // 挂载 Win32 系统剪贴板变更监听（零轮询、零 CPU 唤醒；不注册独立任务栏托盘图标）
        let _ = AddClipboardFormatListener(hwnd);
        // 按用户配置注册双全局热键（默认：Alt+V 综合输入板，Alt+W 独立剪贴板+常用语专窗）
        let init_hk_prefs = core.snapshot_prefs();
        let _ = sync_global_hotkeys_on_ui_thread(
            hwnd,
            &init_hk_prefs.panel_hotkey,
            &init_hk_prefs.clipboard_hotkey,
        );
        SetTimer(hwnd, TIMER_FG_TRACK_ID, FG_TRACK_INTERVAL_MS, None);
        if let Ok(mut tr) = core.fg_tracker.lock() {
            tr.poll_foreground();
        }
        core.capture_clipboard_with_startup(true);
        if open_settings_arg {
            settings_ui::open_settings_window(Arc::clone(&core));
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        voice::hook::stop_global_hook();
        ctx.fonts.destroy();
        if gdip_token != 0 {
            GdiplusShutdown(gdip_token);
        }
    }

    if !mutex.is_null() {
        unsafe {
            CloseHandle(mutex);
        }
    }
    Ok(())
}

/// 纯本地开发采样日志（默认彻底关闭，绝不在常规运行中记录用户输入明文；
/// 仅开发调试显式设置环境变量 `TONGJIA_DEV_USAGE_SAMPLE=1` 时启用，供 `tj-eval --sample-local` 抽样难例回归）
fn record_local_usage_sample(
    raw_pinyin: &str,
    committed: &str,
    ctx_tail: &str,
    page_idx: usize,
    cand_idx: usize,
) {
    if !std::env::var_os("TONGJIA_DEV_USAGE_SAMPLE").is_some_and(|v| v == "1") {
        return;
    }
    let py = raw_pinyin.trim();
    let txt = committed.trim();
    if py.len() < 2 || txt.is_empty() || py.len() > 64 || txt.chars().count() > 32 {
        return;
    }
    // 排除 v/u/fy 特殊模式以及含控制字符/制表符的文本
    if py.starts_with('v')
        || py.starts_with('u')
        || py.starts_with("fy")
        || !py
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'\'')
        || txt.contains('\t')
        || txt.contains('\n')
        || txt.contains('\r')
    {
        return;
    }
    // 跳过密码管理器等敏感前台进程
    if let Some(proc_name) = foreground_process_exe() {
        let lower = proc_name.to_ascii_lowercase();
        if lower.contains("keepass")
            || lower.contains("1password")
            || lower.contains("bitwarden")
            || lower.contains("enpass")
            || lower.contains("lastpass")
            || lower.contains("dashlane")
        {
            return;
        }
    }
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let dir = PathBuf::from(appdata).join("Tongjia");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("local_usage.tsv");

    let clean_ctx: String = ctx_tail
        .chars()
        .filter(|&c| c != '\t' && c != '\n' && c != '\r')
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("{ts}\t{py}\t{txt}\t{clean_ctx}\t{page_idx}\t{cand_idx}\n");

    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = std::io::Write::write_all(&mut f, line.as_bytes());
    }
    // 超过 ~96 KB（约 1200+ 行）时轻量裁剪，仅保留最近 1000 条
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 96 * 1024 {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                let lines: Vec<&str> = raw.lines().collect();
                if lines.len() > 1000 {
                    let tail = lines[lines.len() - 1000..].join("\n") + "\n";
                    let _ = std::fs::write(&path, tail);
                }
            }
        }
    }
}

#[cfg(test)]
mod e2e_service;
#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod expanded_layout_tests {
    use super::*;
    use tj_core::{Candidate, CandidateSource, PathEvidence, WordFlags};

    #[test]
    fn compact_digits_only_pick_visible_candidates() {
        assert_eq!(compact_digit(0, 3, 7, 3), CompactDigit::Ignore);
        assert_eq!(compact_digit(3, 3, 7, 1), CompactDigit::Pick(4));
        assert_eq!(compact_digit(6, 3, 7, 1), CompactDigit::Ignore);
        assert_eq!(compact_digit(7, 7, 9, 1), CompactDigit::Pick(8));
        assert_eq!(compact_digit(7, 7, 9, 2), CompactDigit::Ignore);
        assert_eq!(compact_digit(0, 5, 13, 5), CompactDigit::Ignore);
        assert_eq!(compact_digit(0, 7, 2, 7), CompactDigit::Append);
    }

    fn dummy_cand(text: &str) -> Candidate {
        Candidate {
            text: text.to_string(),
            start: 0,
            end: text.len() as u16,
            steps: Default::default(),
            source: CandidateSource::Sentence,
            flags: WordFlags::COMMON,
            evidence: PathEvidence::default(),
            comment: None,
        }
    }

    #[test]
    fn compact_long_email_candidate_renders_in_full_without_ellipsis() {
        unsafe {
            let mut fonts = FontSet::create(96, 19);
            let mut email = dummy_cand("wotrix@foxmail.com");
            email.comment = Some("邮箱".into());
            let mut next = dummy_cand("我替下");
            next.comment = Some("wo ti xia".into());
            let candidates = vec![dummy_cand("我听日系"), email, next];
            let snapshot = SessionSnapshot {
                preedit_display: "wo't'ri'x".into(),
                confirmed_prefix: String::new(),
                active_pinyin_display: "wo't'ri'x".into(),
                raw_active_input: "wotrix".into(),
                cursor_pos: 6,
                candidates,
                highlighted: 0,
                chinese_mode: true,
                chinese_punctuation: true,
                traditional_mode: false,
            };
            let (w, _) = measure_window_size(
                &fonts,
                Some(&snapshot),
                9,
                PopupView::Compact,
                0,
                0,
                0,
                &[],
                2560,
                96,
                false,
                false,
            );
            let dc = CreateCompatibleDC(null_mut());
            let full_email_tw = measure_text_px(dc, fonts.word, "wotrix@foxmail.com");
            let tag_tw = measure_text_px(dc, fonts.band_label, "邮箱");
            let (first_w, _, _) =
                measure_chip_width(dc, &fonts, &snapshot.candidates[0], true, 2400, 96);
            let (email_w, email_tw, email_comment_w) =
                measure_chip_width(dc, &fonts, &snapshot.candidates[1], true, 2400, 96);
            // paint_popup 在紧凑条里实际使用的单条上限：chips_right_limit - pad_h
            let paint_chip_cap = (w
                - dp(5, 96)
                - dp(4, 96)
                - (dp(6, 96) + 1 + dp(6, 96) + dp(26, 96) * 2 + dp(2, 96))
                - dp(5, 96))
                .max(dp(160, 96));
            let (_, paint_email_tw, paint_email_comment_w) =
                measure_chip_width(dc, &fonts, &snapshot.candidates[1], true, paint_chip_cap, 96);
            DeleteDC(dc);
            // 第二条候选（完整邮箱）必须原样进入紧凑条且不被截成「wotrix@foxmai...」，窗口宽度也要容纳它
            assert_eq!(email_tw, full_email_tw);
            assert_eq!(email_comment_w, dp(4, 96) + tag_tw);
            // 窗口必须至少容纳「首条候选 + 完整邮箱」两枚胶囊（不能按旧 196dp 封顶把邮箱砍半）
            assert!(
                w >= dp(5, 96) * 2 + first_w + dp(4, 96) + email_w,
                "compact bar width {w} cannot hold full email chip (first={first_w}, email={email_w})"
            );
            assert_eq!(
                paint_email_tw, full_email_tw,
                "compact paint must draw the whole email instead of ellipsizing it"
            );
            assert!(paint_email_comment_w > 0, "邮箱 tag must stay visible");
            fonts.destroy();
        }
    }

    #[test]
    fn test_expanded_email_grid_aligns_cleanly_in_3_columns() {
        let items: Vec<Candidate> = [
            "s@qq.com",
            "s@foxmail.com",
            "s@163.com",
            "s@gmail.com",
            "s@outlook.com",
            "s@126.com",
            "s@icloud.com",
            "s@hotmail.com",
            "s@sina.com",
            "s@didiglobal.com",
        ]
        .into_iter()
        .map(dummy_cand)
        .collect();

        let rows = build_expanded_rows_for_font(&items, 19);
        // 前 3 行每行严格 3 列，列起点笔直落在 0 / 2 / 4，绝不出现 2+3 / 3+2 错位
        assert_eq!(rows.len(), 4);
        for r in &rows[..3] {
            let cols: Vec<(usize, usize)> = r.iter().map(|&(_, c, s)| (c, s)).collect();
            assert_eq!(cols, vec![(0, 2), (2, 2), (4, 2)]);
        }
        assert_eq!(rows[3], vec![(9, 0, 2)]);
    }

    #[test]
    fn test_expanded_mixed_spans_never_misalign_rails() {
        // 混合短词(1格)、成语(2格)、长短语(3格)、超长句(6格)
        let items: Vec<Candidate> = [
            "今天天气真不错我们一起去上海吃生煎包吧", // 6 格
            "人工智能",                                 // 2 格
            "大",                                       // 1 格
            "自然语言处理",                             // 2 格 -> 自动对齐偶数轨 col=4（跳过 col=3 避免歪斜）
            "wotrix@didiglobal.com",                    // 3 格 -> 另起一行 col=0
            "someone@enterprise-mail.org",              // 3 格 -> 同行 col=3
            "好",
            "是",
            "的",
            "了",
            "在",
            "我",
        ]
        .into_iter()
        .map(dummy_cand)
        .collect();

        let rows = build_expanded_rows_for_font(&items, 19);
        assert_eq!(rows[0], vec![(0, 0, 6)]);
        // 2 格词必须全落在偶数轨，且不与 3 格词混排
        assert_eq!(rows[1], vec![(1, 0, 2), (2, 2, 1), (3, 4, 2)]);
        assert_eq!(rows[2], vec![(4, 0, 3), (5, 3, 3)]);
        assert_eq!(rows[3].len(), 6);

        // 大字号（25px）自动扩格：长邮箱平滑从 2 格升至 3 格，不重叠不挤爆
        assert_eq!(expanded_item_col_span_for_font("s@didiglobal.com", 25), 3);
    }

    #[test]
    fn test_pinyin_row_segments_ambiguity_and_mixed_highlight() {
        use tj_core::{PathEvidence, PathStep};

        // 1. 汉语拼音跨界重切歧义（fang'an ↔ fan'gan、xi'an ↔ xian、chang'e ↔ chan'ge）
        assert!(has_adjacent_pinyin_boundary_ambiguity("fang", "an"));
        assert!(has_adjacent_pinyin_boundary_ambiguity("fan", "gan"));
        assert!(has_adjacent_pinyin_boundary_ambiguity("xi", "an"));
        assert!(has_adjacent_pinyin_boundary_ambiguity("chang", "e"));
        assert!(!has_adjacent_pinyin_boundary_ambiguity("ni", "hao"));
        assert!(!has_adjacent_pinyin_boundary_ambiguity("jin", "tian"));

        let make_snap = |active_display: &str, raw: &str, cands: Vec<Candidate>| SessionSnapshot {
            preedit_display: active_display.to_string(),
            confirmed_prefix: String::new(),
            active_pinyin_display: active_display.to_string(),
            raw_active_input: raw.to_string(),
            cursor_pos: raw.len(),
            candidates: cands,
            highlighted: 0,
            chinese_mode: true,
            chinese_punctuation: true,
            traditional_mode: false,
        };

        // 2. 常规无歧义拼音（ni'hao）全部 Normal，不乱亮
        let snap_clean = make_snap("ni'hao", "nihao", vec![dummy_cand("你好")]);
        let segs_clean = build_pinyin_row_segments(&snap_clean);
        assert!(segs_clean
            .iter()
            .all(|s| s.style != PinyinSegStyle::Accent));

        // 3. 跨界切分歧义（fang'an）高亮两个歧义音节
        let snap_ambig = make_snap("fang'an", "fangan", vec![dummy_cand("方案")]);
        let segs_ambig = build_pinyin_row_segments(&snap_ambig);
        assert_eq!(segs_ambig.len(), 3);
        assert_eq!(segs_ambig[0].style, PinyinSegStyle::Accent);
        assert_eq!(segs_ambig[1].style, PinyinSegStyle::Separator);
        assert_eq!(segs_ambig[2].style, PinyinSegStyle::Accent);

        // 4. 混输句（shu'r'f'logo）：完整音节 shu 为 Normal，简拼 r/f 与英文 logo 均高亮 Accent
        let mut mixed_cand = Candidate {
            text: "输入法logo".to_string(),
            start: 0,
            end: 9,
            steps: Default::default(),
            source: CandidateSource::Sentence,
            flags: tj_core::WordFlags::COMMON,
            evidence: PathEvidence::default(),
            comment: None,
        };
        mixed_cand.steps.push(PathStep {
            start: 0,
            end: 5,
            pinyin: "shu'ru'fa".to_string(),
            word: "输入法".to_string(),
            kind: EdgeKind::ZhChShAbbrev,
            freq: 50_000,
        });
        mixed_cand.steps.push(PathStep {
            start: 5,
            end: 9,
            pinyin: "logo".to_string(),
            word: "logo".to_string(),
            kind: EdgeKind::English,
            freq: 2_000,
        });
        let snap_mixed = make_snap("shu'r'f'logo", "shurflogo", vec![mixed_cand]);
        let segs_mixed = build_pinyin_row_segments(&snap_mixed);
        let styles: Vec<(&str, PinyinSegStyle)> = segs_mixed
            .iter()
            .map(|s| (s.text.as_str(), s.style))
            .collect();
        assert_eq!(
            styles,
            vec![
                ("shu", PinyinSegStyle::Normal),
                ("'", PinyinSegStyle::Separator),
                ("r", PinyinSegStyle::Accent),
                ("'", PinyinSegStyle::Separator),
                ("f", PinyinSegStyle::Accent),
                ("'", PinyinSegStyle::Separator),
                ("logo", PinyinSegStyle::Accent),
            ]
        );
    }

    #[test]
    fn test_parse_global_hotkey_validation_and_conflicts() {
        // 默认热键合法且规范化输出正确
        let (_, vk_w, norm_w) = parse_global_hotkey("alt+w").unwrap().unwrap();
        assert_eq!(vk_w, b'W' as u32);
        assert_eq!(norm_w, "Alt+W");

        let (_, vk_v, norm_v) = parse_global_hotkey("ALT + v").unwrap().unwrap();
        assert_eq!(vk_v, b'V' as u32);
        assert_eq!(norm_v, "Alt+V");

        // 多修饰键 + 符号键 / 功能键规范化
        let (_, vk_eq, norm_eq) = parse_global_hotkey("ctrl+shift+Equal").unwrap().unwrap();
        assert_eq!(vk_eq, 0xBB);
        assert_eq!(norm_eq, "Ctrl+Shift+=");

        let (_, vk_f9, norm_f9) = parse_global_hotkey("Ctrl+Alt+F9").unwrap().unwrap();
        assert_eq!(vk_f9, 0x78);
        assert_eq!(norm_f9, "Ctrl+Alt+F9");

        // 空串 / none 表示禁用
        assert!(parse_global_hotkey("").unwrap().is_none());
        assert!(parse_global_hotkey("none").unwrap().is_none());

        // 桐家内部固定快捷键冲突拦截
        assert!(parse_global_hotkey("Ctrl+Space").is_err());
        assert!(parse_global_hotkey("Ctrl+.").is_err());
        assert!(parse_global_hotkey("Ctrl+Shift+F").is_err());

        // Windows 高危系统保留键冲突拦截
        assert!(parse_global_hotkey("Ctrl+C").is_err());
        assert!(parse_global_hotkey("Ctrl+V").is_err());
        assert!(parse_global_hotkey("Alt+F4").is_err());
        assert!(parse_global_hotkey("Win+V").is_err());

        // 缺少修饰键 / 纯 Shift+字母拦截
        assert!(parse_global_hotkey("W").is_err());
        assert!(parse_global_hotkey("Shift+A").is_err());
        // 纯 Shift+功能键允许
        assert!(parse_global_hotkey("Shift+F6").is_ok());

        // 来源应用友好名映射
        assert_eq!(friendly_app_name("Code.exe"), "VS Code");
        assert_eq!(friendly_app_name("msedge.exe"), "Edge");
        assert_eq!(friendly_app_name("WeChat.exe"), "微信");
    }

    #[test]
    fn test_solid_popup_surface_is_fully_opaque() {
        unsafe {
            let w = 160i32;
            let h = 44i32;
            let mem_dc = CreateCompatibleDC(null_mut());
            let mut dib_bits: *mut std::ffi::c_void = null_mut();
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut dib_bits, null_mut(), 0);
            assert!(!dib.is_null() && !dib_bits.is_null());
            let old_bmp = SelectObject(mem_dc, dib as _);

            let theme = Theme::for_accent(0, true);
            let pixels = std::slice::from_raw_parts_mut(dib_bits as *mut u32, (w * h) as usize);
            pixels.fill(theme.surface);

            let mut fonts = FontSet::create(96, 19);
            draw_text_aligned(
                mem_dc,
                "1 桐家 2 同价",
                RECT { left: 8, top: 0, right: w - 8, bottom: h },
                theme.text,
                fonts.word,
                DT_LEFT | DT_VCENTER,
            );
            GdiFlush();
            finish_opaque_frame(dib_bits as *mut u32, w, h, None);

            // 静止态全像素 Alpha 必须为 0xFF，彻底杜绝半透明反推 Alpha 引发的白边与字形发虚
            let non_opaque = pixels.iter().filter(|&&px| (px >> 24) != 0xFF).count();

            fonts.destroy();
            SelectObject(mem_dc, old_bmp);
            DeleteObject(dib as _);
            DeleteDC(mem_dc);

            assert_eq!(non_opaque, 0, "solid surface had {non_opaque} non-opaque pixels");
        }
    }
}
