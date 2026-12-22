//! 桐家输入法 · Win11 现代圆角纯色自绘右键菜单
//! - 同时服务于「候选窗右键菜单」「右下角任务栏图标右键菜单」与「悬浮工具栏右键菜单」
//! - 全程 WS_EX_NOACTIVATE（绝不抢走宿主输入框焦点，候选窗稳固不闪退）
//! - Win11 原生圆角 + 纯色实底 + 柔和边框 + DirectWrite 锐利文字
//! - 支持顶部横向快捷状态格（中/英 · 简/繁 · 标点）、右侧迷你胶囊开关 Toggle、圆端矢量图标与 5 色主题联动

use crate::{apply_solid_premul_alpha, argb, dp, rgb, to_wide, Theme};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::PCWSTR as WinPcwstr;
use windows::Win32::Foundation::RECT as WinRect;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC as WinHdc;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, GdiFlush, GetMonitorInfoW, GetTextExtentPoint32W,
    InvalidateRect, MonitorFromPoint, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CENTER, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawArc, GdipDrawEllipse, GdipDrawLine, GdipDrawPath, GdipFillEllipse,
    GdipFillPath, GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetSmoothingMode,
    GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill, LineCapRound, LineJoinRound,
    SmoothingModeAntiAlias, UnitPixel,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_LBUTTON,
    VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, GetWindowRect, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_APP,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const DWMWCP_ROUND: u32 = 2;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMSBT_NONE: u32 = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_SHOW_MENU: u32 = WM_APP + 21;
const WM_APP_HIDE_MENU: u32 = WM_APP + 22;
const TIMER_DISMISS_ID: usize = 201;

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum MenuIcon {
    None,
    Check,
    Pin,
    Unpin,
    Forget,
    Block,
    Punct,
    Snippets,
    Dict,
    Settings,
    Toolbar,
    Voice,
    Panel,
    Clipboard,
    User,
    Info,
}

#[derive(Clone)]
pub(crate) struct QuickTile {
    pub id: u32,
    pub glyph: String,
    pub caption: String,
    pub active: bool,
}

#[derive(Clone)]
pub(crate) enum MenuEntry {
    QuickRow(Vec<QuickTile>),
    Item {
        id: u32,
        label: String,
        shortcut: String,
        icon: MenuIcon,
        danger: bool,
        checked: bool,
        toggle: Option<bool>,
    },
    Separator,
}

pub(crate) struct MenuRequest {
    pub x: i32,
    pub y: i32,
    pub prefer_above: bool,
    pub accent: u8,
    pub light: bool,
    pub entries: Vec<MenuEntry>,
    pub on_pick: Arc<dyn Fn(u32) + Send + Sync>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitKey {
    Row(usize),
    Tile(usize, usize),
}

struct HitZone {
    key: HitKey,
    cmd_id: u32,
    rect: RECT,
}

struct MenuRuntime {
    hwnd: isize,
    visible: bool,
    hover_key: Option<HitKey>,
    dpi: u32,
    accent: u8,
    light: bool,
    last_dwm_light: Option<bool>,
    dwm_backdrop_ready: bool,
    entries: Vec<MenuEntry>,
    hits: Vec<HitZone>,
    sep_ys: Vec<f32>,
    on_pick: Option<Arc<dyn Fn(u32) + Send + Sync>>,
    pending_show: Option<MenuRequest>,
    prev_lbtn_down: bool,
    prev_rbtn_down: bool,
    prev_esc_down: bool,
}

impl Default for MenuRuntime {
    fn default() -> Self {
        Self {
            hwnd: 0,
            visible: false,
            hover_key: None,
            dpi: 96,
            accent: 0,
            light: true,
            last_dwm_light: None,
            dwm_backdrop_ready: false,
            entries: Vec::new(),
            hits: Vec::new(),
            sep_ys: Vec::new(),
            on_pick: None,
            pending_show: None,
            prev_lbtn_down: false,
            prev_rbtn_down: false,
            prev_esc_down: false,
        }
    }
}

static MENU_RT: OnceLock<Mutex<MenuRuntime>> = OnceLock::new();

fn rt() -> &'static Mutex<MenuRuntime> {
    MENU_RT.get_or_init(|| Mutex::new(MenuRuntime::default()))
}

#[derive(Clone, Copy)]
enum MenuTextStyle {
    Label,
    LabelBold,
    Shortcut,
    TileGlyph,
    TileCap,
}

#[derive(Clone, Copy)]
enum MenuTextAlign {
    Left,
    Center,
    Right,
}

struct MenuTextCmd {
    text: String,
    rect: RECT,
    color: COLORREF,
    style: MenuTextStyle,
    align: MenuTextAlign,
}

struct MenuD2dRenderer {
    _d2d_factory: ID2D1Factory,
    dc_target: ID2D1DCRenderTarget,
    dw_factory: IDWriteFactory,
    dpi: u32,
    f_label: IDWriteTextFormat,
    f_label_bold: IDWriteTextFormat,
    f_short: IDWriteTextFormat,
    f_tile_glyph: IDWriteTextFormat,
    f_tile_cap: IDWriteTextFormat,
}

thread_local! {
    static MENU_D2D: RefCell<Option<MenuD2dRenderer>> = const { RefCell::new(None) };
}

impl MenuD2dRenderer {
    unsafe fn make_fmt(
        dw: &IDWriteFactory,
        weight: DWRITE_FONT_WEIGHT,
        px: f32,
    ) -> Option<IDWriteTextFormat> {
        let face = to_wide("Microsoft YaHei UI");
        let locale = to_wide("zh-CN");
        let fmt = dw
            .CreateTextFormat(
                WinPcwstr(face.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px.max(8.0),
                WinPcwstr(locale.as_ptr()),
            )
            .ok()?;
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Some(fmt)
    }

    unsafe fn build_formats(
        dw: &IDWriteFactory,
        dpi: u32,
    ) -> Option<(
        IDWriteTextFormat,
        IDWriteTextFormat,
        IDWriteTextFormat,
        IDWriteTextFormat,
        IDWriteTextFormat,
    )> {
        let scale = 0.94f32;
        Some((
            Self::make_fmt(dw, DWRITE_FONT_WEIGHT_NORMAL, dp(13, dpi) as f32 * scale)?,
            Self::make_fmt(dw, DWRITE_FONT_WEIGHT_SEMI_BOLD, dp(13, dpi) as f32 * scale)?,
            Self::make_fmt(dw, DWRITE_FONT_WEIGHT_NORMAL, dp(11, dpi) as f32 * scale)?,
            Self::make_fmt(dw, DWRITE_FONT_WEIGHT_SEMI_BOLD, dp(14, dpi) as f32 * scale)?,
            Self::make_fmt(dw, DWRITE_FONT_WEIGHT_NORMAL, dp(10, dpi) as f32 * scale)?,
        ))
    }

    unsafe fn create(dpi: u32) -> Option<Self> {
        let d2d_factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let dc_target = d2d_factory.CreateDCRenderTarget(&props).ok()?;
        let dw_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let (f_label, f_label_bold, f_short, f_tile_glyph, f_tile_cap) =
            Self::build_formats(&dw_factory, dpi)?;
        Some(Self {
            _d2d_factory: d2d_factory,
            dc_target,
            dw_factory,
            dpi,
            f_label,
            f_label_bold,
            f_short,
            f_tile_glyph,
            f_tile_cap,
        })
    }

    unsafe fn ensure_dpi(&mut self, dpi: u32) {
        if self.dpi != dpi {
            if let Some((a, b, c, d, e)) = Self::build_formats(&self.dw_factory, dpi) {
                self.f_label = a;
                self.f_label_bold = b;
                self.f_short = c;
                self.f_tile_glyph = d;
                self.f_tile_cap = e;
                self.dpi = dpi;
            }
        }
    }

    unsafe fn draw_all(&mut self, mem_dc: HDC, w: i32, h: i32, dpi: u32, cmds: &[MenuTextCmd]) -> bool {
        if cmds.is_empty() {
            return true;
        }
        self.ensure_dpi(dpi);
        let sub_rc = WinRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        if self
            .dc_target
            .BindDC(WinHdc(mem_dc as *mut _), &sub_rc)
            .is_err()
        {
            return false;
        }
        self.dc_target.BeginDraw();
        self.dc_target
            .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        for cmd in cmds {
            let fmt = match cmd.style {
                MenuTextStyle::Label => &self.f_label,
                MenuTextStyle::LabelBold => &self.f_label_bold,
                MenuTextStyle::Shortcut => &self.f_short,
                MenuTextStyle::TileGlyph => &self.f_tile_glyph,
                MenuTextStyle::TileCap => &self.f_tile_cap,
            };
            let align = match cmd.align {
                MenuTextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                MenuTextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                MenuTextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            };
            let _ = fmt.SetTextAlignment(align);
            let r = (cmd.color & 0xFF) as f32 / 255.0;
            let g = ((cmd.color >> 8) & 0xFF) as f32 / 255.0;
            let b = ((cmd.color >> 16) & 0xFF) as f32 / 255.0;
            if let Ok(brush) = self
                .dc_target
                .CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a: 1.0 }, None)
            {
                let wide: Vec<u16> = cmd.text.encode_utf16().collect();
                let lrc = D2D_RECT_F {
                    left: cmd.rect.left as f32,
                    top: cmd.rect.top as f32,
                    right: cmd.rect.right as f32,
                    bottom: cmd.rect.bottom as f32,
                };
                self.dc_target.DrawText(
                    &wide,
                    fmt,
                    &lrc,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        self.dc_target.EndDraw(None, None).is_ok()
    }
}

/// 顶栏「中文标点 / 英文标点」按钮几何居中矢量图标（解决全角 `。，` 字体偏左下角偏移）
unsafe fn draw_quick_punct_glyph(g: *mut GpGraphics, r: RECT, dpi: u32, chinese: bool, color: u32) {
    let cx = (r.left + r.right) as f32 * 0.5;
    let cy = (r.top + r.bottom) as f32 * 0.5;
    let s = dp(13, dpi) as f32;
    let stroke = (s * 0.135).clamp(1.35, 2.0);
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, stroke, UnitPixel, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipSetPenLineJoin(pen, LineJoinRound);
    if chinese {
        // 左侧空心中文句号 `。` + 右侧实心圆润逗号 `，`（严格水平垂直居中）
        let r_o = s * 0.21;
        let ox = cx - s * 0.30;
        let oy = cy + s * 0.02;
        GdipDrawEllipse(g, pen, ox - r_o, oy - r_o, r_o * 2.0, r_o * 2.0);
        let kx = cx + s * 0.28;
        let ky = cy - s * 0.04;
        fill_dot(g, kx, ky, (s * 0.115).max(1.3), color);
        GdipDrawLine(g, pen, kx + s * 0.02, ky + s * 0.04, kx - s * 0.12, ky + s * 0.27);
    } else {
        // 左侧实心英文句点 `.` + 右侧逗号 `,`
        let dx = cx - s * 0.22;
        let dy = cy + s * 0.10;
        fill_dot(g, dx, dy, (s * 0.115).max(1.3), color);
        let kx = cx + s * 0.22;
        let ky = cy + s * 0.04;
        fill_dot(g, kx, ky, (s * 0.11).max(1.2), color);
        GdipDrawLine(g, pen, kx + s * 0.01, ky + s * 0.04, kx - s * 0.10, ky + s * 0.24);
    }
    GdipDeletePen(pen);
}

#[inline]
fn colorref_to_argb(c: COLORREF) -> u32 {
    let r = (c & 0xFF) as u8;
    let g = ((c >> 8) & 0xFF) as u8;
    let b = ((c >> 16) & 0xFF) as u8;
    argb(255, r, g, b)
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

/// 必须在主 UI 线程初始化一次，创建隐藏的现代圆角毛玻璃自绘右键菜单窗口
pub(crate) unsafe fn init_popup_menu_window() {
    let hinst = GetModuleHandleW(null());
    let cls = to_wide("TongjiaModernPopupMenuV1");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(menu_wnd_proc),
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
        to_wide("TongjiaMenu").as_ptr(),
        WS_POPUP | WS_CLIPSIBLINGS,
        0,
        0,
        220,
        160,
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
        rt().lock().unwrap().hwnd = hwnd as isize;
    }
}

/// 线程安全弹出自定义现代圆角毛玻璃菜单（可由 UI 线程或 IPC 后台线程调用）
pub(crate) fn show_popup_menu(req: MenuRequest) {
    let hwnd = {
        let mut guard = rt().lock().unwrap();
        let h = guard.hwnd;
        guard.pending_show = Some(req);
        h
    };
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_SHOW_MENU, 0, 0);
        }
    }
}

/// 线程安全关闭自定义菜单（如焦点彻底切换或候选窗关闭时调用）
pub(crate) fn hide_popup_menu() {
    let hwnd = {
        let guard = rt().lock().unwrap();
        if !guard.visible {
            return;
        }
        guard.hwnd
    };
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_HIDE_MENU, 0, 0);
        }
    }
}

unsafe fn sync_menu_dwm_glass(hwnd: HWND, light: bool, border_col: COLORREF, kick_frame: bool) {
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
        ANTIALIASED_QUALITY as u32,
        0,
        face.as_ptr(),
    )
}

unsafe fn measure_w(hdc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let old = SelectObject(hdc, font as _);
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut sz = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, w.as_ptr(), w.len() as i32, &mut sz);
    SelectObject(hdc, old);
    sz.cx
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

unsafe fn fill_dot(g: *mut GpGraphics, cx: f32, cy: f32, r: f32, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillEllipse(g, brush as *mut GpBrush, cx - r, cy - r, r * 2.0, r * 2.0);
    GdipDeleteBrush(brush as *mut GpBrush);
}

/// 精致 Win11 Fluent 圆端抗锯齿 14dp 矢量线框图标
unsafe fn draw_menu_icon(g: *mut GpGraphics, icon: MenuIcon, cx: f32, cy: f32, s: f32, color: u32) {
    if icon == MenuIcon::None {
        return;
    }
    let mut pen: *mut GpPen = null_mut();
    let stroke = (s * 0.105).clamp(1.25, 1.85);
    GdipCreatePen1(color, stroke, UnitPixel, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipSetPenLineJoin(pen, LineJoinRound);

    match icon {
        MenuIcon::Check => {
            GdipDrawLine(g, pen, cx - s * 0.30, cy + s * 0.02, cx - s * 0.07, cy + s * 0.26);
            GdipDrawLine(g, pen, cx - s * 0.07, cy + s * 0.26, cx + s * 0.34, cy - s * 0.24);
        }
        MenuIcon::Pin => {
            GdipDrawLine(g, pen, cx - s * 0.30, cy - s * 0.32, cx + s * 0.30, cy - s * 0.32);
            GdipDrawLine(g, pen, cx, cy - s * 0.12, cx, cy + s * 0.34);
            GdipDrawLine(g, pen, cx - s * 0.22, cy + s * 0.10, cx, cy - s * 0.14);
            GdipDrawLine(g, pen, cx + s * 0.22, cy + s * 0.10, cx, cy - s * 0.14);
        }
        MenuIcon::Unpin => {
            GdipDrawLine(g, pen, cx - s * 0.28, cy - s * 0.30, cx + s * 0.28, cy - s * 0.30);
            GdipDrawLine(g, pen, cx, cy - s * 0.10, cx, cy + s * 0.32);
            GdipDrawLine(g, pen, cx - s * 0.34, cy - s * 0.34, cx + s * 0.34, cy + s * 0.34);
        }
        MenuIcon::Forget => {
            GdipDrawLine(g, pen, cx - s * 0.28, cy - s * 0.06, cx + s * 0.26, cy - s * 0.06);
            GdipDrawLine(g, pen, cx - s * 0.28, cy - s * 0.06, cx - s * 0.08, cy - s * 0.26);
            GdipDrawLine(g, pen, cx - s * 0.28, cy - s * 0.06, cx - s * 0.08, cy + s * 0.14);
            GdipDrawLine(g, pen, cx + s * 0.26, cy - s * 0.06, cx + s * 0.26, cy + s * 0.26);
            GdipDrawLine(g, pen, cx - s * 0.02, cy + s * 0.26, cx + s * 0.26, cy + s * 0.26);
        }
        MenuIcon::Block => {
            let r = s * 0.34;
            GdipDrawEllipse(g, pen, cx - r, cy - r, r * 2.0, r * 2.0);
            let d = r * 0.66;
            GdipDrawLine(g, pen, cx - d, cy - d, cx + d, cy + d);
        }
        MenuIcon::Punct => {
            let r_dot = s * 0.17;
            GdipDrawEllipse(
                g,
                pen,
                cx - s * 0.34,
                cy - s * 0.12,
                r_dot * 2.0,
                r_dot * 2.0,
            );
            fill_dot(g, cx + s * 0.24, cy - s * 0.02, s * 0.095, color);
            GdipDrawLine(
                g,
                pen,
                cx + s * 0.26,
                cy + s * 0.05,
                cx + s * 0.14,
                cy + s * 0.28,
            );
        }
        MenuIcon::Toolbar => {
            // 精致悬浮胶囊条图标：圆角胶囊外框 + 内部三个微型控件点
            let w = s * 0.84;
            let h = s * 0.44;
            stroke_round_rect(g, pen, cx - w * 0.5, cy - h * 0.5, w, h, h * 0.5);
            let dr = (s * 0.065).max(0.9);
            fill_dot(g, cx - s * 0.20, cy, dr, color);
            fill_dot(g, cx, cy, dr, color);
            fill_dot(g, cx + s * 0.20, cy, dr, color);
        }
        MenuIcon::Voice => {
            // 精致麦克风线框图标
            let mw = s * 0.30;
            let mh = s * 0.48;
            stroke_round_rect(g, pen, cx - mw * 0.5, cy - s * 0.38, mw, mh, mw * 0.5);
            let ar = s * 0.29;
            GdipDrawArc(g, pen, cx - ar, cy - s * 0.24, ar * 2.0, ar * 1.85, 10.0, 160.0);
            GdipDrawLine(g, pen, cx, cy + s * 0.26, cx, cy + s * 0.39);
            GdipDrawLine(g, pen, cx - s * 0.16, cy + s * 0.39, cx + s * 0.16, cy + s * 0.39);
        }
        MenuIcon::Panel => {
            // 精致四宫格输入板图标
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
        MenuIcon::Clipboard => {
            // 精致独立剪贴板图标（顶部夹扣 + 纸板 + 两行短线）
            let w = s * 0.64;
            let h = s * 0.72;
            stroke_round_rect(g, pen, cx - w * 0.5, cy - h * 0.42, w, h, s * 0.14);
            let cw = s * 0.30;
            let ch = s * 0.16;
            stroke_round_rect(g, pen, cx - cw * 0.5, cy - h * 0.52, cw, ch, s * 0.07);
            GdipDrawLine(g, pen, cx - s * 0.14, cy + s * 0.01, cx + s * 0.14, cy + s * 0.01);
            GdipDrawLine(g, pen, cx - s * 0.14, cy + s * 0.19, cx + s * 0.08, cy + s * 0.19);
        }
        MenuIcon::User => {
            // 精致个人中心头像图标
            let hr = s * 0.18;
            GdipDrawEllipse(g, pen, cx - hr, cy - s * 0.34, hr * 2.0, hr * 2.0);
            let sr = s * 0.34;
            GdipDrawArc(g, pen, cx - sr, cy + s * 0.08, sr * 2.0, sr * 1.55, 195.0, 150.0);
        }
        MenuIcon::Info => {
            // 精致关于/更新圆形 i 图标
            let r = s * 0.36;
            GdipDrawEllipse(g, pen, cx - r, cy - r, r * 2.0, r * 2.0);
            fill_dot(g, cx, cy - s * 0.15, (s * 0.055).max(0.85), color);
            GdipDrawLine(g, pen, cx, cy - s * 0.01, cx, cy + s * 0.20);
        }
        MenuIcon::Snippets => {
            let w = s * 0.72;
            let h = s * 0.68;
            stroke_round_rect(g, pen, cx - w * 0.5, cy - h * 0.5, w, h, s * 0.16);
            GdipDrawLine(
                g,
                pen,
                cx - w * 0.5 + s * 0.06,
                cy - h * 0.12,
                cx + w * 0.5 - s * 0.06,
                cy - h * 0.12,
            );
            GdipDrawLine(
                g,
                pen,
                cx - w * 0.24,
                cy + h * 0.14,
                cx + w * 0.24,
                cy + h * 0.14,
            );
        }
        MenuIcon::Dict => {
            let w = s * 0.64;
            let h = s * 0.72;
            stroke_round_rect(g, pen, cx - w * 0.5, cy - h * 0.5, w, h, s * 0.14);
            let spine_x = cx - w * 0.18;
            GdipDrawLine(g, pen, spine_x, cy - h * 0.46, spine_x, cy + h * 0.46);
            GdipDrawLine(g, pen, spine_x + s * 0.12, cy - s * 0.10, cx + w * 0.28, cy - s * 0.10);
            GdipDrawLine(g, pen, spine_x + s * 0.12, cy + s * 0.12, cx + w * 0.24, cy + s * 0.12);
        }
        MenuIcon::Settings => {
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
        MenuIcon::None => {}
    }
    GdipDeletePen(pen);
}

/// 精致右侧迷你胶囊开关 Toggle（用于「显示工具栏」等即切开关）
unsafe fn draw_mini_toggle(
    g: *mut GpGraphics,
    right_x: f32,
    cy: f32,
    dpi: u32,
    on: bool,
    light: bool,
    theme: &Theme,
) {
    let tw = dp(28, dpi) as f32;
    let th = dp(16, dpi) as f32;
    let x = right_x - tw;
    let y = cy - th * 0.5;
    let r = th * 0.5;

    if on {
        fill_round_rect(g, x, y, tw, th, r, theme.brand);
        let kr = (th - dp(4, dpi) as f32) * 0.5;
        let kx = x + tw - r;
        fill_dot(g, kx, cy, kr, argb(255, 255, 255, 255));
    } else {
        let track_bg = if light {
            argb(255, 198, 200, 214)
        } else {
            argb(255, 86, 86, 106)
        };
        let track_border = if light {
            argb(255, 176, 178, 196)
        } else {
            argb(255, 114, 114, 136)
        };
        fill_round_rect(g, x, y, tw, th, r, track_bg);
        let mut tpen: *mut GpPen = null_mut();
        GdipCreatePen1(track_border, 1.0, UnitPixel, &mut tpen);
        stroke_round_rect(g, tpen, x + 0.5, y + 0.5, (tw - 1.0).max(1.0), (th - 1.0).max(1.0), r);
        GdipDeletePen(tpen);
        let kr = (th - dp(4, dpi) as f32) * 0.5;
        let kx = x + r;
        let knob = if light {
            argb(255, 255, 255, 255)
        } else {
            argb(255, 224, 222, 236)
        };
        fill_dot(g, kx, cy, kr, knob);
        let knob_rim = if light {
            argb(80, 42, 44, 66)
        } else {
            argb(90, 14, 14, 22)
        };
        let mut kpen: *mut GpPen = null_mut();
        GdipCreatePen1(knob_rim, 0.9, UnitPixel, &mut kpen);
        GdipDrawEllipse(g, kpen, kx - kr, cy - kr, kr * 2.0, kr * 2.0);
        GdipDeletePen(kpen);
    }
}

unsafe fn layout_and_show(hwnd: HWND) {
    let Some(req) = rt().lock().unwrap().pending_show.take() else {
        return;
    };
    if req.entries.is_empty() {
        return;
    }

    let mon = MonitorFromPoint(POINT { x: req.x, y: req.y }, MONITOR_DEFAULTTONEAREST);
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

    let pad_x = dp(6, dpi);
    let pad_y = dp(6, dpi);
    let row_h = dp(32, dpi);
    let quick_h = dp(46, dpi);
    let quick_gap = dp(5, dpi);
    let sep_h = dp(11, dpi);
    let icon_col = dp(24, dpi);
    let inner_pad = dp(10, dpi);
    let gap_shortcut = dp(20, dpi);
    let toggle_w = dp(32, dpi);

    let hdc = CreateCompatibleDC(null_mut());
    let f_label = make_font(dp(13, dpi), FW_SEMIBOLD as i32);
    let f_short = make_font(dp(11, dpi), FW_NORMAL as i32);
    let mut max_label_w = 0i32;
    let mut max_right_w = 0i32;
    let mut has_quick_row = false;
    for e in &req.entries {
        match e {
            MenuEntry::QuickRow(tiles) if !tiles.is_empty() => {
                has_quick_row = true;
            }
            MenuEntry::Item {
                label,
                shortcut,
                toggle,
                ..
            } => {
                max_label_w = max_label_w.max(measure_w(hdc, f_label, label));
                if toggle.is_some() {
                    max_right_w = max_right_w.max(toggle_w);
                } else {
                    max_right_w = max_right_w.max(measure_w(hdc, f_short, shortcut));
                }
            }
            _ => {}
        }
    }
    DeleteObject(f_label as _);
    DeleteObject(f_short as _);
    DeleteDC(hdc);

    let extra_right = if max_right_w > 0 {
        gap_shortcut + max_right_w
    } else {
        0
    };
    let min_w = if has_quick_row {
        dp(224, dpi)
    } else {
        dp(168, dpi)
    };
    let win_w = (pad_x * 2 + inner_pad * 2 + icon_col + max_label_w + extra_right)
        .max(min_w)
        .min(dp(272, dpi));

    let mut cur_y = pad_y;
    let mut hits: Vec<HitZone> = Vec::new();
    let mut sep_ys: Vec<f32> = Vec::new();
    for (idx, e) in req.entries.iter().enumerate() {
        match e {
            MenuEntry::QuickRow(tiles) if !tiles.is_empty() => {
                let n = tiles.len() as i32;
                let avail_w = win_w - pad_x * 2 - quick_gap * (n - 1);
                let base_w = avail_w / n;
                let mut tx = pad_x;
                for (t_idx, tile) in tiles.iter().enumerate() {
                    let tw = if t_idx as i32 == n - 1 {
                        (win_w - pad_x) - tx
                    } else {
                        base_w
                    };
                    hits.push(HitZone {
                        key: HitKey::Tile(idx, t_idx),
                        cmd_id: tile.id,
                        rect: RECT {
                            left: tx,
                            top: cur_y,
                            right: tx + tw,
                            bottom: cur_y + quick_h,
                        },
                    });
                    tx += tw + quick_gap;
                }
                cur_y += quick_h + dp(2, dpi);
            }
            MenuEntry::Item { id, .. } => {
                hits.push(HitZone {
                    key: HitKey::Row(idx),
                    cmd_id: *id,
                    rect: RECT {
                        left: pad_x,
                        top: cur_y,
                        right: win_w - pad_x,
                        bottom: cur_y + row_h,
                    },
                });
                cur_y += row_h;
            }
            MenuEntry::Separator => {
                sep_ys.push(cur_y as f32 + (sep_h as f32) * 0.5);
                cur_y += sep_h;
            }
            MenuEntry::QuickRow(_) => {}
        }
    }
    let win_h = cur_y + pad_y;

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

    let margin = dp(6, dpi);
    let mut pos_x = req.x;
    let mut pos_y = if req.prefer_above {
        req.y - win_h - dp(6, dpi)
    } else {
        req.y + dp(4, dpi)
    };
    if pos_x + win_w > work.right - margin {
        pos_x = (work.right - win_w - margin).max(work.left + margin);
    }
    if pos_x < work.left + margin {
        pos_x = work.left + margin;
    }
    if !req.prefer_above && pos_y + win_h > work.bottom - margin {
        pos_y = req.y - win_h - dp(4, dpi);
    }
    if pos_y < work.top + margin {
        pos_y = work.top + margin;
    }
    if pos_y + win_h > work.bottom - margin {
        pos_y = (work.bottom - win_h - margin).max(work.top + margin);
    }

    let theme = Theme::for_accent(req.accent, req.light);
    let need_kick = {
        let mut g = rt().lock().unwrap();
        let kick = !g.dwm_backdrop_ready || g.last_dwm_light != Some(req.light);
        g.visible = true;
        g.hover_key = None;
        g.dpi = dpi;
        g.accent = req.accent;
        g.light = req.light;
        g.last_dwm_light = Some(req.light);
        g.dwm_backdrop_ready = true;
        g.entries = req.entries;
        g.hits = hits;
        g.sep_ys = sep_ys;
        g.on_pick = Some(req.on_pick);
        g.prev_lbtn_down = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
        g.prev_rbtn_down = (GetAsyncKeyState(VK_RBUTTON as i32) as u16 & 0x8000) != 0;
        g.prev_esc_down = (GetAsyncKeyState(VK_ESCAPE as i32) as u16 & 0x8000) != 0;
        kick
    };

    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        pos_x,
        pos_y,
        win_w,
        win_h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    sync_menu_dwm_glass(hwnd, req.light, theme.dwm_border, need_kick);
    SetTimer(hwnd, TIMER_DISMISS_ID, 32, None);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn hide_internal(hwnd: HWND) {
    KillTimer(hwnd, TIMER_DISMISS_ID);
    {
        let mut g = rt().lock().unwrap();
        g.visible = false;
        g.hover_key = None;
        g.on_pick = None;
    }
    ShowWindow(hwnd, SW_HIDE);
}

unsafe fn paint_menu(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let (dpi, accent, light, hover_key, entries, hits, sep_ys) = {
        let g = rt().lock().unwrap();
        let hits_snap: Vec<(HitKey, RECT)> = g.hits.iter().map(|z| (z.key, z.rect)).collect();
        (
            g.dpi.max(96),
            g.accent,
            g.light,
            g.hover_key,
            g.entries.clone(),
            hits_snap,
            g.sep_ys.clone(),
        )
    };
    let theme = Theme::for_accent(accent, light);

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

    // 1. 基准底面（收尾统一转为 Win11 原生 Acrylic 预乘毛玻璃）
    fill_round_rect(gp, 0.0, 0.0, w as f32, h as f32, 0.5, theme.surface);

    let f_label = make_font(dp(13, dpi), FW_NORMAL as i32);
    let f_label_bold = make_font(dp(13, dpi), FW_SEMIBOLD as i32);
    let f_short = make_font(dp(11, dpi), FW_NORMAL as i32);
    let f_tile_glyph = make_font(dp(14, dpi), FW_SEMIBOLD as i32);
    let f_tile_cap = make_font(dp(10, dpi), FW_NORMAL as i32);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    let inner_pad = dp(10, dpi);
    let icon_col = dp(24, dpi);
    let icon_sz = dp(14, dpi) as f32;
    let r_item = (dp(7, dpi) as f32) + 0.5;
    let r_tile = (dp(8, dpi) as f32) + 0.5;

    let danger_text = if light {
        rgb(198, 46, 66)
    } else {
        rgb(255, 134, 148)
    };
    let danger_argb = if light {
        argb(255, 198, 46, 66)
    } else {
        argb(255, 255, 134, 148)
    };
    let danger_hover_bg = if light {
        argb(255, 253, 236, 238)
    } else {
        argb(255, 76, 42, 50)
    };

    // 柔和主题色胶囊底（兼容 5 套主题色 + 深浅双模式，拉开闲置/激活态层次）
    let tile_idle_bg = if light {
        blend_argb(theme.surface, argb(255, 222, 224, 236), 0.54)
    } else {
        blend_argb(theme.surface, argb(255, 80, 79, 102), 0.44)
    };
    let tile_active_bg = if light {
        blend_argb(theme.surface, theme.brand, 0.16)
    } else {
        blend_argb(theme.surface, theme.brand, 0.26)
    };
    let tile_hover_bg = if light {
        blend_argb(theme.surface, theme.brand, 0.23)
    } else {
        blend_argb(theme.surface, theme.brand, 0.34)
    };
    let tile_active_border = if light {
        blend_argb(theme.surface, theme.brand, 0.46)
    } else {
        blend_argb(theme.surface, theme.brand, 0.56)
    };
    let tile_idle_border = if light {
        blend_argb(theme.surface, argb(255, 192, 194, 214), 0.62)
    } else {
        blend_argb(theme.surface, argb(255, 112, 110, 136), 0.48)
    };
    let brand_text_col = argb_to_colorref(theme.brand_strong);

    // 2. 极淡缩进分割线
    for ly in sep_ys {
        let mut pen: *mut GpPen = null_mut();
        GdipCreatePen1(theme.hairline, 1.0, UnitPixel, &mut pen);
        GdipDrawLine(
            gp,
            pen,
            dp(12, dpi) as f32,
            ly,
            (w - dp(12, dpi)) as f32,
            ly,
        );
        GdipDeletePen(pen);
    }

    let mut text_cmds: Vec<MenuTextCmd> = Vec::with_capacity(hits.len() * 2);

    // 3. 渲染顶部快捷状态格 & 菜单项（矢量先画，文字延迟到预乘玻璃之后由 Direct2D/DirectWrite 灰阶锐利输出）
    for &(key, r) in &hits {
        let is_hover = hover_key == Some(key);
        match key {
            HitKey::Tile(entry_idx, tile_idx) => {
                let Some(MenuEntry::QuickRow(tiles)) = entries.get(entry_idx) else {
                    continue;
                };
                let Some(tile) = tiles.get(tile_idx) else {
                    continue;
                };
                let rw = (r.right - r.left) as f32;
                let rh = (r.bottom - r.top) as f32;
                let bg = if is_hover {
                    tile_hover_bg
                } else if tile.active {
                    tile_active_bg
                } else {
                    tile_idle_bg
                };
                fill_round_rect(gp, r.left as f32, r.top as f32, rw, rh, r_tile, bg);

                let border_c = if tile.active || is_hover {
                    tile_active_border
                } else {
                    tile_idle_border
                };
                let mut bpen: *mut GpPen = null_mut();
                GdipCreatePen1(border_c, 1.0, UnitPixel, &mut bpen);
                stroke_round_rect(
                    gp,
                    bpen,
                    r.left as f32 + 0.5,
                    r.top as f32 + 0.5,
                    (rw - 1.0).max(1.0),
                    (rh - 1.0).max(1.0),
                    r_tile,
                );
                GdipDeletePen(bpen);

                let glyph_col = if tile.active {
                    brand_text_col
                } else {
                    theme.text
                };
                let cap_col = if tile.active {
                    brand_text_col
                } else {
                    theme.text_dim
                };

                let gr = RECT {
                    left: r.left,
                    top: r.top + dp(5, dpi),
                    right: r.right,
                    bottom: r.top + dp(26, dpi),
                };
                if tile.glyph == "。，" || tile.glyph == ".," {
                    draw_quick_punct_glyph(
                        gp,
                        gr,
                        dpi,
                        tile.glyph == "。，",
                        colorref_to_argb(glyph_col),
                    );
                } else {
                    text_cmds.push(MenuTextCmd {
                        text: tile.glyph.clone(),
                        rect: gr,
                        color: glyph_col,
                        style: MenuTextStyle::TileGlyph,
                        align: MenuTextAlign::Center,
                    });
                }

                let cr = RECT {
                    left: r.left,
                    top: r.top + dp(26, dpi),
                    right: r.right,
                    bottom: r.bottom - dp(4, dpi),
                };
                text_cmds.push(MenuTextCmd {
                    text: tile.caption.clone(),
                    rect: cr,
                    color: cap_col,
                    style: MenuTextStyle::TileCap,
                    align: MenuTextAlign::Center,
                });
            }
            HitKey::Row(entry_idx) => {
                let Some(MenuEntry::Item {
                    label,
                    shortcut,
                    icon,
                    danger,
                    checked,
                    toggle,
                    ..
                }) = entries.get(entry_idx)
                else {
                    continue;
                };
                if is_hover {
                    let hbg = if *danger {
                        danger_hover_bg
                    } else {
                        theme.hover_bg
                    };
                    fill_round_rect(
                        gp,
                        r.left as f32,
                        r.top as f32,
                        (r.right - r.left) as f32,
                        (r.bottom - r.top) as f32,
                        r_item,
                        hbg,
                    );
                }

                let icon_color = if *danger {
                    danger_argb
                } else if *checked || toggle == &Some(true) || is_hover {
                    theme.brand_strong
                } else {
                    theme.text_dim_argb
                };
                let cx = (r.left + inner_pad) as f32 + icon_sz * 0.5;
                let cy = (r.top + r.bottom) as f32 * 0.5;
                draw_menu_icon(gp, *icon, cx, cy, icon_sz, icon_color);

                let txt_color = if *danger {
                    danger_text
                } else {
                    theme.text
                };
                let lr = RECT {
                    left: r.left + inner_pad + icon_col,
                    top: r.top,
                    right: r.right - inner_pad,
                    bottom: r.bottom,
                };
                text_cmds.push(MenuTextCmd {
                    text: label.clone(),
                    rect: lr,
                    color: txt_color,
                    style: if *checked && !*danger {
                        MenuTextStyle::LabelBold
                    } else {
                        MenuTextStyle::Label
                    },
                    align: MenuTextAlign::Left,
                });

                if let Some(on) = *toggle {
                    draw_mini_toggle(
                        gp,
                        (r.right - inner_pad) as f32,
                        cy,
                        dpi,
                        on,
                        light,
                        &theme,
                    );
                } else if !shortcut.is_empty() {
                    let sr = RECT {
                        left: r.left + inner_pad + icon_col,
                        top: r.top,
                        right: r.right - inner_pad,
                        bottom: r.bottom,
                    };
                    text_cmds.push(MenuTextCmd {
                        text: shortcut.clone(),
                        rect: sr,
                        color: theme.text_faint,
                        style: MenuTextStyle::Shortcut,
                        align: MenuTextAlign::Right,
                    });
                }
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

    GdipDeleteGraphics(gp);

    // 5. 纯色实底（全像素 Alpha=0xFF）+ Direct2D/DirectWrite 清晰绘字
    GdiFlush();
    if !dib_bits.is_null() {
        apply_solid_premul_alpha(dib_bits as *mut u32, w, h, 1.0);
    }
    let d2d_ok = MENU_D2D.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = MenuD2dRenderer::create(dpi);
        }
        slot.as_mut()
            .is_some_and(|r| r.draw_all(mem_dc, w, h, dpi, &text_cmds))
    });
    if !d2d_ok {
        // 极端兼容环境回退原 GDI 绘制路径
        for cmd in &text_cmds {
            let font = match cmd.style {
                MenuTextStyle::Label => f_label,
                MenuTextStyle::LabelBold => f_label_bold,
                MenuTextStyle::Shortcut => f_short,
                MenuTextStyle::TileGlyph => f_tile_glyph,
                MenuTextStyle::TileCap => f_tile_cap,
            };
            let align_flag = match cmd.align {
                MenuTextAlign::Left => DT_LEFT,
                MenuTextAlign::Center => DT_CENTER,
                MenuTextAlign::Right => DT_RIGHT,
            };
            let old_f = SelectObject(mem_dc, font as _);
            SetTextColor(mem_dc, cmd.color);
            let mut rc_mut = cmd.rect;
            let mut wide: Vec<u16> = cmd.text.encode_utf16().collect();
            DrawTextW(
                mem_dc,
                wide.as_mut_ptr(),
                wide.len() as i32,
                &mut rc_mut,
                align_flag | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(mem_dc, old_f);
        }
        GdiFlush();
        if !dib_bits.is_null() {
            apply_solid_premul_alpha(dib_bits as *mut u32, w, h, 1.0);
        }
    }

    DeleteObject(f_label as _);
    DeleteObject(f_label_bold as _);
    DeleteObject(f_short as _);
    DeleteObject(f_tile_glyph as _);
    DeleteObject(f_tile_cap as _);

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(bmp as _);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

fn hit_test_entry(x: i32, y: i32) -> Option<(HitKey, u32)> {
    let g = rt().lock().unwrap();
    for z in &g.hits {
        if x >= z.rect.left && x <= z.rect.right && y >= z.rect.top && y <= z.rect.bottom {
            return Some((z.key, z.cmd_id));
        }
    }
    None
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_APP_SHOW_MENU => {
            layout_and_show(hwnd);
            0
        }
        WM_APP_HIDE_MENU => {
            hide_internal(hwnd);
            0
        }
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            1
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let hit = hit_test_entry(x, y).map(|(k, _)| k);
            let changed = {
                let mut g = rt().lock().unwrap();
                let c = g.hover_key != hit;
                g.hover_key = hit;
                c
            };
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = {
                let mut g = rt().lock().unwrap();
                let c = g.hover_key.is_some();
                g.hover_key = None;
                c
            };
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => 0,
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let picked = hit_test_entry(x, y).map(|(_, id)| id);
            let cb = { rt().lock().unwrap().on_pick.clone() };
            hide_internal(hwnd);
            if let (Some(id), Some(f)) = (picked, cb) {
                f(id);
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_DISMISS_ID {
                let ldown = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
                let rdown = (GetAsyncKeyState(VK_RBUTTON as i32) as u16 & 0x8000) != 0;
                let edown = (GetAsyncKeyState(VK_ESCAPE as i32) as u16 & 0x8000) != 0;
                let (just_click, just_esc) = {
                    let mut g = rt().lock().unwrap();
                    let jc = (ldown && !g.prev_lbtn_down) || (rdown && !g.prev_rbtn_down);
                    let je = edown && !g.prev_esc_down;
                    g.prev_lbtn_down = ldown;
                    g.prev_rbtn_down = rdown;
                    g.prev_esc_down = edown;
                    (jc, je)
                };
                if just_esc {
                    hide_internal(hwnd);
                } else if just_click {
                    let mut pt: POINT = std::mem::zeroed();
                    let mut wr: RECT = std::mem::zeroed();
                    GetCursorPos(&mut pt);
                    GetWindowRect(hwnd, &mut wr);
                    let inside = pt.x >= wr.left
                        && pt.x <= wr.right
                        && pt.y >= wr.top
                        && pt.y <= wr.bottom;
                    if !inside {
                        hide_internal(hwnd);
                    }
                }
            }
            0
        }
        WM_PAINT => {
            paint_menu(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
