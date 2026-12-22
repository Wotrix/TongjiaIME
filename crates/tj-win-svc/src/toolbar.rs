//! 桐家输入法 · Win11 现代圆角纯色悬浮工具栏
//! - 全程 WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW（绝不抢走宿主应用输入焦点）
//! - Win11 原生圆角 + 纯色实底 + 柔和边框 + 5 色主题/深浅模式实时联动
//! - 布局：桐家官方 Logo(拖动/菜单) ｜ 语音 · 输入板 · 剪贴板 · 设置 ｜ 中/英
//! - 始终保持清晰不淡化；支持任意位置左键自由拖动并持久化坐标、右键弹出托盘菜单

use crate::{apply_solid_premul_alpha, argb, dp, rgb, to_wide, Theme};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, GdiFlush, GetMonitorInfoW, InvalidateRect,
    MonitorFromPoint, MonitorFromWindow, SelectObject, SetBkMode, SetTextColor, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, FW_BOLD, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipAddPathBezier, GdipAddPathLine, GdipClosePathFigure,
    GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawArc, GdipDrawEllipse, GdipDrawLine,
    GdipDrawPath, GdipFillPath, GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap,
    GdipSetSmoothingMode, GdipStartPathFigure, GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill,
    LineCapRound, LineJoinRound, SmoothingModeAntiAlias, UnitPixel,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowRect, LoadCursorW,
    PostMessageW, RegisterClassW, SetCursor, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_APP,
    WM_CAPTURECHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW, WS_CLIPSIBLINGS,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const DWMWCP_ROUND: u32 = 2;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMSBT_NONE: u32 = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_SYNC_TOOLBAR: u32 = WM_APP + 31;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ToolbarAction {
    OpenMenu,
    Voice,
    InputPanel,
    Clipboard,
    Settings,
    ToggleChinese,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ToolbarState {
    pub visible: bool,
    pub chinese: bool,
    pub voice_recording: bool,
    pub accent: u8,
    pub light: bool,
    pub saved_pos: Option<(i32, i32)>,
}

impl Default for ToolbarState {
    fn default() -> Self {
        Self {
            visible: true,
            chinese: true,
            voice_recording: false,
            accent: 0,
            light: true,
            saved_pos: None,
        }
    }
}

#[derive(Clone, Copy)]
struct BtnSlot {
    action: ToolbarAction,
    rect: RECT,
}

type ActionCallback = Arc<dyn Fn(ToolbarAction, i32, i32) + Send + Sync>;
type PosSavedCallback = Arc<dyn Fn(i32, i32) + Send + Sync>;

struct ToolbarRuntime {
    hwnd: isize,
    state: ToolbarState,
    pending_state: Option<ToolbarState>,
    shown: bool,
    positioned: bool,
    dpi: u32,
    win_w: i32,
    win_h: i32,
    slots: Vec<BtnSlot>,
    sep_xs: Vec<f32>,
    hover_idx: Option<usize>,
    press_idx: Option<usize>,
    lbtn_down: bool,
    dragging: bool,
    drag_start_pt: POINT,
    drag_start_rect: RECT,
    last_dwm_light: Option<bool>,
    last_dwm_border: Option<COLORREF>,
    dwm_backdrop_ready: bool,
    on_action: Option<ActionCallback>,
    on_pos_saved: Option<PosSavedCallback>,
}

impl Default for ToolbarRuntime {
    fn default() -> Self {
        Self {
            hwnd: 0,
            state: ToolbarState::default(),
            pending_state: None,
            shown: false,
            positioned: false,
            dpi: 96,
            win_w: 204,
            win_h: 36,
            slots: Vec::new(),
            sep_xs: Vec::new(),
            hover_idx: None,
            press_idx: None,
            lbtn_down: false,
            dragging: false,
            drag_start_pt: POINT { x: 0, y: 0 },
            drag_start_rect: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            last_dwm_light: None,
            last_dwm_border: None,
            dwm_backdrop_ready: false,
            on_action: None,
            on_pos_saved: None,
        }
    }
}

static TOOLBAR_RT: OnceLock<Mutex<ToolbarRuntime>> = OnceLock::new();

fn rt() -> &'static Mutex<ToolbarRuntime> {
    TOOLBAR_RT.get_or_init(|| Mutex::new(ToolbarRuntime::default()))
}

#[inline]
fn argb_to_colorref(c: u32) -> COLORREF {
    let r = ((c >> 16) & 0xFF) as u8;
    let g = ((c >> 8) & 0xFF) as u8;
    let b = (c & 0xFF) as u8;
    rgb(r, g, b)
}

#[inline]
fn blend_argb(base: u32, over: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let r = (((base >> 16) & 0xFF) as f32 * inv + ((over >> 16) & 0xFF) as f32 * t).round() as u8;
    let g = (((base >> 8) & 0xFF) as f32 * inv + ((over >> 8) & 0xFF) as f32 * t).round() as u8;
    let b = ((base & 0xFF) as f32 * inv + (over & 0xFF) as f32 * t).round() as u8;
    argb(255, r, g, b)
}

/// 必须在主 UI 线程初始化一次，创建悬浮工具栏窗口
pub(crate) unsafe fn init_toolbar_window(
    on_action: ActionCallback,
    on_pos_saved: PosSavedCallback,
) {
    let hinst = GetModuleHandleW(null());
    let cls = to_wide("TongjiaFloatingToolbarV2");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(toolbar_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: cls.as_ptr(),
    };
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        cls.as_ptr(),
        to_wide("TongjiaToolbar").as_ptr(),
        WS_POPUP | WS_CLIPSIBLINGS,
        0,
        0,
        204,
        36,
        null_mut(),
        null_mut(),
        hinst,
        null_mut(),
    );
    if !hwnd.is_null() {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let backdrop = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let mut g = rt().lock().unwrap();
        g.hwnd = hwnd as isize;
        g.on_action = Some(on_action);
        g.on_pos_saved = Some(on_pos_saved);
    }
}

/// 线程安全同步悬浮工具栏状态与显隐（可在任意后台线程调用）
pub(crate) fn sync_toolbar(state: ToolbarState) {
    let hwnd = {
        let mut g = rt().lock().unwrap();
        if g.hwnd == 0 {
            return;
        }
        g.pending_state = Some(state);
        g.hwnd
    };
    unsafe {
        PostMessageW(hwnd as HWND, WM_APP_SYNC_TOOLBAR, 0, 0);
    }
}

/// 极简 6 槽布局：桐家官方 Logo ｜ 语音 · 输入板 · 剪贴板 · 设置 ｜ 中/英
fn compute_layout(dpi: u32) -> (i32, i32, Vec<BtnSlot>, Vec<f32>) {
    let pad_x = dp(5, dpi);
    let pad_y = dp(4, dpi);
    let btn_h = dp(28, dpi);
    let btn_w = dp(28, dpi);
    let logo_w = dp(28, dpi);
    let mode_w = dp(30, dpi);
    let gap = dp(2, dpi);
    let sep_w = dp(9, dpi);

    let mut x = pad_x;
    let top = pad_y;
    let bottom = pad_y + btn_h;
    let mut slots = Vec::with_capacity(6);
    let mut sep_xs = Vec::with_capacity(2);

    // 0. 桐家官方 Logo（左键拖动 / 单击或右键呼出菜单）
    slots.push(BtnSlot {
        action: ToolbarAction::OpenMenu,
        rect: RECT {
            left: x,
            top,
            right: x + logo_w,
            bottom,
        },
    });
    x += logo_w;

    // 分隔线 1
    sep_xs.push(x as f32 + sep_w as f32 * 0.5);
    x += sep_w;

    // 1..4 工具组：语音 · 输入板 · 剪贴板 · 设置
    for (i, action) in [
        ToolbarAction::Voice,
        ToolbarAction::InputPanel,
        ToolbarAction::Clipboard,
        ToolbarAction::Settings,
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            x += gap;
        }
        slots.push(BtnSlot {
            action,
            rect: RECT {
                left: x,
                top,
                right: x + btn_w,
                bottom,
            },
        });
        x += btn_w;
    }

    // 分隔线 2
    sep_xs.push(x as f32 + sep_w as f32 * 0.5);
    x += sep_w;

    // 5. 中 / 英（置于末尾，只显示「中」或「英」）
    slots.push(BtnSlot {
        action: ToolbarAction::ToggleChinese,
        rect: RECT {
            left: x,
            top,
            right: x + mode_w,
            bottom,
        },
    });
    x += mode_w;

    let win_w = x + pad_x;
    let win_h = pad_y * 2 + btn_h;
    (win_w, win_h, slots, sep_xs)
}

unsafe fn monitor_work_and_dpi(pt: Option<POINT>, hwnd: HWND) -> (RECT, u32) {
    let mon = if let Some(p) = pt {
        MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)
    } else {
        let m = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        if m.is_null() {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
        } else {
            m
        }
    };
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    let dpi = if !mon.is_null()
        && GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
        && dpi_x >= 96
    {
        dpi_x
    } else {
        GetDpiForWindow(hwnd).max(96)
    };
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let work = if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
        mi.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    };
    (work, dpi)
}

unsafe fn clamp_to_work(x: i32, y: i32, w: i32, h: i32, work: RECT, dpi: u32) -> (i32, i32) {
    let margin = dp(8, dpi);
    let min_x = work.left + margin;
    let max_x = (work.right - w - margin).max(min_x);
    let min_y = work.top + margin;
    let max_y = (work.bottom - h - margin).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

unsafe fn sync_toolbar_dwm(hwnd: HWND, light: bool, border_col: COLORREF, kick_frame: bool) {
    let border = if light {
        rgb(206, 206, 220)
    } else {
        border_col
    };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR as u32,
        &border as *const COLORREF as *const _,
        std::mem::size_of::<COLORREF>() as u32,
    );
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    let dark_flag: i32 = if light { 0 } else { 1 };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
        &dark_flag as *const i32 as *const _,
        std::mem::size_of::<i32>() as u32,
    );
    let backdrop = DWMSBT_NONE;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        &backdrop as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
    if kick_frame {
        let _ = SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

unsafe fn apply_pending_state(hwnd: HWND) {
    let next = {
        let mut g = rt().lock().unwrap();
        g.pending_state.take()
    };
    let Some(next) = next else {
        return;
    };

    if !next.visible {
        {
            let mut g = rt().lock().unwrap();
            g.state = next;
            g.shown = false;
            g.hover_idx = None;
            g.press_idx = None;
            g.lbtn_down = false;
            g.dragging = false;
        }
        ShowWindow(hwnd, SW_HIDE);
        return;
    }

    let (need_show, need_position, cur_rect) = {
        let g = rt().lock().unwrap();
        if g.shown && g.positioned && g.state == next {
            return;
        }
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        (!g.shown, !g.positioned, wr)
    };

    let probe_pt = if need_position {
        next.saved_pos.map(|(x, y)| POINT { x, y })
    } else {
        Some(POINT {
            x: (cur_rect.left + cur_rect.right) / 2,
            y: (cur_rect.top + cur_rect.bottom) / 2,
        })
    };
    let (work, dpi) = monitor_work_and_dpi(probe_pt, hwnd);
    let (win_w, win_h, slots, sep_xs) = compute_layout(dpi);

    let (pos_x, pos_y) = if need_position {
        let (rx, ry) = next.saved_pos.unwrap_or_else(|| {
            // 默认停靠主屏右下角任务栏上方，错开底部居中语音浮岛
            let dx = work.right - win_w - dp(20, dpi);
            let dy = work.bottom - win_h - dp(54, dpi);
            (dx, dy)
        });
        clamp_to_work(rx, ry, win_w, win_h, work, dpi)
    } else {
        clamp_to_work(cur_rect.left, cur_rect.top, win_w, win_h, work, dpi)
    };

    let theme = Theme::for_accent(next.accent, next.light);
    let (need_dwm_sync, kick_acrylic, size_or_pos_changed, visual_changed) = {
        let mut g = rt().lock().unwrap();
        let kick = !g.dwm_backdrop_ready || g.last_dwm_light != Some(next.light) || need_show;
        let dwm_chg = kick || g.last_dwm_border != Some(theme.dwm_border);
        let sp_chg =
            need_position || need_show || g.win_w != win_w || g.win_h != win_h || g.dpi != dpi;
        let vis_chg = g.state != next || sp_chg;

        g.state = next.clone();
        g.dpi = dpi;
        g.win_w = win_w;
        g.win_h = win_h;
        g.slots = slots;
        g.sep_xs = sep_xs;
        g.positioned = true;
        g.shown = true;
        g.last_dwm_light = Some(next.light);
        g.last_dwm_border = Some(theme.dwm_border);
        g.dwm_backdrop_ready = true;
        (dwm_chg, kick, sp_chg, vis_chg)
    };

    if size_or_pos_changed {
        let mut flags = SWP_NOACTIVATE;
        if need_show {
            flags |= SWP_SHOWWINDOW;
        }
        SetWindowPos(hwnd, HWND_TOPMOST, pos_x, pos_y, win_w, win_h, flags);
    }
    if need_dwm_sync {
        sync_toolbar_dwm(hwnd, next.light, theme.dwm_border, kick_acrylic);
    }
    if visual_changed {
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn make_font(px: i32, weight: i32) -> HFONT {
    let face = to_wide("Microsoft YaHei UI");
    CreateFontW(
        -px,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        face.as_ptr(),
    )
}

unsafe fn make_round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.5);
    let d = r * 2.0;
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    path
}

unsafe fn fill_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
) {
    let path = make_round_rect_path(x, y, w, h, r);
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillPath(g, brush as *mut GpBrush, path);
    GdipDeleteBrush(brush as *mut GpBrush);
    GdipDeletePath(path);
}

unsafe fn stroke_round_rect(
    g: *mut GpGraphics,
    pen: *mut GpPen,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) {
    let path = make_round_rect_path(x, y, w, h, r);
    GdipDrawPath(g, pen, path);
    GdipDeletePath(path);
}

/// 严格按官方 `TONGJIA_LOGO_SVG` (viewBox 0 0 128 128) 三次贝塞尔路径绘制桐家品牌 Logo
unsafe fn draw_tongjia_logo(g: *mut GpGraphics, cx: f32, cy: f32, box_sz: f32, theme: &Theme) {
    let bx = cx - box_sz * 0.5;
    let by = cy - box_sz * 0.5;
    fill_round_rect(g, bx, by, box_sz, box_sz, box_sz * 0.28, theme.brand);

    // 留出与设置页图标一致的内边距（viewBox 128 -> 内部缩放 0.78）
    let inner = box_sz * 0.78;
    let ox = cx - inner * 0.5;
    let oy = cy - inner * 0.5;
    let s = inner / 128.0;
    let px = |u: f32| ox + u * s;
    let py = |v: f32| oy + v * s;

    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);

    // Path 1: 左侧圆润折笔主干 (M21 33 H62 C71.5 33 78 39.5 78 49 V95 ...)
    GdipStartPathFigure(path);
    GdipAddPathLine(path, px(21.0), py(33.0), px(62.0), py(33.0));
    GdipAddPathBezier(
        path,
        px(62.0), py(33.0),
        px(71.5), py(33.0),
        px(78.0), py(39.5),
        px(78.0), py(49.0),
    );
    GdipAddPathLine(path, px(78.0), py(49.0), px(78.0), py(95.0));
    GdipAddPathBezier(
        path,
        px(78.0), py(95.0),
        px(78.0), py(100.8),
        px(73.3), py(105.5),
        px(67.5), py(105.5),
    );
    GdipAddPathBezier(
        path,
        px(67.5), py(105.5),
        px(61.7), py(105.5),
        px(57.0), py(100.8),
        px(57.0), py(95.0),
    );
    GdipAddPathLine(path, px(57.0), py(95.0), px(57.0), py(60.0));
    GdipAddPathBezier(
        path,
        px(57.0), py(60.0),
        px(57.0), py(55.6),
        px(53.8), py(53.0),
        px(49.5), py(53.0),
    );
    GdipAddPathLine(path, px(49.5), py(53.0), px(21.0), py(53.0));
    GdipAddPathBezier(
        path,
        px(21.0), py(53.0),
        px(15.2), py(53.0),
        px(10.5), py(48.3),
        px(10.5), py(42.5),
    );
    GdipAddPathBezier(
        path,
        px(10.5), py(42.5),
        px(10.5), py(36.7),
        px(15.2), py(33.0),
        px(21.0), py(33.0),
    );
    GdipClosePathFigure(path);

    // Path 2: 右侧桐叶嫩芽 (M83 68 C78 58 83.5 39 102 31 ...)
    GdipStartPathFigure(path);
    GdipAddPathBezier(
        path,
        px(83.0), py(68.0),
        px(78.0), py(58.0),
        px(83.5), py(39.0),
        px(102.0), py(31.0),
    );
    GdipAddPathBezier(
        path,
        px(102.0), py(31.0),
        px(111.0), py(27.5),
        px(116.5), py(29.0),
        px(116.8), py(34.5),
    );
    GdipAddPathBezier(
        path,
        px(116.8), py(34.5),
        px(117.5), py(48.5),
        px(110.5), py(65.0),
        px(95.5), py(70.0),
    );
    GdipAddPathBezier(
        path,
        px(95.5), py(70.0),
        px(89.0), py(72.0),
        px(85.2), py(71.5),
        px(83.0), py(68.0),
    );
    GdipClosePathFigure(path);

    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(argb(255, 255, 255, 255), &mut brush);
    GdipFillPath(g, brush as *mut GpBrush, path);
    GdipDeleteBrush(brush as *mut GpBrush);
    GdipDeletePath(path);
}

/// 绘制工具组 14dp 精致圆端线框图标
unsafe fn draw_tool_icon(
    g: *mut GpGraphics,
    action: ToolbarAction,
    cx: f32,
    cy: f32,
    s: f32,
    color: u32,
) {
    let mut pen: *mut GpPen = null_mut();
    let stroke = (s * 0.105).clamp(1.25, 1.85);
    GdipCreatePen1(color, stroke, UnitPixel, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipSetPenLineJoin(pen, LineJoinRound);

    match action {
        ToolbarAction::Voice => {
            let mw = s * 0.30;
            let mh = s * 0.48;
            stroke_round_rect(g, pen, cx - mw * 0.5, cy - s * 0.38, mw, mh, mw * 0.5);
            let ar = s * 0.29;
            GdipDrawArc(g, pen, cx - ar, cy - s * 0.24, ar * 2.0, ar * 1.85, 10.0, 160.0);
            GdipDrawLine(g, pen, cx, cy + s * 0.26, cx, cy + s * 0.39);
            GdipDrawLine(g, pen, cx - s * 0.16, cy + s * 0.39, cx + s * 0.16, cy + s * 0.39);
        }
        ToolbarAction::InputPanel => {
            let cell = s * 0.30;
            let gap = s * 0.12;
            let r = s * 0.09;
            let x0 = cx - cell - gap * 0.5;
            let x1 = cx + gap * 0.5;
            let y0 = cy - cell - gap * 0.5;
            let y1 = cy + gap * 0.5;
            stroke_round_rect(g, pen, x0, y0, cell, cell, r);
            stroke_round_rect(g, pen, x1, y0, cell, cell, r);
            stroke_round_rect(g, pen, x0, y1, cell, cell, r);
            stroke_round_rect(g, pen, x1, y1, cell, cell, r);
        }
        ToolbarAction::Clipboard => {
            let w = s * 0.64;
            let h = s * 0.72;
            stroke_round_rect(g, pen, cx - w * 0.5, cy - h * 0.42, w, h, s * 0.14);
            let cw = s * 0.30;
            let ch = s * 0.16;
            stroke_round_rect(g, pen, cx - cw * 0.5, cy - h * 0.52, cw, ch, s * 0.07);
            GdipDrawLine(g, pen, cx - s * 0.14, cy + s * 0.01, cx + s * 0.14, cy + s * 0.01);
            GdipDrawLine(g, pen, cx - s * 0.14, cy + s * 0.19, cx + s * 0.08, cy + s * 0.19);
        }
        ToolbarAction::Settings => {
            let y1 = cy - s * 0.18;
            let y2 = cy + s * 0.18;
            let k1 = cx - s * 0.12;
            let k2 = cx + s * 0.14;
            let kr = s * 0.135;
            GdipDrawLine(g, pen, cx - s * 0.36, y1, k1 - kr, y1);
            GdipDrawLine(g, pen, k1 + kr, y1, cx + s * 0.36, y1);
            GdipDrawEllipse(g, pen, k1 - kr, y1 - kr, kr * 2.0, kr * 2.0);
            GdipDrawLine(g, pen, cx - s * 0.36, y2, k2 - kr, y2);
            GdipDrawLine(g, pen, k2 + kr, y2, cx + s * 0.36, y2);
            GdipDrawEllipse(g, pen, k2 - kr, y2 - kr, kr * 2.0, kr * 2.0);
        }
        _ => {}
    }

    GdipDeletePen(pen);
}

unsafe fn paint_toolbar(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let (dpi, state, slots, sep_xs, hover_idx, press_idx) = {
        let g = rt().lock().unwrap();
        (
            g.dpi.max(96),
            g.state.clone(),
            g.slots.clone(),
            g.sep_xs.clone(),
            g.hover_idx,
            g.press_idx,
        )
    };
    let theme = Theme::for_accent(state.accent, state.light);

    let mem_dc = CreateCompatibleDC(hdc);
    let mut dib_bits: *mut std::ffi::c_void = null_mut();
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut dib_bits, null_mut(), 0);
    let bmp = if !dib.is_null() {
        dib
    } else {
        CreateCompatibleBitmap(hdc, w, h)
    };
    let old_bmp = SelectObject(mem_dc, bmp as _);

    let mut gp: *mut GpGraphics = null_mut();
    GdipCreateFromHDC(mem_dc, &mut gp);
    GdipSetSmoothingMode(gp, SmoothingModeAntiAlias);

    // 1. 毛玻璃基准底面
    fill_round_rect(gp, 0.0, 0.0, w as f32, h as f32, 0.5, theme.surface);

    // 2. 分组极细竖向分隔线
    let sep_top = dp(10, dpi) as f32;
    let sep_bot = (h - dp(10, dpi)) as f32;
    for sx in sep_xs {
        let mut spen: *mut GpPen = null_mut();
        GdipCreatePen1(theme.hairline, 1.0, UnitPixel, &mut spen);
        GdipDrawLine(gp, spen, sx, sep_top, sx, sep_bot);
        GdipDeletePen(spen);
    }

    let f_mode = make_font(dp(13, dpi), FW_BOLD as i32);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    let r_btn = (dp(7, dpi) as f32) + 0.5;
    let icon_sz = dp(14, dpi) as f32;
    let logo_sz = dp(21, dpi) as f32;
    let soft_active_bg = if state.light {
        blend_argb(theme.surface, theme.brand, 0.14)
    } else {
        blend_argb(theme.surface, theme.brand, 0.25)
    };
    let press_bg = if state.light {
        blend_argb(theme.surface, theme.brand, 0.22)
    } else {
        blend_argb(theme.surface, theme.brand, 0.34)
    };
    let brand_text_col = argb_to_colorref(theme.brand_strong);

    // 3. 渲染全部按钮槽位
    for (idx, slot) in slots.iter().enumerate() {
        let r = slot.rect;
        let rw = (r.right - r.left) as f32;
        let rh = (r.bottom - r.top) as f32;
        let cx = (r.left + r.right) as f32 * 0.5;
        let cy = (r.top + r.bottom) as f32 * 0.5;
        let is_hover = hover_idx == Some(idx);
        let is_press = press_idx == Some(idx);

        match slot.action {
            ToolbarAction::OpenMenu => {
                if is_press {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, press_bg);
                } else if is_hover {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, theme.hover_bg);
                }
                draw_tongjia_logo(gp, cx, cy, logo_sz, &theme);
            }
            ToolbarAction::Voice => {
                let recording = state.voice_recording;
                if recording {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, theme.brand);
                } else if is_press {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, press_bg);
                } else if is_hover {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, theme.hover_bg);
                }
                let icol = if recording {
                    argb(255, 255, 255, 255)
                } else if is_hover {
                    theme.brand_strong
                } else {
                    theme.text_dim_argb
                };
                draw_tool_icon(gp, ToolbarAction::Voice, cx, cy, icon_sz, icol);
            }
            ToolbarAction::InputPanel | ToolbarAction::Clipboard | ToolbarAction::Settings => {
                if is_press {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, press_bg);
                } else if is_hover {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, theme.hover_bg);
                }
                let icol = if is_hover {
                    theme.brand_strong
                } else {
                    theme.text_dim_argb
                };
                draw_tool_icon(gp, slot.action, cx, cy, icon_sz, icol);
            }
            ToolbarAction::ToggleChinese => {
                let is_cn = state.chinese;
                let bg = if is_press {
                    Some(press_bg)
                } else if is_hover {
                    Some(theme.hover_bg)
                } else if is_cn {
                    Some(soft_active_bg)
                } else {
                    None
                };
                if let Some(c) = bg {
                    fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_btn, c);
                }
                let text = if is_cn { "中" } else { "英" };
                let tcol = if is_cn || is_hover {
                    brand_text_col
                } else {
                    theme.text
                };
                let old_f = SelectObject(mem_dc, f_mode as _);
                SetTextColor(mem_dc, tcol);
                let mut tr = r;
                let mut tw: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(
                    mem_dc,
                    tw.as_mut_ptr(),
                    tw.len() as i32,
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(mem_dc, old_f);
            }
        }
    }

    // 4. 柔和内缘细描边（纯色模式，无毛玻璃白框）
    if w > 8 && h > 8 {
        let mut rim_pen: *mut GpPen = null_mut();
        GdipCreatePen1(theme.hairline, 1.0, UnitPixel, &mut rim_pen);
        stroke_round_rect(
            gp,
            rim_pen,
            0.5,
            0.5,
            (w - 1) as f32,
            (h - 1) as f32,
            (dp(7, dpi) as f32) + 0.5,
        );
        GdipDeletePen(rim_pen);
    }

    DeleteObject(f_mode as _);
    GdipDeleteGraphics(gp);

    // 5. 纯色实底（全像素 Alpha=0xFF，ClearType 文字与图标 100% 锐利）
    GdiFlush();
    if !dib_bits.is_null() {
        apply_solid_premul_alpha(dib_bits as *mut u32, w, h, 1.0);
    }

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(bmp as _);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

fn hit_test_slot(x: i32, y: i32) -> Option<usize> {
    let g = rt().lock().unwrap();
    hit_test_slot_locked(&g, x, y)
}

fn hit_test_slot_locked(g: &ToolbarRuntime, x: i32, y: i32) -> Option<usize> {
    for (idx, slot) in g.slots.iter().enumerate() {
        if x >= slot.rect.left
            && x <= slot.rect.right
            && y >= slot.rect.top
            && y <= slot.rect.bottom
        {
            return Some(idx);
        }
    }
    None
}

unsafe extern "system" fn toolbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_APP_SYNC_TOOLBAR => {
            apply_pending_state(hwnd);
            0
        }
        WM_SETCURSOR => {
            let (dragging, has_hover) = {
                let g = rt().lock().unwrap();
                (g.dragging, g.hover_idx.is_some())
            };
            let cur = if dragging {
                IDC_SIZEALL
            } else if has_hover {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            SetCursor(LoadCursorW(null_mut(), cur));
            1
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;

            let (is_pressed, start_pt, start_rect, was_dragging) = {
                let g = rt().lock().unwrap();
                (g.lbtn_down || g.dragging, g.drag_start_pt, g.drag_start_rect, g.dragging)
            };

            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);

            if is_pressed {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                let dx = pt.x - start_pt.x;
                let dy = pt.y - start_pt.y;
                if was_dragging || dx.abs() >= 4 || dy.abs() >= 4 {
                    let (work, dpi) = monitor_work_and_dpi(Some(pt), hwnd);
                    let (win_w, win_h, slots, sep_xs) = compute_layout(dpi);
                    let (nx, ny) = clamp_to_work(
                        start_rect.left + dx,
                        start_rect.top + dy,
                        win_w,
                        win_h,
                        work,
                        dpi,
                    );
                    let dpi_changed = {
                        let mut g = rt().lock().unwrap();
                        let chg = g.dpi != dpi;
                        g.dragging = true;
                        g.hover_idx = None;
                        g.dpi = dpi;
                        g.win_w = win_w;
                        g.win_h = win_h;
                        g.slots = slots;
                        g.sep_xs = sep_xs;
                        chg
                    };
                    let flags = if dpi_changed {
                        SWP_NOZORDER | SWP_NOACTIVATE
                    } else {
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
                    };
                    SetWindowPos(hwnd, null_mut(), nx, ny, win_w, win_h, flags);
                    if dpi_changed || !was_dragging {
                        InvalidateRect(hwnd, null(), 0);
                    }
                    return 0;
                }
            }

            let hit = hit_test_slot(x, y);
            let changed = {
                let mut g = rt().lock().unwrap();
                let c = g.hover_idx != hit;
                g.hover_idx = hit;
                c
            };
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = {
                let mut g = rt().lock().unwrap();
                let c = g.hover_idx.is_some();
                g.hover_idx = None;
                c
            };
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut pt: POINT = std::mem::zeroed();
            let mut wr: RECT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            GetWindowRect(hwnd, &mut wr);
            let hit = hit_test_slot(x, y);
            {
                let mut g = rt().lock().unwrap();
                g.press_idx = hit;
                g.lbtn_down = true;
                g.dragging = false;
                g.drag_start_pt = pt;
                g.drag_start_rect = wr;
            }
            SetCapture(hwnd);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;

            // 必须先取出并清空点击/拖拽状态，再调用 ReleaseCapture()！
            // 否则 ReleaseCapture() 同步派发 WM_CAPTURECHANGED 会把 press_idx 与 dragging 清空导致点击彻底失效。
            let (was_dragging, action_opt, on_action, on_pos_saved) = {
                let mut g = rt().lock().unwrap();
                let wd = g.dragging;
                let pidx = g.press_idx.take();
                g.lbtn_down = false;
                g.dragging = false;
                let act = if !wd {
                    let up_hit = hit_test_slot_locked(&g, x, y);
                    let chosen = match (pidx, up_hit) {
                        (Some(a), Some(b)) if a == b => Some(a),
                        (None, Some(b)) => Some(b),
                        _ => None,
                    };
                    chosen.and_then(|i| g.slots.get(i)).map(|s| s.action)
                } else {
                    None
                };
                (wd, act, g.on_action.clone(), g.on_pos_saved.clone())
            };

            let _ = ReleaseCapture();
            InvalidateRect(hwnd, null(), 0);

            if was_dragging {
                let mut wr: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut wr);
                if let Some(cb) = on_pos_saved {
                    cb(wr.left, wr.top);
                }
            } else if let (Some(action), Some(cb)) = (action_opt, on_action) {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                cb(action, pt.x, pt.y);
            }
            0
        }
        WM_CAPTURECHANGED => {
            let need_repaint = {
                let mut g = rt().lock().unwrap();
                if g.dragging || g.press_idx.is_some() || g.lbtn_down {
                    g.dragging = false;
                    g.press_idx = None;
                    g.lbtn_down = false;
                    true
                } else {
                    false
                }
            };
            if need_repaint {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_RBUTTONDOWN => 0,
        WM_RBUTTONUP => {
            let cb = { rt().lock().unwrap().on_action.clone() };
            if let Some(f) = cb {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                f(ToolbarAction::OpenMenu, pt.x, pt.y);
            }
            0
        }
        WM_PAINT => {
            paint_toolbar(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, UnregisterClassW};

    #[test]
    fn toolbar_layout_order_and_click_survives_release_capture() {
        let (_, _, slots, _) = compute_layout(96);
        let actions: Vec<ToolbarAction> = slots.iter().map(|s| s.action).collect();
        assert_eq!(
            actions,
            vec![
                ToolbarAction::OpenMenu,
                ToolbarAction::Voice,
                ToolbarAction::InputPanel,
                ToolbarAction::Clipboard,
                ToolbarAction::Settings,
                ToolbarAction::ToggleChinese,
            ]
        );

        let fired: Arc<StdMutex<Vec<ToolbarAction>>> = Arc::new(StdMutex::new(Vec::new()));
        let fired_cb = Arc::clone(&fired);
        unsafe {
            let hinst = GetModuleHandleW(null());
            let cls = to_wide("TongjiaToolbarClickTestV1");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(toolbar_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                cls.as_ptr(),
                to_wide("tb_test").as_ptr(),
                WS_POPUP,
                0,
                0,
                220,
                36,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            );
            assert!(!hwnd.is_null());

            let prev_slots;
            let prev_cb;
            {
                let mut g = rt().lock().unwrap();
                prev_slots = std::mem::replace(&mut g.slots, slots.clone());
                prev_cb = g.on_action.replace(Arc::new(move |act, _, _| {
                    fired_cb.lock().unwrap().push(act);
                }));
            }

            // 模拟点击每一个按钮（WM_LBUTTONDOWN -> SetCapture -> WM_LBUTTONUP -> ReleaseCapture）
            for slot in &slots {
                let cx = (slot.rect.left + slot.rect.right) / 2;
                let cy = (slot.rect.top + slot.rect.bottom) / 2;
                let lp = ((cy as u32 & 0xFFFF) << 16 | (cx as u32 & 0xFFFF)) as isize;
                toolbar_wnd_proc(hwnd, WM_LBUTTONDOWN, 0, lp);
                toolbar_wnd_proc(hwnd, WM_LBUTTONUP, 0, lp);
            }

            {
                let mut g = rt().lock().unwrap();
                g.slots = prev_slots;
                g.on_action = prev_cb;
            }
            DestroyWindow(hwnd);
            UnregisterClassW(cls.as_ptr(), hinst);
        }

        assert_eq!(*fired.lock().unwrap(), actions);
    }
}
