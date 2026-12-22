//! 桐家语音浮窗。录音、字幕和转写使用同一个底部锚点和系统主题。

use crate::voice::capture::LiveMeter;
use crate::{argb, dp, dpf, rgb, to_wide, Theme};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT as WinRect;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC as WinHdc;
use windows_core::PCWSTR as WinPcwstr;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HDC, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromScan0,
    GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics,
    GdipDeletePath, GdipDeletePen, GdipDisposeImage, GdipDrawLine, GdipDrawPath, GdipFillEllipse,
    GdipFillPath, GdipGetImageGraphicsContext, GdipSetPenEndCap, GdipSetPenLineJoin,
    GdipSetPenStartCap, GdipSetSmoothingMode, GpBitmap, GpBrush, GpGraphics, GpImage, GpPath,
    GpPen, GpSolidFill, LineCapRound, LineJoinRound, SmoothingModeAntiAlias, UnitPixel,
};

const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

unsafe fn begin_pargb_graphics(bits: *mut u8, w: i32, h: i32) -> Option<(*mut GpBitmap, *mut GpGraphics)> {
    if bits.is_null() || w <= 0 || h <= 0 {
        return None;
    }
    let mut bmp: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromScan0(w, h, w * 4, PIXEL_FORMAT_32BPP_PARGB, bits, &mut bmp) != 0
        || bmp.is_null()
    {
        return None;
    }
    let mut g: *mut GpGraphics = null_mut();
    if GdipGetImageGraphicsContext(bmp as *mut GpImage, &mut g) != 0 || g.is_null() {
        GdipDisposeImage(bmp as *mut GpImage);
        return None;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    Some((bmp, g))
}

unsafe fn end_pargb_graphics(bmp: *mut GpBitmap, g: *mut GpGraphics) {
    GdipDeleteGraphics(g);
    GdipDisposeImage(bmp as *mut GpImage);
}

/// 在 32bpp 预乘 Alpha (PARGB) DIB 缓冲上创建严格 premultiplied 合成的 GDI+ 画布。
/// 彻底规避 `GdipCreateFromHDC` 写入未预乘半透明像素导致 `UpdateLayeredWindow` 发白的问题。
unsafe fn with_pargb_graphics(
    bits: *mut u8,
    w: i32,
    h: i32,
    f: impl FnOnce(*mut GpGraphics),
) {
    if let Some((bmp, g)) = begin_pargb_graphics(bits, w, h) {
        f(g);
        end_pargb_graphics(bmp, g);
    }
}
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetForegroundWindow, GetWindowRect, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_NOACTIVATE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_CAPTURECHANGED, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETCURSOR,
    WM_TIMER, WNDCLASSW, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const AC_SRC_OVER_U8: u8 = 0;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_OVERLAY_UPDATE: u32 = WM_APP + 71;
const WM_APP_OVERLAY_HIDE: u32 = WM_APP + 72;
const WM_APP_OVERLAY_PREVIEW: u32 = WM_APP + 73;
const WM_APP_OVERLAY_SYNC_DOCK: u32 = WM_APP + 74;
const TIMER_ANIM_ID: usize = 301;
const TIMER_AUTOHIDE_ID: usize = 302;
const TIMER_HOLD_ID: usize = 303;
const TIMER_SHAKE_ID: usize = 304;
const TIMER_SHAKE_HIDE_ID: usize = 305;
const HOLD_THRESHOLD_MS: u32 = 260;
const SHAKE_AUTO_HIDE_MS: u32 = 2500;

const BAR_COUNT: usize = 9;

#[inline]
fn argb_rgb(c: u32) -> (u8, u8, u8) {
    (((c >> 16) & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, (c & 0xFF) as u8)
}

#[inline]
fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let r = a.0 as f32 + (b.0 as f32 - a.0 as f32) * t;
    let g = a.1 as f32 + (b.1 as f32 - a.1 as f32) * t;
    let bl = a.2 as f32 + (b.2 as f32 - a.2 as f32) * t;
    (r.round() as u8, g.round() as u8, bl.round() as u8)
}

/// 对称山峰包络（9 根精致微音条，长按录音与点按口述完全同款）
const SYMMETRIC_ENVELOPE: [f32; BAR_COUNT] = [
    0.34, 0.56, 0.76, 0.92, 1.00, 0.92, 0.76, 0.56, 0.34,
];

/// 从桐家品牌主题生成对称 9 阶柔和品牌渐变
fn brand_bar_palette(theme: &Theme) -> [(u8, u8, u8); BAR_COUNT] {
    let main = argb_rgb(theme.brand);
    let strong = argb_rgb(theme.brand_strong);
    let soft = mix_rgb(main, (255, 255, 255), 0.34);
    let mid_out = mix_rgb(soft, main, 0.55);
    let mid_in = mix_rgb(main, strong, 0.52);
    [soft, mid_out, main, mid_in, strong, mid_in, main, mid_out, soft]
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum DockMode {
    Off,
    #[default]
    Always,
    #[allow(dead_code)]
    Shake,
}

#[derive(Clone, Default)]
pub struct DockConfig {
    pub mode: DockMode,
    pub accent: u8,
    pub light: bool,
    pub on_start: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    pub on_stop: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct ShakeDetector {
    has_prev: bool,
    last_x: i32,
    last_y: i32,
    last_dir: i8,
    flips: [Option<Instant>; 4],
    flip_idx: usize,
    cooldown_until: Option<Instant>,
}

impl ShakeDetector {
    fn reset(&mut self) {
        self.has_prev = false;
        self.last_dir = 0;
        self.flips = [None; 4];
        self.flip_idx = 0;
    }

    fn feed(&mut self, pt: POINT, now: Instant) -> bool {
        if self.cooldown_until.map(|t| now < t).unwrap_or(false) {
            self.last_x = pt.x;
            self.last_y = pt.y;
            self.has_prev = true;
            return false;
        }
        if !self.has_prev {
            self.last_x = pt.x;
            self.last_y = pt.y;
            self.has_prev = true;
            return false;
        }
        let dx = pt.x - self.last_x;
        let dy = pt.y - self.last_y;
        self.last_x = pt.x;
        self.last_y = pt.y;

        if dx.abs() < 26 || dy.abs() > (dx.abs() * 3 / 2).max(40) {
            return false;
        }
        let dir = if dx > 0 { 1i8 } else { -1i8 };
        if self.last_dir != 0 && dir != self.last_dir {
            self.flips[self.flip_idx % 4] = Some(now);
            self.flip_idx = self.flip_idx.wrapping_add(1);
            let recent = self
                .flips
                .iter()
                .filter(|slot| {
                    slot.map(|t| now.saturating_duration_since(t) <= Duration::from_millis(480))
                        .unwrap_or(false)
                })
                .count();
            self.last_dir = dir;
            if recent >= 3 {
                self.reset();
                self.cooldown_until = Some(now + Duration::from_millis(850));
                return true;
            }
        } else {
            self.last_dir = dir;
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Clone)]
pub enum OverlayKind {
    Hidden,
    IdleBar,
    Listening {
        meter: Arc<LiveMeter>,
        hold_mode: bool,
        badge: Option<String>,
        on_badge: Option<Arc<dyn Fn() + Send + Sync>>,
        on_cancel: Arc<dyn Fn() + Send + Sync>,
        on_confirm: Arc<dyn Fn() + Send + Sync>,
    },
    Recognizing {
        badge: Option<String>,
    },
    TranslateCard {
        lang_label: String,
        text: String,
        loading: bool,
        pinned: bool,
        copied: bool,
        on_copy: Arc<dyn Fn() + Send + Sync>,
        on_cycle_lang: Arc<dyn Fn() + Send + Sync>,
        on_toggle_pin: Arc<dyn Fn() + Send + Sync>,
    },
    Notice {
        text: String,
        sub: Option<String>,
        tone: NoticeTone,
        auto_hide_ms: u32,
    },
    Conflict {
        title: String,
        subtitle: String,
        fix_label: String,
        on_fix: Arc<dyn Fn() + Send + Sync>,
        on_open_settings: Arc<dyn Fn() + Send + Sync>,
    },
}

#[derive(Clone, Copy)]
pub struct OverlayAnchor {
    #[allow(dead_code)]
    pub caret_x: i32,
    #[allow(dead_code)]
    pub caret_y: i32,
    #[allow(dead_code)]
    pub caret_h: i32,
    #[allow(dead_code)]
    pub has_caret: bool,
}

pub struct OverlayShowReq {
    pub kind: OverlayKind,
    pub anchor: OverlayAnchor,
    pub accent: u8,
    #[allow(dead_code)]
    pub light: bool,
    #[allow(dead_code)]
    pub material: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnId {
    BarBody,
    Cancel,
    Confirm,
    Badge,
    Copy,
    CycleLang,
    Pin,
    Fix,
    Settings,
    Close,
}

struct PointerGesture {
    active: bool,
    down_screen: POINT,
    start_base_cx: i32,
    start_base_bottom: i32,
    dragging: bool,
    hold_fired: bool,
    down_on_idle: bool,
    down_on_listening_stop: bool,
    down_btn: Option<BtnId>,
}

impl Default for PointerGesture {
    fn default() -> Self {
        Self {
            active: false,
            down_screen: POINT { x: 0, y: 0 },
            start_base_cx: 0,
            start_base_bottom: 0,
            dragging: false,
            hold_fired: false,
            down_on_idle: false,
            down_on_listening_stop: false,
            down_btn: None,
        }
    }
}

struct OverlayRuntime {
    hwnd: isize,
    visible: bool,
    dpi: u32,
    accent: u8,
    light: bool,
    kind: OverlayKind,
    anchor: OverlayAnchor,
    pending: Option<OverlayShowReq>,
    pending_dock: Option<DockConfig>,
    dock: DockConfig,
    custom_anchor: Option<(i32, i32)>,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    base_cx: i32,
    base_bottom: i32,
    pill_w_dp: f32,
    pill_h_dp: f32,
    target_pill_w_dp: f32,
    target_pill_h_dp: f32,
    notice_fade: f32,
    preview_text: String,
    bars: [f32; BAR_COUNT],
    stop_alpha: f32,
    voice_amp: f32,
    wave_phase: f32,
    anim_tick: u32,
    btn_rects: Vec<(BtnId, RECT)>,
    hover_btn: Option<BtnId>,
    bar_hovered: bool,
    pointer: PointerGesture,
    shake_shown: bool,
    shake: ShakeDetector,
}

impl Default for OverlayRuntime {
    fn default() -> Self {
        Self {
            hwnd: 0,
            visible: false,
            dpi: 96,
            accent: 0,
            light: true,
            kind: OverlayKind::Hidden,
            anchor: OverlayAnchor {
                caret_x: 0,
                caret_y: 0,
                caret_h: 0,
                has_caret: false,
            },
            pending: None,
            pending_dock: None,
            dock: DockConfig::default(),
            custom_anchor: None,
            win_x: 0,
            win_y: 0,
            win_w: 10,
            win_h: 10,
            base_cx: 0,
            base_bottom: 0,
            pill_w_dp: voice_bar::IDLE_W_DP,
            pill_h_dp: voice_bar::IDLE_H_DP,
            target_pill_w_dp: voice_bar::IDLE_W_DP,
            target_pill_h_dp: voice_bar::IDLE_H_DP,
            notice_fade: 1.0,
            preview_text: String::new(),
            bars: [0.0; BAR_COUNT],
            stop_alpha: 0.0,
            voice_amp: 0.0,
            wave_phase: 0.0,
            anim_tick: 0,
            btn_rects: Vec::new(),
            hover_btn: None,
            bar_hovered: false,
            pointer: PointerGesture::default(),
            shake_shown: false,
            shake: ShakeDetector::default(),
        }
    }
}

static OVERLAY: OnceLock<Mutex<OverlayRuntime>> = OnceLock::new();

fn state() -> &'static Mutex<OverlayRuntime> {
    OVERLAY.get_or_init(|| Mutex::new(OverlayRuntime::default()))
}

pub fn init_overlay_window(hinst: *mut core::ffi::c_void) {
    unsafe {
        let cls = to_wide("TongjiaVoicePillWndV5");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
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
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            cls.as_ptr(),
            to_wide("Tongjia Voice").as_ptr(),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            10,
            10,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if !hwnd.is_null() {
            if let Ok(mut rt) = state().lock() {
                rt.hwnd = hwnd as isize;
            }
        }
    }
}

pub fn show(req: OverlayShowReq) {
    let hwnd = {
        let Ok(mut rt) = state().lock() else { return };
        rt.pending = Some(req);
        rt.hwnd
    };
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_OVERLAY_UPDATE, 0, 0);
        }
    }
}

pub fn hide() {
    let hwnd = {
        let Ok(mut rt) = state().lock() else { return };
        rt.pending = None;
        rt.preview_text.clear();
        rt.hwnd
    };
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_OVERLAY_HIDE, 0, 0);
        }
    }
}

/// 同步常驻悬浮语音条（灵动浮岛待机态）的启停、品牌色与点击/长按回调。
pub fn configure_dock(cfg: DockConfig) {
    let hwnd = {
        let Ok(mut rt) = state().lock() else { return };
        rt.pending_dock = Some(cfg);
        rt.hwnd
    };
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_OVERLAY_SYNC_DOCK, 0, 0);
        }
    }
}

/// 轻量更新常驻悬浮条的模式与主题色，保留已绑定的回调。
pub fn update_dock_state(mode: DockMode, accent: u8, light: bool) {
    let hwnd = {
        let Ok(mut rt) = state().lock() else { return };
        let mut next = rt.pending_dock.clone().unwrap_or_else(|| rt.dock.clone());
        next.mode = mode;
        next.accent = accent;
        next.light = light;
        rt.pending_dock = Some(next);
        rt.hwnd
    };
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_OVERLAY_SYNC_DOCK, 0, 0);
        }
    }
}

/// 说话期间实时推送增量识别草稿，浮现在胶囊正上方（底部胶囊位置纹丝不动）。
pub fn update_preview_text(text: String) {
    let hwnd = {
        let Ok(mut rt) = state().lock() else { return };
        if !rt.visible
            || !matches!(
                rt.kind,
                OverlayKind::Listening { .. } | OverlayKind::Recognizing { .. }
            )
        {
            return;
        }
        if rt.preview_text == text {
            return;
        }
        rt.preview_text = text;
        rt.hwnd
    };
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd as HWND, WM_APP_OVERLAY_PREVIEW, 0, 0);
        }
    }
}

/// Direct2D + DirectWrite 原生灰阶抗锯齿文字渲染器（专属 UI 线程懒初始化）
/// 彻底替代 GDI ClearType 黑底伪混色，笔画丝滑细腻、测宽与绘制 100% 像素对齐。
struct OverlayDWrite {
    _d2d_factory: ID2D1Factory,
    dc_target: ID2D1DCRenderTarget,
    dw_factory: IDWriteFactory,
}

impl OverlayDWrite {
    unsafe fn create() -> Option<Self> {
        let d2d_factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let dc_target = d2d_factory.CreateDCRenderTarget(&props).ok()?;
        dc_target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let dw_factory: IDWriteFactory =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        Some(Self {
            _d2d_factory: d2d_factory,
            dc_target,
            dw_factory,
        })
    }

    unsafe fn make_format(
        &self,
        size_px: f32,
        weight: DWRITE_FONT_WEIGHT,
        center: bool,
    ) -> Option<IDWriteTextFormat> {
        let face = to_wide("Microsoft YaHei UI");
        let locale = to_wide("zh-CN");
        let fmt = self
            .dw_factory
            .CreateTextFormat(
                WinPcwstr(face.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px,
                WinPcwstr(locale.as_ptr()),
            )
            .ok()?;
        let _ = fmt.SetTextAlignment(if center {
            DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if let Ok(ellipsis) = self.dw_factory.CreateEllipsisTrimmingSign(&fmt) {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = fmt.SetTrimming(&trimming, &ellipsis);
        }
        Some(fmt)
    }

    unsafe fn make_wrap_format(
        &self,
        size_px: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Option<IDWriteTextFormat> {
        let face = to_wide("Microsoft YaHei UI");
        let locale = to_wide("zh-CN");
        let fmt = self
            .dw_factory
            .CreateTextFormat(
                WinPcwstr(face.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px,
                WinPcwstr(locale.as_ptr()),
            )
            .ok()?;
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        Some(fmt)
    }

    unsafe fn measure_wrapped_height(
        &self,
        text: &str,
        size_px: f32,
        weight: DWRITE_FONT_WEIGHT,
        max_w: f32,
    ) -> i32 {
        let Some(fmt) = self.make_wrap_format(size_px, weight) else {
            return (size_px * 2.0).ceil() as i32;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        if let Ok(layout) = self
            .dw_factory
            .CreateTextLayout(&wide, &fmt, max_w.max(60.0), 420.0)
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.height.ceil() as i32;
            }
        }
        (size_px * 2.0).ceil() as i32
    }

    unsafe fn measure_width(&self, text: &str, size_px: f32, weight: DWRITE_FONT_WEIGHT) -> i32 {
        let Some(fmt) = self.make_format(size_px, weight, false) else {
            return (text.chars().count() as f32 * size_px).ceil() as i32;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        if let Ok(layout) = self
            .dw_factory
            .CreateTextLayout(&wide, &fmt, 1200.0, size_px * 3.0)
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.widthIncludingTrailingWhitespace.ceil() as i32;
            }
        }
        (text.chars().count() as f32 * size_px).ceil() as i32
    }
}

struct DWriteItem<'a> {
    text: &'a str,
    rc: RECT,
    size_px: f32,
    weight: DWRITE_FONT_WEIGHT,
    color: COLORREF,
    center: bool,
}

thread_local! {
    static OVERLAY_DW: RefCell<Option<OverlayDWrite>> = const { RefCell::new(None) };
}

unsafe fn with_dwrite<R>(f: impl FnOnce(&OverlayDWrite) -> R) -> Option<R> {
    OVERLAY_DW.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = OverlayDWrite::create();
        }
        slot.as_ref().map(f)
    })
}

unsafe fn measure_text_px(text: &str, size_px: f32, weight: DWRITE_FONT_WEIGHT) -> i32 {
    with_dwrite(|dw| dw.measure_width(text, size_px, weight))
        .unwrap_or_else(|| (text.chars().count() as f32 * size_px).ceil() as i32)
}

unsafe fn measure_wrapped_height_px(
    text: &str,
    size_px: f32,
    weight: DWRITE_FONT_WEIGHT,
    max_w: f32,
) -> i32 {
    with_dwrite(|dw| dw.measure_wrapped_height(text, size_px, weight, max_w))
        .unwrap_or_else(|| (size_px * 2.0).ceil() as i32)
}

unsafe fn draw_dwrite_wrapped(
    mem_dc: HDC,
    w: i32,
    h: i32,
    text: &str,
    rc: RECT,
    size_px: f32,
    weight: DWRITE_FONT_WEIGHT,
    color: COLORREF,
) {
    let _ = with_dwrite(|dw| {
        let Some(fmt) = dw.make_wrap_format(size_px, weight) else {
            return;
        };
        let sub_rc = WinRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        if dw
            .dc_target
            .BindDC(WinHdc(mem_dc as *mut _), &sub_rc)
            .is_err()
        {
            return;
        }
        dw.dc_target.BeginDraw();
        let r = (color & 0xFF) as f32 / 255.0;
        let g = ((color >> 8) & 0xFF) as f32 / 255.0;
        let b = ((color >> 16) & 0xFF) as f32 / 255.0;
        if let Ok(brush) = dw
            .dc_target
            .CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a: 1.0 }, None)
        {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout_rc = D2D_RECT_F {
                left: rc.left as f32,
                top: rc.top as f32,
                right: rc.right as f32,
                bottom: rc.bottom as f32,
            };
            dw.dc_target.DrawText(
                &wide,
                &fmt,
                &layout_rc,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = dw.dc_target.EndDraw(None, None);
    });
}

unsafe fn draw_dwrite_batch(mem_dc: HDC, w: i32, h: i32, items: &[DWriteItem<'_>]) {
    draw_dwrite_batch_alpha(mem_dc, w, h, items, 1.0);
}

unsafe fn draw_dwrite_batch_alpha(
    mem_dc: HDC,
    w: i32,
    h: i32,
    items: &[DWriteItem<'_>],
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if items.is_empty() || a <= 0.01 {
        return;
    }
    let _ = with_dwrite(|dw| {
        let sub_rc = WinRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        if dw
            .dc_target
            .BindDC(WinHdc(mem_dc as *mut _), &sub_rc)
            .is_err()
        {
            return;
        }
        dw.dc_target.BeginDraw();
        for item in items {
            let Some(fmt) = dw.make_format(item.size_px, item.weight, item.center) else {
                continue;
            };
            let r = (item.color & 0xFF) as f32 / 255.0;
            let g = ((item.color >> 8) & 0xFF) as f32 / 255.0;
            let b = ((item.color >> 16) & 0xFF) as f32 / 255.0;
            if let Ok(brush) = dw
                .dc_target
                .CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a }, None)
            {
                let wide: Vec<u16> = item.text.encode_utf16().collect();
                let layout_rc = D2D_RECT_F {
                    left: item.rc.left as f32,
                    top: item.rc.top as f32,
                    right: item.rc.right as f32,
                    bottom: item.rc.bottom as f32,
                };
                dw.dc_target.DrawText(
                    &wide,
                    &fmt,
                    &layout_rc,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        let _ = dw.dc_target.EndDraw(None, None);
    });
}

/// 超长实时字幕从左侧裁去旧词并补 `…`，始终保留最新说出的尾部内容。
unsafe fn fit_preview_tail(text: &str, size_px: f32, max_w: i32) -> (String, i32) {
    let full_w = measure_text_px(text, size_px, DWRITE_FONT_WEIGHT_NORMAL);
    if full_w <= max_w {
        return (text.to_string(), full_w);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        let cand: String = std::iter::once('…').chain(chars[mid..].iter().copied()).collect();
        let w = measure_text_px(&cand, size_px, DWRITE_FONT_WEIGHT_NORMAL);
        if w <= max_w {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let fitted: String = std::iter::once('…')
        .chain(chars[lo.min(chars.len())..].iter().copied())
        .collect();
    let fw = measure_text_px(&fitted, size_px, DWRITE_FONT_WEIGHT_NORMAL);
    (fitted, fw)
}

unsafe fn voice_bar_mode_of(rt: &OverlayRuntime) -> Option<voice_bar::VoiceBarMode<'_>> {
    match &rt.kind {
        OverlayKind::IdleBar => Some(voice_bar::VoiceBarMode::Idle {
            hovered: rt.bar_hovered,
            pressed: rt.pointer.active && rt.pointer.down_on_idle && !rt.pointer.dragging,
        }),
        OverlayKind::Listening {
            hold_mode,
            badge,
            on_badge,
            ..
        } => Some(voice_bar::VoiceBarMode::Listening {
            hold_mode: *hold_mode,
            controls_alpha: if *hold_mode { 0.0 } else { rt.stop_alpha },
            badge: badge.as_deref(),
            badge_clickable: on_badge.is_some(),
        }),
        OverlayKind::Recognizing { badge } => Some(voice_bar::VoiceBarMode::Recognizing {
            badge: badge.as_deref(),
        }),
        _ => None,
    }
}

unsafe fn notice_target_pill_dp(text: &str, sub: Option<&str>, dpi: u32) -> (f32, f32) {
    let mut text_w = measure_text_px(text, dpf(12.0, dpi), DWRITE_FONT_WEIGHT_MEDIUM) as f32;
    if let Some(s) = sub {
        text_w = text_w.max(measure_text_px(s, dpf(10.8, dpi), DWRITE_FONT_WEIGHT_NORMAL) as f32);
    }
    let text_dp = text_w * 96.0 / (dpi.max(96) as f32);
    let pill_w_dp = (44.0 + text_dp).clamp(104.0, 336.0);
    let pill_h_dp = if sub.is_some() { 48.0 } else { 32.0 };
    (pill_w_dp, pill_h_dp)
}

fn is_pill_family(kind: &OverlayKind) -> bool {
    matches!(
        kind,
        OverlayKind::IdleBar
            | OverlayKind::Listening { .. }
            | OverlayKind::Recognizing { .. }
            | OverlayKind::Notice { .. }
    )
}

unsafe fn target_pill_dp_for_rt(rt: &OverlayRuntime) -> Option<(f32, f32)> {
    if let Some(mode) = voice_bar_mode_of(rt) {
        Some(voice_bar::target_pill_dp(mode, rt.dpi))
    } else if let OverlayKind::Notice { text, sub, .. } = &rt.kind {
        Some(notice_target_pill_dp(text, sub.as_deref(), rt.dpi))
    } else {
        None
    }
}

unsafe fn clamp_to_monitor_work(base_cx: i32, base_bottom: i32, w: i32, h: i32, dpi: u32) -> (i32, i32) {
    let mut x = base_cx - w / 2;
    let mut y = base_bottom - h;
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let mon = MonitorFromPoint(
        POINT {
            x: base_cx,
            y: base_bottom.saturating_sub(10),
        },
        MONITOR_DEFAULTTONEAREST,
    );
    if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
        let work = mi.rcWork;
        let margin = dp(8, dpi);
        if work.right > work.left {
            x = x.clamp(
                work.left + margin,
                (work.right - w - margin).max(work.left + margin),
            );
            y = y.clamp(
                work.top + margin,
                (work.bottom - h - margin).max(work.top + margin),
            );
        }
    }
    (x, y)
}

unsafe fn measure_window_px(
    kind: &OverlayKind,
    pill_w_dp: f32,
    pill_h_dp: f32,
    bar_hovered: bool,
    bar_pressed: bool,
    preview_text: &str,
    dpi: u32,
) -> (i32, i32) {
    match kind {
        OverlayKind::Hidden => (10, 10),
        OverlayKind::IdleBar => voice_bar::measure_window(
            pill_w_dp,
            pill_h_dp,
            voice_bar::VoiceBarMode::Idle {
                hovered: bar_hovered,
                pressed: bar_pressed,
            },
            "",
            dpi,
        ),
        OverlayKind::Listening {
            hold_mode,
            badge,
            on_badge,
            ..
        } => voice_bar::measure_window(
            pill_w_dp,
            pill_h_dp,
            voice_bar::VoiceBarMode::Listening {
                hold_mode: *hold_mode,
                controls_alpha: if *hold_mode { 0.0 } else { 1.0 },
                badge: badge.as_deref(),
                badge_clickable: on_badge.is_some(),
            },
            preview_text,
            dpi,
        ),
        OverlayKind::Recognizing { badge } => voice_bar::measure_window(
            pill_w_dp,
            pill_h_dp,
            voice_bar::VoiceBarMode::Recognizing {
                badge: badge.as_deref(),
            },
            preview_text,
            dpi,
        ),
        OverlayKind::TranslateCard { text, loading, .. } => {
            let card_w = dp(380, dpi);
            let body = if *loading { "正在翻译…" } else { text.as_str() };
            let text_max_w = (card_w - dp(36, dpi)) as f32;
            let body_h = measure_wrapped_height_px(
                body,
                dpf(13.5, dpi),
                DWRITE_FONT_WEIGHT_NORMAL,
                text_max_w,
            )
            .clamp(dp(24, dpi), dp(220, dpi));
            let card_h = dp(42, dpi) + body_h + dp(20, dpi);
            (card_w + dp(28, dpi), card_h + dp(26, dpi))
        }
        OverlayKind::Notice { text, sub, .. } => {
            let (tw, th) = notice_target_pill_dp(text, sub.as_deref(), dpi);
            let pw = if pill_w_dp > 1.0 { pill_w_dp } else { tw };
            let ph = if pill_h_dp > 1.0 { pill_h_dp } else { th };
            let win_w = (dpf(pw + voice_bar::PAD_X_DP * 2.0, dpi)).ceil() as i32;
            let win_h =
                (dpf(ph + voice_bar::PAD_TOP_DP + voice_bar::PAD_BOTTOM_DP, dpi)).ceil() as i32;
            (win_w.max(dp(36, dpi)), win_h.max(dp(30, dpi)))
        }
        OverlayKind::Conflict { .. } => (dp(366, dpi), dp(106, dpi)),
    }
}

/// 默认停靠位置：主显示器/前台窗口底部居中偏上（待机灵动浮岛紧贴任务栏上方，克制不挡视线）
unsafe fn compute_position(w: i32, h: i32, dpi: u32, for_idle_dock: bool) -> (i32, i32, u32) {
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let fg = GetForegroundWindow();
    let mon = if !for_idle_dock && !fg.is_null() {
        MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
    } else {
        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST)
    };
    let mut mon_dpi = dpi;
    if !mon.is_null() {
        let mut dx = 96u32;
        let mut dy = 96u32;
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx >= 96 {
            mon_dpi = dx;
        }
        GetMonitorInfoW(mon, &mut mi);
    }
    let work = mi.rcWork;
    let margin = dp(10, mon_dpi);

    let mut fr: RECT = std::mem::zeroed();
    let (mut x, mut y) = if for_idle_dock {
        let cx = (work.left + work.right) / 2 - w / 2;
        let cy = work.bottom - h - dp(6, mon_dpi);
        (cx, cy)
    } else if !fg.is_null() && GetWindowRect(fg, &mut fr) != 0 && (fr.right - fr.left) > 260 {
        let cx = (fr.left + fr.right) / 2 - w / 2;
        let bottom_ref = fr.bottom.min(work.bottom);
        let cy = bottom_ref - h - dp(26, mon_dpi);
        (cx, cy)
    } else {
        let cx = (work.left + work.right) / 2 - w / 2;
        let cy = work.bottom - h - dp(28, mon_dpi);
        (cx, cy)
    };

    if work.right > work.left {
        x = x.clamp(
            work.left + margin,
            (work.right - w - margin).max(work.left + margin),
        );
        y = y.clamp(
            work.top + margin,
            (work.bottom - h - margin).max(work.top + margin),
        );
    }
    (x, y, mon_dpi)
}

unsafe fn sync_bar_window_bounds(rt: &mut OverlayRuntime) {
    let pressed = rt.pointer.active && rt.pointer.down_on_idle && !rt.pointer.dragging;
    let (w, h) = measure_window_px(
        &rt.kind,
        rt.pill_w_dp,
        rt.pill_h_dp,
        rt.bar_hovered,
        pressed,
        &rt.preview_text,
        rt.dpi,
    );
    let (x, y) = clamp_to_monitor_work(rt.base_cx, rt.base_bottom, w, h, rt.dpi);
    rt.win_x = x;
    rt.win_y = y;
    rt.win_w = w;
    rt.win_h = h;
}

unsafe fn enter_idle_bar(hwnd: HWND, shake_at: Option<POINT>) {
    KillTimer(hwnd, TIMER_AUTOHIDE_ID);
    KillTimer(hwnd, TIMER_HOLD_ID);
    KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);
    crate::voice::hook::set_overlay_escape_active(false);

    let (need_show, need_anim, start_shake_hide) = {
        let Ok(mut rt) = state().lock() else { return };
        let allow_idle = match rt.dock.mode {
            DockMode::Always => true,
            DockMode::Shake => shake_at.is_some(),
            DockMode::Off => false,
        };
        if !allow_idle {
            KillTimer(hwnd, TIMER_ANIM_ID);
            rt.visible = false;
            rt.shake_shown = false;
            rt.kind = OverlayKind::Hidden;
            rt.hover_btn = None;
            rt.bar_hovered = false;
            rt.btn_rects.clear();
            rt.preview_text.clear();
            rt.bars = [0.0; BAR_COUNT];
            rt.stop_alpha = 0.0;
            rt.voice_amp = 0.0;
            rt.pointer = PointerGesture::default();
            drop(rt);
            ShowWindow(hwnd, SW_HIDE);
            return;
        }

        let was_visible = rt.visible;
        let was_bar = is_pill_family(&rt.kind);
        rt.kind = OverlayKind::IdleBar;
        rt.shake_shown = shake_at.is_some();
        rt.accent = rt.dock.accent;
        rt.light = rt.dock.light;
        rt.preview_text.clear();
        rt.hover_btn = None;
        rt.bars = [0.0; BAR_COUNT];
        rt.stop_alpha = 0.0;
        rt.voice_amp = 0.0;
        rt.pointer = PointerGesture::default();

        let cur_dpi = GetDpiForWindow(hwnd);
        if cur_dpi >= 96 {
            rt.dpi = cur_dpi;
        }
        if let Some(pt) = shake_at {
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let mut dx = 96u32;
                let mut dy = 96u32;
                if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx >= 96 {
                    rt.dpi = dx;
                }
            }
        }
        let target_mode = voice_bar::VoiceBarMode::Idle {
            hovered: rt.bar_hovered,
            pressed: false,
        };
        let (tw, th) = voice_bar::target_pill_dp(target_mode, rt.dpi);
        rt.target_pill_w_dp = tw;
        rt.target_pill_h_dp = th;
        if !was_visible || !was_bar {
            rt.pill_w_dp = tw;
            rt.pill_h_dp = th;
        }

        let (est_w, est_h) = measure_window_px(
            &rt.kind,
            rt.pill_w_dp,
            rt.pill_h_dp,
            rt.bar_hovered,
            false,
            "",
            rt.dpi,
        );
        if let Some(pt) = shake_at {
            rt.base_cx = pt.x;
            rt.base_bottom = pt.y + est_h + dp(8, rt.dpi);
        } else if let Some((cx, bottom)) = rt.custom_anchor {
            rt.base_cx = cx;
            rt.base_bottom = bottom;
            let mon = MonitorFromPoint(POINT { x: cx, y: bottom.saturating_sub(10) }, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let mut dx = 96u32;
                let mut dy = 96u32;
                if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx >= 96 {
                    rt.dpi = dx;
                }
            }
        } else if !was_visible || rt.base_bottom <= 0 {
            let (cx, cy, mon_dpi) = compute_position(est_w, est_h, rt.dpi, true);
            rt.dpi = mon_dpi;
            let (w2, h2) = measure_window_px(&rt.kind, rt.pill_w_dp, rt.pill_h_dp, rt.bar_hovered, false, "", rt.dpi);
            let (cx2, cy2, _) = compute_position(w2, h2, rt.dpi, true);
            rt.base_cx = cx2 + w2 / 2;
            rt.base_bottom = cy2 + h2;
            let _ = (cx, cy);
        }
        sync_bar_window_bounds(&mut rt);
        rt.visible = true;
        let animating = (rt.pill_w_dp - rt.target_pill_w_dp).abs() > 0.4
            || (rt.pill_h_dp - rt.target_pill_h_dp).abs() > 0.4;
        (!was_visible, animating, shake_at.is_some())
    };

    if need_anim {
        SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
    } else {
        KillTimer(hwnd, TIMER_ANIM_ID);
    }
    if start_shake_hide {
        SetTimer(hwnd, TIMER_SHAKE_HIDE_ID, SHAKE_AUTO_HIDE_MS, None);
    }
    if need_show {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    render_layered(hwnd);
    if need_show {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        );
    }
}

unsafe fn apply_sync_dock(hwnd: HWND) {
    let (action, enable_shake_timer) = {
        let Ok(mut rt) = state().lock() else { return };
        let Some(cfg) = rt.pending_dock.take() else { return };
        let mode = cfg.mode;
        let accent = cfg.accent;
        let light = cfg.light;
        rt.dock = cfg;
        rt.accent = accent;
        rt.light = light;
        if mode != DockMode::Shake {
            rt.shake.reset();
            rt.shake_shown = false;
        }
        let act = match (&rt.kind, mode) {
            (OverlayKind::Hidden, DockMode::Always) => 1,
            (OverlayKind::IdleBar, DockMode::Always) => 2,
            (OverlayKind::IdleBar, DockMode::Off | DockMode::Shake) => 3,
            _ => 0,
        };
        (act, mode == DockMode::Shake)
    };
    if enable_shake_timer {
        SetTimer(hwnd, TIMER_SHAKE_ID, 35, None);
    } else {
        KillTimer(hwnd, TIMER_SHAKE_ID);
        KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);
    }
    match action {
        1 => enter_idle_bar(hwnd, None),
        2 => render_layered(hwnd),
        3 => hide_completely(hwnd),
        _ => {}
    }
}

unsafe fn apply_pending_show(hwnd: HWND) {
    {
        let Ok(mut rt) = state().lock() else { return };
        let Some(req) = rt.pending.take() else { return };

        KillTimer(hwnd, TIMER_ANIM_ID);
        KillTimer(hwnd, TIMER_AUTOHIDE_ID);
        KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);

        let was_visible = rt.visible;
        let was_bar = is_pill_family(&rt.kind);
        let keep_preview = match (&rt.kind, &req.kind) {
            (OverlayKind::Listening { meter: a, .. }, OverlayKind::Listening { meter: b, .. }) => {
                Arc::ptr_eq(a, b)
            }
            (OverlayKind::Listening { .. }, OverlayKind::Recognizing { .. }) => true,
            _ => false,
        };
        let next_is_bar = is_pill_family(&req.kind);
        let keep_anchor = rt.custom_anchor.is_some()
            || keep_preview
            || (was_visible && was_bar && next_is_bar)
            || (matches!(req.kind, OverlayKind::TranslateCard { .. })
                && matches!(rt.kind, OverlayKind::TranslateCard { .. }));

        if !keep_preview {
            rt.preview_text.clear();
        }
        let was_hold_listening = matches!(
            rt.kind,
            OverlayKind::Listening {
                hold_mode: true,
                ..
            }
        );
        // 若正在通过长按待机条进入录音态，保留 pointer.hold_fired 以便松手立即结束/取消/锁定
        let preserve_hold_pointer = rt.pointer.active
            && rt.pointer.hold_fired
            && matches!(
                req.kind,
                OverlayKind::Listening {
                    hold_mode: true,
                    ..
                }
            );
        if !preserve_hold_pointer {
            rt.pointer = PointerGesture::default();
        }

        rt.kind = req.kind;
        rt.anchor = req.anchor;
        rt.accent = req.accent;
        rt.light = req.light;
        rt.hover_btn = None;
        rt.btn_rects.clear();
        match &rt.kind {
            OverlayKind::Listening { hold_mode: true, .. } => {
                rt.stop_alpha = 0.0;
            }
            OverlayKind::Listening { hold_mode: false, .. } => {
                // 仅当胶囊已展开到位（宽度足够容纳左右按钮）才立即显现，否则等撑开后平滑淡入避免撞车
                if !was_hold_listening && was_visible && was_bar && rt.pill_w_dp >= 118.0 {
                    rt.stop_alpha = 1.0;
                } else {
                    rt.stop_alpha = 0.0;
                }
            }
            _ => {
                rt.stop_alpha = 0.0;
            }
        }

        if matches!(rt.kind, OverlayKind::Hidden) {
            drop(rt);
            enter_idle_bar(hwnd, None);
            return;
        }
        crate::voice::hook::set_overlay_escape_active(matches!(
            rt.kind,
            OverlayKind::TranslateCard { .. }
        ));

        let cur_dpi = GetDpiForWindow(hwnd);
        if cur_dpi >= 96 {
            rt.dpi = cur_dpi;
        }

        // 计算目标胶囊逻辑尺寸（所有浮岛态含短提示共用同一颗基础胶囊，原地丝滑缩放展开）
        let init_pop_from_hidden = (!was_visible || !was_bar)
            && matches!(rt.kind, OverlayKind::Listening { .. } | OverlayKind::Notice { .. });
        if let Some((tw, th)) = target_pill_dp_for_rt(&rt) {
            rt.target_pill_w_dp = tw;
            rt.target_pill_h_dp = th;
            if init_pop_from_hidden {
                rt.pill_w_dp = tw * 0.84;
                rt.pill_h_dp = th * 0.88;
            } else if !was_visible || !was_bar {
                rt.pill_w_dp = tw;
                rt.pill_h_dp = th;
            }
        }
        rt.notice_fade = if matches!(rt.kind, OverlayKind::Notice { .. }) {
            if was_visible && was_bar { 0.0 } else { 0.25 }
        } else {
            1.0
        };

        let pressed = rt.pointer.active && rt.pointer.down_on_idle && !rt.pointer.dragging;
        let (est_w, est_h) = measure_window_px(
            &rt.kind,
            rt.target_pill_w_dp.max(rt.pill_w_dp),
            rt.target_pill_h_dp.max(rt.pill_h_dp),
            rt.bar_hovered,
            pressed,
            &rt.preview_text,
            rt.dpi,
        );
        if !keep_anchor || rt.base_bottom <= 0 {
            let (_, _, mon_dpi) = compute_position(est_w, est_h, rt.dpi, matches!(rt.kind, OverlayKind::IdleBar));
            rt.dpi = mon_dpi;
        } else if let Some((cx, bottom)) = rt.custom_anchor {
            rt.base_cx = cx;
            rt.base_bottom = bottom;
        }

        if let Some((tw, th)) = target_pill_dp_for_rt(&rt) {
            rt.target_pill_w_dp = tw;
            rt.target_pill_h_dp = th;
            if init_pop_from_hidden {
                rt.pill_w_dp = tw * 0.84;
                rt.pill_h_dp = th * 0.88;
            } else if !was_visible || !was_bar {
                rt.pill_w_dp = tw;
                rt.pill_h_dp = th;
            }
        }

        let (w, h) = measure_window_px(
            &rt.kind,
            rt.pill_w_dp,
            rt.pill_h_dp,
            rt.bar_hovered,
            pressed,
            &rt.preview_text,
            rt.dpi,
        );
        let (x, y) = if keep_anchor && rt.base_bottom > 0 {
            clamp_to_monitor_work(rt.base_cx, rt.base_bottom, w, h, rt.dpi)
        } else {
            let (cx, cy, _) = compute_position(w, h, rt.dpi, matches!(rt.kind, OverlayKind::IdleBar));
            rt.base_cx = cx + w / 2;
            rt.base_bottom = cy + h;
            (cx, cy)
        };
        rt.win_x = x;
        rt.win_y = y;
        rt.win_w = w;
        rt.win_h = h;

        if !was_visible || !matches!(rt.kind, OverlayKind::Listening { .. }) {
            rt.bars = [0.0; BAR_COUNT];
            rt.voice_amp = 0.0;
            rt.wave_phase = 0.0;
            rt.anim_tick = 0;
        }

        let timer_plan = match &rt.kind {
            OverlayKind::IdleBar => {
                let animating = (rt.pill_w_dp - rt.target_pill_w_dp).abs() > 0.4
                    || (rt.pill_h_dp - rt.target_pill_h_dp).abs() > 0.4;
                (animating.then_some(16u32), None)
            }
            OverlayKind::Listening { .. } => (Some(20u32), None),
            OverlayKind::Recognizing { .. } => (Some(28u32), None),
            OverlayKind::TranslateCard {
                pinned, loading, ..
            } => {
                let hide = if *pinned || *loading {
                    None
                } else {
                    Some(28_000u32)
                };
                (None, hide)
            }
            OverlayKind::Notice { auto_hide_ms, .. } => {
                let animating = (rt.pill_w_dp - rt.target_pill_w_dp).abs() > 0.4
                    || (rt.pill_h_dp - rt.target_pill_h_dp).abs() > 0.4
                    || rt.notice_fade < 0.99;
                (animating.then_some(16u32), (*auto_hide_ms > 0).then_some(*auto_hide_ms))
            }
            OverlayKind::Conflict { .. } => (None, Some(9_500u32)),
            OverlayKind::Hidden => (None, None),
        };
        if let Some(anim_ms) = timer_plan.0 {
            SetTimer(hwnd, TIMER_ANIM_ID, anim_ms, None);
        }
        if let Some(hide_ms) = timer_plan.1 {
            SetTimer(hwnd, TIMER_AUTOHIDE_ID, hide_ms, None);
        }

        rt.visible = true;
    }

    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    render_layered(hwnd);
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        0,
        0,
        0,
        0,
        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
    );
}

unsafe fn apply_preview_resize(hwnd: HWND) {
    let should_render = {
        let Ok(mut rt) = state().lock() else { return };
        if !rt.visible
            || !matches!(
                rt.kind,
                OverlayKind::Listening { .. } | OverlayKind::Recognizing { .. }
            )
        {
            false
        } else {
            sync_bar_window_bounds(&mut rt);
            true
        }
    };
    if should_render {
        render_layered(hwnd);
    }
}

unsafe fn hide_completely(hwnd: HWND) {
    KillTimer(hwnd, TIMER_ANIM_ID);
    KillTimer(hwnd, TIMER_AUTOHIDE_ID);
    KillTimer(hwnd, TIMER_HOLD_ID);
    KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);
    crate::voice::hook::set_overlay_escape_active(false);
    if let Ok(mut rt) = state().lock() {
        rt.visible = false;
        rt.shake_shown = false;
        rt.kind = OverlayKind::Hidden;
        rt.hover_btn = None;
        rt.bar_hovered = false;
        rt.btn_rects.clear();
        rt.preview_text.clear();
        rt.bars = [0.0; BAR_COUNT];
        rt.stop_alpha = 0.0;
        rt.voice_amp = 0.0;
        rt.pointer = PointerGesture::default();
    }
    ShowWindow(hwnd, SW_HIDE);
}

unsafe fn hide_now(hwnd: HWND) {
    enter_idle_bar(hwnd, None);
}

unsafe fn map_5_to_11_bands(b5: [f32; 5]) -> [f32; BAR_COUNT] {
    let sample = |pos: f32| -> f32 {
        let p = pos.clamp(0.0, 4.0);
        let i0 = p.floor() as usize;
        let i1 = (i0 + 1).min(4);
        let frac = p - i0 as f32;
        b5[i0] * (1.0 - frac) + b5[i1] * frac
    };
    let mut out = [0.0f32; BAR_COUNT];
    for i in 0..BAR_COUNT {
        let pos = (i as f32) * 4.0 / ((BAR_COUNT - 1) as f32);
        out[i] = sample(pos);
    }
    out
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_APP_OVERLAY_UPDATE => {
            apply_pending_show(hwnd);
            0
        }
        WM_APP_OVERLAY_HIDE => {
            hide_now(hwnd);
            0
        }
        WM_APP_OVERLAY_PREVIEW => {
            apply_preview_resize(hwnd);
            0
        }
        WM_APP_OVERLAY_SYNC_DOCK => {
            apply_sync_dock(hwnd);
            0
        }
        WM_TIMER => {
            if wparam == TIMER_AUTOHIDE_ID {
                hide_now(hwnd);
                return 0;
            }
            if wparam == TIMER_SHAKE_HIDE_ID {
                KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);
                let should_hide = state()
                    .lock()
                    .map(|rt| {
                        rt.dock.mode == DockMode::Shake
                            && matches!(rt.kind, OverlayKind::IdleBar)
                            && !rt.bar_hovered
                            && !rt.pointer.active
                    })
                    .unwrap_or(false);
                if should_hide {
                    hide_completely(hwnd);
                }
                return 0;
            }
            if wparam == TIMER_SHAKE_ID {
                let lbtn_down = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
                let rbtn_down = (GetAsyncKeyState(VK_RBUTTON as i32) as u16 & 0x8000) != 0;
                let mut pt = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut pt) != 0 {
                    let triggered = {
                        let Ok(mut rt) = state().lock() else { return 0 };
                        if rt.dock.mode != DockMode::Shake
                            || !matches!(rt.kind, OverlayKind::Hidden)
                            || lbtn_down
                            || rbtn_down
                        {
                            rt.shake.reset();
                            false
                        } else {
                            rt.shake.feed(pt, Instant::now())
                        }
                    };
                    if triggered {
                        enter_idle_bar(hwnd, Some(pt));
                    }
                }
                return 0;
            }
            if wparam == TIMER_HOLD_ID {
                KillTimer(hwnd, TIMER_HOLD_ID);
                let start_cb = {
                    let Ok(mut rt) = state().lock() else { return 0 };
                    if rt.pointer.active
                        && rt.pointer.down_on_idle
                        && !rt.pointer.dragging
                        && !rt.pointer.hold_fired
                        && matches!(rt.kind, OverlayKind::IdleBar)
                    {
                        rt.pointer.hold_fired = true;
                        rt.dock.on_start.clone()
                    } else {
                        None
                    }
                };
                if let Some(cb) = start_cb {
                    cb(true);
                }
                return 0;
            }
            if wparam == TIMER_ANIM_ID {
                let mut active = false;
                let mut stop_timer = false;
                if let Ok(mut rt) = state().lock() {
                    if rt.visible {
                        rt.anim_tick = rt.anim_tick.wrapping_add(1);

                        // 顺滑克制的胶囊尺寸过渡（Idle ↔ Hover ↔ 长按纯声波 ↔ 点按口述 ↔ 识别 ↔ 原框短提示）
                        if is_pill_family(&rt.kind) {
                            let dw = rt.target_pill_w_dp - rt.pill_w_dp;
                            let dh = rt.target_pill_h_dp - rt.pill_h_dp;
                            let is_notice = matches!(rt.kind, OverlayKind::Notice { .. });
                            let mut pill_moving = false;
                            if dw.abs() > 0.35 || dh.abs() > 0.35 {
                                rt.pill_w_dp += dw * 0.30;
                                rt.pill_h_dp += dh * 0.30;
                                sync_bar_window_bounds(&mut rt);
                                active = true;
                                pill_moving = true;
                            } else if dw.abs() > 0.0 || dh.abs() > 0.0 {
                                rt.pill_w_dp = rt.target_pill_w_dp;
                                rt.pill_h_dp = rt.target_pill_h_dp;
                                sync_bar_window_bounds(&mut rt);
                                active = true;
                            }

                            if is_notice {
                                // 等原基础框撑开过半后再柔顺淡入图标与文字，避免窄框挤字生硬闪现
                                let w_ratio = if rt.target_pill_w_dp > 1.0 {
                                    (rt.pill_w_dp / rt.target_pill_w_dp).clamp(0.0, 1.0)
                                } else {
                                    1.0
                                };
                                if w_ratio >= 0.72 && rt.notice_fade < 1.0 {
                                    rt.notice_fade = (rt.notice_fade + 0.16).min(1.0);
                                    active = true;
                                }
                                if !pill_moving && rt.notice_fade >= 0.99 {
                                    rt.notice_fade = 1.0;
                                    stop_timer = true;
                                }
                            } else if !pill_moving && matches!(rt.kind, OverlayKind::IdleBar) {
                                stop_timer = true;
                            }
                        }

                        let sampled: Option<(bool, f32, [f32; 5])> = match &rt.kind {
                            OverlayKind::Listening {
                                meter, hold_mode, ..
                            } => {
                                let lvl = (meter
                                    .level_permille
                                    .load(std::sync::atomic::Ordering::Relaxed)
                                    as f32)
                                    / 1000.0;
                                let mut arr = [0.0f32; 5];
                                for i in 0..5 {
                                    arr[i] = (meter.bands[i]
                                        .load(std::sync::atomic::Ordering::Relaxed)
                                        as f32)
                                        / 1000.0;
                                }
                                Some((*hold_mode, lvl, arr))
                            }
                            OverlayKind::Recognizing { .. } => {
                                active = true;
                                None
                            }
                            _ => None,
                        };
                        if let Some((hold_mode, lvl, b5)) = sampled {
                            let target_stop = if !hold_mode && rt.pill_w_dp >= 112.0 {
                                1.0f32
                            } else {
                                0.0f32
                            };
                            if (rt.stop_alpha - target_stop).abs() > 0.01 {
                                rt.stop_alpha += (target_stop - rt.stop_alpha) * 0.30;
                            } else {
                                rt.stop_alpha = target_stop;
                            }

                            let raw_bands = map_5_to_11_bands(b5);
                            let voice = lvl.clamp(0.0, 1.0);
                            let target_amp = if voice >= 0.03 { voice } else { 0.0 };
                            let amp_alpha = if target_amp > rt.voice_amp { 0.50 } else { 0.22 };
                            rt.voice_amp = rt.voice_amp * (1.0 - amp_alpha) + target_amp * amp_alpha;
                            if rt.voice_amp < 0.012 {
                                rt.voice_amp = 0.0;
                            }

                            // 无论长按录音还是点按口述：未开口时始终轻柔流动显示正在运行，开口后随人声大幅跃动
                            let phase_step = 0.11 + rt.voice_amp * 0.26;
                            rt.wave_phase += phase_step;

                            let mut raw_target = [0.0f32; BAR_COUNT];
                            let mid = (BAR_COUNT - 1) as f32 * 0.5;
                            let band_avg =
                                raw_bands.iter().copied().sum::<f32>() / BAR_COUNT as f32;
                            let active_gain = if rt.voice_amp >= 0.015 {
                                (0.38 + 0.62 * rt.voice_amp.powf(0.54)).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            for i in 0..BAR_COUNT {
                                let dist = (i as f32 - mid).abs();
                                let env = 0.42 + 0.58 * SYMMETRIC_ENVELOPE[i];
                                // 待声态轻柔呼吸波（0.10 ~ 0.26），清晰表明麦克风运行中且温和不吵闹
                                let idle_wave = 0.5
                                    + 0.5 * (rt.wave_phase * 0.85 - i as f32 * 0.72).sin();
                                let idle_level = (0.09 + 0.17 * idle_wave) * env;
                                if active_gain > 0.0 {
                                    let band_delta =
                                        ((raw_bands[i] - band_avg) * 0.52).clamp(-0.24, 0.26);
                                    let wave =
                                        0.42 + 0.58 * (rt.wave_phase - dist * 0.78).sin();
                                    let speak_level =
                                        (active_gain * env * wave + band_delta * active_gain)
                                            .clamp(0.14, 1.0);
                                    raw_target[i] = idle_level.max(speak_level);
                                } else {
                                    raw_target[i] = idle_level;
                                }
                            }
                            let mut smoothed = raw_target;
                            for i in 0..BAR_COUNT {
                                let left = raw_target[i.saturating_sub(1)];
                                let right = raw_target[(i + 1).min(BAR_COUNT - 1)];
                                smoothed[i] =
                                    (left * 0.14 + raw_target[i] * 0.72 + right * 0.14)
                                        .clamp(0.06, 1.0);
                            }
                            for i in 0..BAR_COUNT {
                                let t = smoothed[i];
                                let a = if t > rt.bars[i] { 0.48 } else { 0.24 };
                                rt.bars[i] = rt.bars[i] * (1.0 - a) + t * a;
                            }
                            active = true;
                        }
                    }
                }
                if stop_timer {
                    KillTimer(hwnd, TIMER_ANIM_ID);
                }
                if active {
                    render_layered(hwnd);
                }
                return 0;
            }
            0
        }
        WM_MOUSEMOVE => {
            let mx = (lparam & 0xFFFF) as i16 as i32;
            let my = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut cursor_pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cursor_pt);

            let mut moved_to: Option<(i32, i32)> = None;
            let mut need_render = false;
            let mut start_anim = false;
            let mut kill_hold = false;

            if let Ok(mut rt) = state().lock() {
                if rt.pointer.active && rt.pointer.hold_fired {
                    // 长按纯声波态无按钮：按住直接录音，松手发送，右键/Esc 取消
                } else if rt.pointer.active
                    && !rt.pointer.hold_fired
                    && (rt.pointer.down_on_idle || rt.pointer.down_on_listening_stop)
                {
                    let dx = cursor_pt.x - rt.pointer.down_screen.x;
                    let dy = cursor_pt.y - rt.pointer.down_screen.y;
                    let thresh = dp(6, rt.dpi);
                    if !rt.pointer.dragging && (dx.abs() >= thresh || dy.abs() >= thresh) {
                        rt.pointer.dragging = true;
                        kill_hold = true;
                    }
                    if rt.pointer.dragging {
                        let new_cx = rt.pointer.start_base_cx + dx;
                        let new_bottom = rt.pointer.start_base_bottom + dy;
                        let (nx, ny) =
                            clamp_to_monitor_work(new_cx, new_bottom, rt.win_w, rt.win_h, rt.dpi);
                        rt.win_x = nx;
                        rt.win_y = ny;
                        rt.base_cx = nx + rt.win_w / 2;
                        rt.base_bottom = ny + rt.win_h;
                        rt.custom_anchor = Some((rt.base_cx, rt.base_bottom));
                        moved_to = Some((nx, ny));
                    }
                } else {
                    let hit = rt
                        .btn_rects
                        .iter()
                        .find(|(_, r)| mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom)
                        .map(|(id, _)| *id);
                    if hit != rt.hover_btn {
                        rt.hover_btn = hit;
                        need_render = true;
                    }
                    let next_bar_hover =
                        matches!(rt.kind, OverlayKind::IdleBar) && hit == Some(BtnId::BarBody);
                    if next_bar_hover != rt.bar_hovered {
                        rt.bar_hovered = next_bar_hover;
                        if next_bar_hover && rt.shake_shown {
                            KillTimer(hwnd, TIMER_SHAKE_HIDE_ID);
                        }
                        let (tw, th) = voice_bar::target_pill_dp(
                            voice_bar::VoiceBarMode::Idle {
                                hovered: rt.bar_hovered,
                                pressed: rt.pointer.active
                                    && rt.pointer.down_on_idle
                                    && !rt.pointer.dragging,
                            },
                            rt.dpi,
                        );
                        rt.target_pill_w_dp = tw;
                        rt.target_pill_h_dp = th;
                        start_anim = true;
                        need_render = true;
                    }
                }
            }

            if kill_hold {
                KillTimer(hwnd, TIMER_HOLD_ID);
            }
            if let Some((nx, ny)) = moved_to {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                );
                return 0;
            }

            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            if start_anim {
                SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
            }
            if need_render {
                render_layered(hwnd);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut need_render = false;
            let mut start_anim = false;
            let mut restart_shake_hide = false;
            if let Ok(mut rt) = state().lock() {
                if rt.hover_btn.is_some() {
                    rt.hover_btn = None;
                    need_render = true;
                }
                if rt.bar_hovered && !rt.pointer.active {
                    rt.bar_hovered = false;
                    if matches!(rt.kind, OverlayKind::IdleBar) {
                        if rt.dock.mode == DockMode::Shake && rt.shake_shown {
                            restart_shake_hide = true;
                        }
                        let (tw, th) = voice_bar::target_pill_dp(
                            voice_bar::VoiceBarMode::Idle {
                                hovered: false,
                                pressed: false,
                            },
                            rt.dpi,
                        );
                        rt.target_pill_w_dp = tw;
                        rt.target_pill_h_dp = th;
                        start_anim = true;
                        need_render = true;
                    }
                }
            }
            if restart_shake_hide {
                SetTimer(hwnd, TIMER_SHAKE_HIDE_ID, 2200, None);
            }
            if start_anim {
                SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
            }
            if need_render {
                render_layered(hwnd);
            }
            0
        }
        WM_SETCURSOR => {
            let on_btn = state()
                .lock()
                .map(|rt| rt.hover_btn.is_some() || rt.pointer.dragging)
                .unwrap_or(false);
            SetCursor(LoadCursorW(
                null_mut(),
                if on_btn { IDC_HAND } else { IDC_ARROW },
            ));
            1
        }
        WM_LBUTTONDOWN => {
            let mx = (lparam & 0xFFFF) as i16 as i32;
            let my = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut cursor_pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cursor_pt);

            let (should_capture, start_hold_timer, need_anim) = {
                let Ok(mut rt) = state().lock() else { return 0 };
                let hit = rt
                    .btn_rects
                    .iter()
                    .find(|(_, r)| mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom)
                    .map(|(id, _)| *id);

                match (&rt.kind, hit) {
                    (OverlayKind::IdleBar, Some(BtnId::BarBody)) => {
                        rt.pointer = PointerGesture {
                            active: true,
                            down_screen: cursor_pt,
                            start_base_cx: rt.base_cx,
                            start_base_bottom: rt.base_bottom,
                            dragging: false,
                            hold_fired: false,
                            down_on_idle: true,
                            down_on_listening_stop: false,
                            down_btn: Some(BtnId::BarBody),
                        };
                        let (tw, th) = voice_bar::target_pill_dp(
                            voice_bar::VoiceBarMode::Idle {
                                hovered: rt.bar_hovered,
                                pressed: true,
                            },
                            rt.dpi,
                        );
                        rt.target_pill_w_dp = tw;
                        rt.target_pill_h_dp = th;
                        (true, true, true)
                    }
                    (
                        OverlayKind::Listening {
                            hold_mode: false, ..
                        },
                        Some(BtnId::Confirm | BtnId::BarBody),
                    ) => {
                        rt.pointer = PointerGesture {
                            active: true,
                            down_screen: cursor_pt,
                            start_base_cx: rt.base_cx,
                            start_base_bottom: rt.base_bottom,
                            dragging: false,
                            hold_fired: false,
                            down_on_idle: false,
                            down_on_listening_stop: true,
                            down_btn: hit,
                        };
                        (true, false, false)
                    }
                    (OverlayKind::Listening { .. }, Some(btn @ (BtnId::Cancel | BtnId::Badge))) => {
                        rt.pointer = PointerGesture {
                            active: true,
                            down_screen: cursor_pt,
                            start_base_cx: rt.base_cx,
                            start_base_bottom: rt.base_bottom,
                            dragging: false,
                            hold_fired: false,
                            down_on_idle: false,
                            down_on_listening_stop: false,
                            down_btn: Some(btn),
                        };
                        (true, false, false)
                    }
                    _ => (false, false, false),
                }
            };

            if should_capture {
                SetCapture(hwnd);
            }
            if start_hold_timer {
                SetTimer(hwnd, TIMER_HOLD_ID, HOLD_THRESHOLD_MS, None);
            }
            if need_anim {
                SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
                render_layered(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let mx = (lparam & 0xFFFF) as i16 as i32;
            let my = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            KillTimer(hwnd, TIMER_HOLD_ID);

            enum UpAction {
                None,
                StartFromIdle { hold: bool, cb: Arc<dyn Fn(bool) + Send + Sync> },
                Run { hide: bool, cb: Option<Arc<dyn Fn() + Send + Sync>> },
            }

            let mut need_idle_restore_anim = false;
            let action = {
                let Ok(mut rt) = state().lock() else { return 0 };
                let gesture = std::mem::take(&mut rt.pointer);
                let hit = rt
                    .btn_rects
                    .iter()
                    .find(|(_, r)| mx >= r.left && mx <= r.right && my >= r.top && my <= r.bottom)
                    .map(|(id, _)| *id);

                if gesture.active && gesture.dragging {
                    if matches!(rt.kind, OverlayKind::IdleBar) {
                        let (tw, th) = voice_bar::target_pill_dp(
                            voice_bar::VoiceBarMode::Idle {
                                hovered: rt.bar_hovered,
                                pressed: false,
                            },
                            rt.dpi,
                        );
                        rt.target_pill_w_dp = tw;
                        rt.target_pill_h_dp = th;
                        need_idle_restore_anim = true;
                    }
                    UpAction::None
                } else if gesture.active && gesture.hold_fired {
                    // 长按松开：直接结束录音并识别上屏（右键或 Esc 可取消）
                    let cb = match &rt.kind {
                        OverlayKind::Listening { on_confirm, .. } => Some(Arc::clone(on_confirm)),
                        _ => rt.dock.on_stop.clone(),
                    };
                    UpAction::Run { hide: false, cb }
                } else if gesture.active && gesture.down_on_idle {
                    // 短按单击 → 展开并进入点击锁定录音态
                    if let Some(cb) = rt.dock.on_start.clone() {
                        UpAction::StartFromIdle { hold: false, cb }
                    } else {
                        need_idle_restore_anim = true;
                        UpAction::None
                    }
                } else if gesture.active && gesture.down_on_listening_stop {
                    // 录音中再点一下本体或完成键 → 结束录音并识别上屏
                    let cb = match &rt.kind {
                        OverlayKind::Listening { on_confirm, .. } => Some(Arc::clone(on_confirm)),
                        _ => rt.dock.on_stop.clone(),
                    };
                    UpAction::Run { hide: false, cb }
                } else {
                    let matched_down = |btn: BtnId| gesture.down_btn.is_none() || gesture.down_btn == Some(btn);
                    match (&rt.kind, hit) {
                        (OverlayKind::Listening { on_cancel, .. }, Some(BtnId::Cancel))
                            if matched_down(BtnId::Cancel) =>
                        {
                            UpAction::Run {
                                hide: false,
                                cb: Some(Arc::clone(on_cancel)),
                            }
                        }
                        (OverlayKind::Listening { on_confirm, .. }, Some(BtnId::Confirm)) => {
                            UpAction::Run {
                                hide: false,
                                cb: Some(Arc::clone(on_confirm)),
                            }
                        }
                        (
                            OverlayKind::Listening {
                                on_badge: Some(cb), ..
                            },
                            Some(BtnId::Badge),
                        ) if matched_down(BtnId::Badge) => UpAction::Run {
                            hide: false,
                            cb: Some(Arc::clone(cb)),
                        },
                        (OverlayKind::TranslateCard { on_copy, .. }, Some(BtnId::Copy)) => {
                            UpAction::Run {
                                hide: false,
                                cb: Some(Arc::clone(on_copy)),
                            }
                        }
                        (
                            OverlayKind::TranslateCard { on_cycle_lang, .. },
                            Some(BtnId::CycleLang),
                        ) => UpAction::Run {
                            hide: false,
                            cb: Some(Arc::clone(on_cycle_lang)),
                        },
                        (
                            OverlayKind::TranslateCard { on_toggle_pin, .. },
                            Some(BtnId::Pin),
                        ) => UpAction::Run {
                            hide: false,
                            cb: Some(Arc::clone(on_toggle_pin)),
                        },
                        (OverlayKind::TranslateCard { .. }, Some(BtnId::Close)) => UpAction::Run {
                            hide: true,
                            cb: None,
                        },
                        (OverlayKind::Conflict { on_fix, .. }, Some(BtnId::Fix)) => UpAction::Run {
                            hide: true,
                            cb: Some(Arc::clone(on_fix)),
                        },
                        (
                            OverlayKind::Conflict {
                                on_open_settings, ..
                            },
                            Some(BtnId::Settings),
                        ) => UpAction::Run {
                            hide: true,
                            cb: Some(Arc::clone(on_open_settings)),
                        },
                        (OverlayKind::Conflict { .. }, Some(BtnId::Close)) => UpAction::Run {
                            hide: true,
                            cb: None,
                        },
                        _ => UpAction::None,
                    }
                }
            };

            // ReleaseCapture 可能同步触发 WM_CAPTURECHANGED。先取走手势并释放
            // 状态锁，否则左滑取消、右滑锁定都会先触发停止录音。
            let _ = ReleaseCapture();
            if need_idle_restore_anim {
                SetTimer(hwnd, TIMER_ANIM_ID, 16, None);
                render_layered(hwnd);
            }
            match action {
                UpAction::StartFromIdle { hold, cb } => cb(hold),
                UpAction::Run { hide, cb } => {
                    if hide {
                        hide_now(hwnd);
                    }
                    if let Some(f) = cb {
                        f();
                    }
                }
                UpAction::None => {}
            }
            0
        }
        WM_RBUTTONUP => {
            // 录音中（含长按态）按右键也可直接取消本次录音
            KillTimer(hwnd, TIMER_HOLD_ID);
            let cancel_cb = {
                let Ok(mut rt) = state().lock() else { return 0 };
                rt.pointer = PointerGesture::default();
                match &rt.kind {
                    OverlayKind::Listening { on_cancel, .. } => Some(Arc::clone(on_cancel)),
                    _ => None,
                }
            };
            let _ = ReleaseCapture();
            if let Some(cb) = cancel_cb {
                cb();
            }
            0
        }
        WM_CAPTURECHANGED => {
            KillTimer(hwnd, TIMER_HOLD_ID);
            let stop_cb = {
                let Ok(mut rt) = state().lock() else { return 0 };
                if rt.pointer.active {
                    let was_hold = rt.pointer.hold_fired;
                    rt.pointer = PointerGesture::default();
                    if was_hold {
                        rt.dock.on_stop.clone()
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(cb) = stop_cb {
                cb();
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
#[test]
fn releasing_capture_dispatches_one_voice_action() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, UnregisterClassW, HWND_MESSAGE,
    };

    // 只使用消息窗口和计数器，覆盖 ReleaseCapture 同步回调窗口过程的情形。
    let calls = Arc::new(AtomicUsize::new(0));
    let callback = |n: usize| -> Arc<dyn Fn() + Send + Sync> {
        let calls = Arc::clone(&calls);
        Arc::new(move || {
            calls.fetch_add(n, Ordering::Relaxed);
        })
    };
    unsafe {
        let cls = to_wide("TongjiaCaptureReleaseTest");
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: instance,
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        assert_ne!(RegisterClassW(&wc), 0);
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), instance, null(),
        );
        assert!(!hwnd.is_null());
        let saved = {
            let mut rt = state().lock().unwrap();
            let saved = std::mem::take(&mut *rt);
            rt.kind = OverlayKind::Listening {
                meter: Arc::new(LiveMeter::default()),
                hold_mode: true,
                badge: None,
                on_badge: None,
                on_cancel: callback(1),
                on_confirm: callback(100),
            };
            rt.dock.on_stop = Some(callback(1000));
            saved
        };
        for (msg, expected) in [
            (WM_LBUTTONUP, 100),
            (WM_RBUTTONUP, 1),
            (WM_CAPTURECHANGED, 1000),
        ] {
            state().lock().unwrap().pointer = PointerGesture {
                active: true,
                hold_fired: true,
                ..Default::default()
            };
            SetCapture(hwnd);
            assert_eq!(GetCapture(), hwnd);
            if msg == WM_CAPTURECHANGED {
                let _ = ReleaseCapture();
            } else {
                overlay_wnd_proc(hwnd, msg, 0, 0);
            }
            assert!(GetCapture().is_null());
            assert_eq!(calls.swap(0, Ordering::Relaxed), expected);
        }
        *state().lock().unwrap() = saved;
        DestroyWindow(hwnd);
        UnregisterClassW(cls.as_ptr(), instance);
    }
}

unsafe fn render_layered(hwnd: HWND) {
    let (
        x,
        y,
        w,
        h,
        dpi,
        accent,
        light,
        kind,
        pill_w_dp,
        pill_h_dp,
        notice_fade,
        bar_hovered,
        bar_pressed,
        stop_alpha,
        preview_text,
        bars,
        voice_amp,
        wave_phase,
        anim_tick,
        hover_btn,
    ) = {
        let Ok(rt) = state().lock() else { return };
        if !rt.visible || rt.win_w <= 0 || rt.win_h <= 0 {
            return;
        }
        (
            rt.win_x,
            rt.win_y,
            rt.win_w,
            rt.win_h,
            rt.dpi,
            rt.accent,
            rt.light,
            rt.kind.clone(),
            rt.pill_w_dp,
            rt.pill_h_dp,
            rt.notice_fade,
            rt.bar_hovered,
            rt.pointer.active && rt.pointer.down_on_idle && !rt.pointer.dragging,
            rt.stop_alpha,
            rt.preview_text.clone(),
            rt.bars,
            rt.voice_amp,
            rt.wave_phase,
            rt.anim_tick,
            rt.hover_btn,
        )
    };

    let scr_dc = GetDC(null_mut());
    let mem_dc = CreateCompatibleDC(scr_dc);
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut core::ffi::c_void = null_mut();
    let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if dib.is_null() || bits.is_null() {
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), scr_dc);
        return;
    }
    let old_bmp = SelectObject(mem_dc, dib as *mut _);
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    pixels.fill(0);

    let mut new_btns: Vec<(BtnId, RECT)> = Vec::new();

    match kind {
        OverlayKind::IdleBar => {
            new_btns = paint_voice_bar(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                pill_w_dp,
                pill_h_dp,
                voice_bar::VoiceBarMode::Idle {
                    hovered: bar_hovered,
                    pressed: bar_pressed,
                },
                "",
                &bars,
                0.0,
                wave_phase,
                anim_tick,
                hover_btn,
            );
        }
        OverlayKind::Listening {
            hold_mode,
            badge,
            on_badge,
            ..
        } => {
            new_btns = paint_voice_bar(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                pill_w_dp,
                pill_h_dp,
                voice_bar::VoiceBarMode::Listening {
                    hold_mode,
                    controls_alpha: if hold_mode { 0.0 } else { stop_alpha },
                    badge: badge.as_deref(),
                    badge_clickable: on_badge.is_some(),
                },
                &preview_text,
                &bars,
                voice_amp,
                wave_phase,
                anim_tick,
                hover_btn,
            );
        }
        OverlayKind::Recognizing { badge } => {
            new_btns = paint_voice_bar(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                pill_w_dp,
                pill_h_dp,
                voice_bar::VoiceBarMode::Recognizing {
                    badge: badge.as_deref(),
                },
                &preview_text,
                &bars,
                0.0,
                wave_phase,
                anim_tick,
                hover_btn,
            );
        }
        OverlayKind::TranslateCard {
            lang_label,
            text,
            loading,
            pinned,
            copied,
            ..
        } => {
            new_btns = paint_translate_card(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                &lang_label,
                &text,
                loading,
                pinned,
                copied,
                hover_btn,
            );
        }
        OverlayKind::Notice { text, sub, tone, .. } => {
            paint_notice_card(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                light,
                pill_w_dp,
                pill_h_dp,
                notice_fade,
                &text,
                sub.as_deref(),
                tone,
            );
        }
        OverlayKind::Conflict {
            title,
            subtitle,
            fix_label,
            ..
        } => {
            new_btns = paint_light_conflict_card(
                mem_dc,
                bits as *mut u8,
                w,
                h,
                dpi,
                accent,
                &title,
                &subtitle,
                &fix_label,
                hover_btn,
            );
        }
        OverlayKind::Hidden => {}
    }

    if let Ok(mut rt) = state().lock() {
        rt.btn_rects = new_btns;
    }

    let pt_dst = POINT { x, y };
    let sz = SIZE { cx: w, cy: h };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER_U8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(
        hwnd,
        scr_dc,
        &pt_dst,
        &sz,
        mem_dc,
        &pt_src,
        0,
        &blend,
        ULW_ALPHA,
    );

    SelectObject(mem_dc, old_bmp);
    DeleteObject(dib as *mut _);
    DeleteDC(mem_dc);
    ReleaseDC(null_mut(), scr_dc);
}

#[path = "voice_bar.rs"]
mod voice_bar;
use voice_bar::paint_voice_bar;

/// 浅色白瓷划词翻译悬浮卡片（不抢焦点、DirectWrite 多行灰阶抗锯齿、支持切语种/复制/固定）
#[allow(clippy::too_many_arguments)]
unsafe fn paint_translate_card(
    mem_dc: HDC,
    bits: *mut u8,
    w: i32,
    h: i32,
    dpi: u32,
    accent: u8,
    lang_label: &str,
    text: &str,
    loading: bool,
    pinned: bool,
    copied: bool,
    hover_btn: Option<BtnId>,
) -> Vec<(BtnId, RECT)> {
    let theme = Theme::for_accent(accent, true);
    let brand_rgb = argb_rgb(theme.brand);
    let hover_rgb = argb_rgb(theme.hover_bg);
    let hover_active = mix_rgb(hover_rgb, brand_rgb, 0.22);
    let hairline_rgb = argb_rgb(theme.hairline);

    let cw = (w - dp(28, dpi)).max(dp(240, dpi)) as f32;
    let ch = (h - dp(26, dpi)).max(dp(80, dpi)) as f32;
    let cx = (w as f32 - cw) * 0.5;
    let cy = (h as f32 - ch) * 0.5 - dp(2, dpi) as f32;
    let r = dp(14, dpi) as f32;

    let Some((bmp, g)) = begin_pargb_graphics(bits, w, h) else {
        return Vec::new();
    };

    fill_round_rect(
        g,
        cx - 3.0,
        cy + 4.5,
        cw + 6.0,
        ch + 3.0,
        r + 1.5,
        argb(20, brand_rgb.0, brand_rgb.1, brand_rgb.2),
    );
    for &(expand, dy, alpha) in &[(4.5f32, 5.8f32, 10u8), (2.2, 3.2, 14), (0.8, 1.4, 18)] {
        fill_round_rect(
            g,
            cx - expand,
            cy + dy - expand * 0.35,
            cw + expand * 2.0,
            ch + expand * 1.25,
            r + expand * 0.4,
            argb(alpha, 34, 30, 56),
        );
    }
    fill_round_rect(g, cx, cy, cw, ch, r, argb(253, 252, 252, 255));
    stroke_round_rect(
        g,
        cx + 0.5,
        cy + 0.5,
        cw - 1.0,
        ch - 1.0,
        r - 0.5,
        argb(195, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2),
        1.0,
    );

    // 顶栏（语言切换 + 固定 + 复制 + 关闭）
    let head_h = dp(34, dpi) as f32;
    let head_y = cy + dp(6, dpi) as f32;
    let btn_h = dp(24, dpi) as f32;
    let btn_y = head_y + (head_h - btn_h) * 0.5;

    // 左侧可点击语言切换胶囊
    let lang_text = format!("{lang_label} ▾");
    let lang_w = (measure_text_px(&lang_text, dpf(12.0, dpi), DWRITE_FONT_WEIGHT_MEDIUM)
        + dp(24, dpi))
    .clamp(dp(72, dpi), dp(156, dpi)) as f32;
    let lang_x = cx + dp(14, dpi) as f32;
    let lang_bg = if hover_btn == Some(BtnId::CycleLang) {
        argb(255, hover_active.0, hover_active.1, hover_active.2)
    } else {
        argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2)
    };
    fill_round_rect(g, lang_x, btn_y, lang_w, btn_h, dp(7, dpi) as f32, lang_bg);
    fill_circle(
        g,
        lang_x + dp(10, dpi) as f32,
        btn_y + btn_h * 0.5,
        dp(3, dpi).max(2) as f32,
        theme.brand_strong,
    );
    let lang_rc = RECT {
        left: lang_x.round() as i32,
        top: btn_y.round() as i32,
        right: (lang_x + lang_w).round() as i32,
        bottom: (btn_y + btn_h).round() as i32,
    };

    // 右侧动作按钮：关闭 ×、复制、固定
    let close_w = dp(24, dpi) as f32;
    let close_x = cx + cw - dp(12, dpi) as f32 - close_w;
    if hover_btn == Some(BtnId::Close) {
        fill_round_rect(
            g,
            close_x,
            btn_y,
            close_w,
            btn_h,
            dp(6, dpi) as f32,
            argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2),
        );
    }
    draw_close_icon(
        g,
        close_x + close_w * 0.5,
        btn_y + btn_h * 0.5,
        dp(4, dpi) as f32,
        argb(210, 96, 100, 120),
        dp(1, dpi).max(1) as f32 * 1.4,
    );
    let close_rc = RECT {
        left: close_x.round() as i32,
        top: btn_y.round() as i32,
        right: (close_x + close_w).round() as i32,
        bottom: (btn_y + btn_h).round() as i32,
    };

    let copy_label = if copied { "已复制" } else { "复制" };
    let copy_w = dp(if copied { 52 } else { 44 }, dpi) as f32;
    let copy_x = close_x - dp(6, dpi) as f32 - copy_w;
    let copy_bg = if copied {
        theme.brand
    } else if hover_btn == Some(BtnId::Copy) {
        argb(255, hover_active.0, hover_active.1, hover_active.2)
    } else {
        argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2)
    };
    fill_round_rect(g, copy_x, btn_y, copy_w, btn_h, dp(6, dpi) as f32, copy_bg);
    let copy_rc = RECT {
        left: copy_x.round() as i32,
        top: btn_y.round() as i32,
        right: (copy_x + copy_w).round() as i32,
        bottom: (btn_y + btn_h).round() as i32,
    };

    let pin_label = if pinned { "已固定" } else { "固定" };
    let pin_w = dp(if pinned { 52 } else { 44 }, dpi) as f32;
    let pin_x = copy_x - dp(6, dpi) as f32 - pin_w;
    let pin_bg = if pinned {
        argb(255, hover_active.0, hover_active.1, hover_active.2)
    } else if hover_btn == Some(BtnId::Pin) {
        argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2)
    } else {
        argb(0, 0, 0, 0)
    };
    if pinned || hover_btn == Some(BtnId::Pin) {
        fill_round_rect(g, pin_x, btn_y, pin_w, btn_h, dp(6, dpi) as f32, pin_bg);
    }
    let pin_rc = RECT {
        left: pin_x.round() as i32,
        top: btn_y.round() as i32,
        right: (pin_x + pin_w).round() as i32,
        bottom: (btn_y + btn_h).round() as i32,
    };

    // 顶栏底部 1px 极淡分隔线
    let div_y = head_y + head_h + dp(2, dpi) as f32;
    fill_round_rect(
        g,
        cx + dp(14, dpi) as f32,
        div_y,
        cw - dp(28, dpi) as f32,
        1.0,
        0.5,
        argb(120, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2),
    );

    end_pargb_graphics(bmp, g);
    GdiFlush();

    let head_items = [
        DWriteItem {
            text: &lang_text,
            rc: RECT {
                left: (lang_x + dp(17, dpi) as f32).round() as i32,
                top: lang_rc.top,
                right: lang_rc.right - dp(6, dpi),
                bottom: lang_rc.bottom,
            },
            size_px: dpf(12.0, dpi),
            weight: DWRITE_FONT_WEIGHT_MEDIUM,
            color: theme.text,
            center: false,
        },
        DWriteItem {
            text: pin_label,
            rc: pin_rc,
            size_px: dpf(11.5, dpi),
            weight: DWRITE_FONT_WEIGHT_NORMAL,
            color: if pinned { theme.text } else { theme.text_dim },
            center: true,
        },
        DWriteItem {
            text: copy_label,
            rc: copy_rc,
            size_px: dpf(11.5, dpi),
            weight: DWRITE_FONT_WEIGHT_MEDIUM,
            color: if copied {
                theme.selected_text
            } else {
                theme.text
            },
            center: true,
        },
    ];
    draw_dwrite_batch(mem_dc, w, h, &head_items);

    let body_text = if loading { "正在翻译…" } else { text };
    let body_rc = RECT {
        left: (cx + dp(16, dpi) as f32).round() as i32,
        top: (div_y + dp(10, dpi) as f32).round() as i32,
        right: (cx + cw - dp(16, dpi) as f32).round() as i32,
        bottom: (cy + ch - dp(12, dpi) as f32).round() as i32,
    };
    draw_dwrite_wrapped(
        mem_dc,
        w,
        h,
        body_text,
        body_rc,
        dpf(13.5, dpi),
        DWRITE_FONT_WEIGHT_NORMAL,
        if loading { theme.text_dim } else { theme.text },
    );

    vec![
        (BtnId::CycleLang, lang_rc),
        (BtnId::Pin, pin_rc),
        (BtnId::Copy, copy_rc),
        (BtnId::Close, close_rc),
    ]
}

unsafe fn draw_close_icon(g: *mut GpGraphics, cx: f32, cy: f32, half: f32, color: u32, width: f32) {
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, width, UnitPixel, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipDrawLine(g, pen, cx - half, cy - half, cx + half, cy + half);
    GdipDrawLine(g, pen, cx + half, cy - half, cx - half, cy + half);
    GdipDeletePen(pen);
}

/// 浅色瓷白小巧微提示胶囊（与语音浮岛共享同一颗基础框：同底部基准、原地丝滑横展与文字淡入）
#[allow(clippy::too_many_arguments)]
unsafe fn paint_notice_card(
    mem_dc: HDC,
    bits: *mut u8,
    w: i32,
    h: i32,
    dpi: u32,
    accent: u8,
    _light: bool,
    pill_w_dp: f32,
    pill_h_dp: f32,
    fade: f32,
    text: &str,
    sub: Option<&str>,
    tone: NoticeTone,
) {
    let theme = Theme::for_accent(accent, true);
    let brand_rgb = argb_rgb(theme.brand);
    let strong_rgb = argb_rgb(theme.brand_strong);
    let soft_rgb = mix_rgb(brand_rgb, (255, 255, 255), 0.34);
    let hairline_rgb = argb_rgb(theme.hairline);
    let d = |v: f32| dpf(v, dpi);
    let fade = fade.clamp(0.0, 1.0);

    let max_pill_w = (w as f32 - d(voice_bar::PAD_X_DP * 2.0)).max(d(32.0));
    let pill_w = if pill_w_dp > 1.0 {
        d(pill_w_dp).min(max_pill_w)
    } else {
        max_pill_w
    };
    let pill_h = if pill_h_dp > 1.0 {
        d(pill_h_dp).max(d(20.0))
    } else {
        (h as f32 - d(voice_bar::PAD_TOP_DP + voice_bar::PAD_BOTTOM_DP)).max(d(28.0))
    };
    let px = (w as f32 - pill_w) * 0.5;
    // 与 voice_bar::paint_voice_bar 完全一致的底边基准，确保从录音/识别原地变形时零上下跳动
    let py = (h as f32 - d(voice_bar::PAD_BOTTOM_DP) - pill_h).max(d(4.0));
    let r = if sub.is_some() {
        d(13.0)
    } else {
        pill_h * 0.5
    };

    let Some((bmp, g)) = begin_pargb_graphics(bits, w, h) else {
        return;
    };

    // 与小巧语音浮岛完全一致的轻薄暗调接触投影（严格 PARGB，深浅背景零发白）
    for &(spread, dy, alpha) in &[(3.2f32, 3.4f32, 10u8), (1.6, 1.8, 15), (0.6, 0.9, 20)] {
        let e = d(spread);
        let sh = pill_h + e * 1.1;
        let sr = if sub.is_some() { r + e * 0.45 } else { sh * 0.5 };
        fill_round_rect(
            g,
            px - e,
            py - e * 0.25 + d(dy),
            pill_w + e * 2.0,
            sh,
            sr,
            argb(alpha, 16, 14, 34),
        );
    }

    // 同款瓷白底 + 细腻边框
    fill_round_rect(g, px, py, pill_w, pill_h, r, argb(255, 253, 253, 255));
    let border_rgb = match tone {
        NoticeTone::Info => mix_rgb(hairline_rgb, brand_rgb, 0.24),
        NoticeTone::Success => (186, 232, 210),
        NoticeTone::Warn => (242, 218, 178),
        NoticeTone::Error => (244, 198, 204),
    };
    stroke_round_rect(
        g,
        px + 0.5,
        py + 0.5,
        pill_w - 1.0,
        pill_h - 1.0,
        if sub.is_some() { r - 0.5 } else { (pill_h - 1.0) * 0.5 },
        argb(215, border_rgb.0, border_rgb.1, border_rgb.2),
        1.0,
    );

    let icon_cx = px + d(17.5);
    let icon_cy = if sub.is_some() {
        py + d(17.5)
    } else {
        py + pill_h * 0.5
    };
    let fa = |base: u8| -> u8 { ((base as f32) * fade).round().clamp(0.0, 255.0) as u8 };

    // 原框展开到位前先柔和过渡，展开过半后淡入图标与文字
    if fade > 0.04 {
        match tone {
            NoticeTone::Info => {
                let bw = d(2.2);
                let gap = d(2.4);
                let heights = [d(4.0), d(8.6), d(4.0)];
                let cols = [
                    argb(fa(230), soft_rgb.0, soft_rgb.1, soft_rgb.2),
                    argb(fa(255), strong_rgb.0, strong_rgb.1, strong_rgb.2),
                    argb(fa(230), soft_rgb.0, soft_rgb.1, soft_rgb.2),
                ];
                let start_x = icon_cx - (bw * 3.0 + gap * 2.0) * 0.5;
                for i in 0..3 {
                    let bh = heights[i];
                    let bx = start_x + i as f32 * (bw + gap);
                    fill_round_rect(g, bx, icon_cy - bh * 0.5, bw, bh, bw * 0.5, cols[i]);
                }
            }
            NoticeTone::Success => {
                draw_check_icon(g, icon_cx, icon_cy, d(3.8), argb(fa(255), 26, 152, 94), d(1.65));
            }
            NoticeTone::Warn => {
                let col = argb(fa(255), 214, 130, 24);
                let mut pen: *mut GpPen = null_mut();
                GdipCreatePen1(col, d(1.65), UnitPixel, &mut pen);
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                GdipDrawLine(g, pen, icon_cx, icon_cy - d(3.6), icon_cx, icon_cy + d(0.4));
                GdipDeletePen(pen);
                fill_circle(g, icon_cx, icon_cy + d(3.2), d(1.05), col);
            }
            NoticeTone::Error => {
                draw_close_icon(g, icon_cx, icon_cy, d(3.2), argb(fa(255), 216, 68, 82), d(1.6));
            }
        }
    } else {
        // 横向撑开前几帧保留原基础框中心 3 颗极淡微珠过渡，消除闪白空框感
        let step = d(8.6);
        let sx = px + pill_w * 0.5 - step;
        let dot_a = (120.0 * (1.0 - fade * 10.0).clamp(0.0, 1.0)).round() as u8;
        if dot_a > 4 {
            for i in 0..3 {
                fill_circle(
                    g,
                    sx + step * i as f32,
                    py + pill_h * 0.5,
                    d(2.0),
                    argb(dot_a, strong_rgb.0, strong_rgb.1, strong_rgb.2),
                );
            }
        }
    }

    end_pargb_graphics(bmp, g);
    GdiFlush();

    if fade > 0.04 {
        let text_left = (icon_cx + d(11.0)).round() as i32;
        let text_right = (px + pill_w - d(12.0)).round() as i32;
        if text_right > text_left + dp(12, dpi) {
            let main_rc = RECT {
                left: text_left,
                top: if sub.is_some() {
                    (py + d(6.0)).round() as i32
                } else {
                    py.round() as i32
                },
                right: text_right,
                bottom: if sub.is_some() {
                    (py + d(25.0)).round() as i32
                } else {
                    (py + pill_h).round() as i32
                },
            };
            let mut items = vec![DWriteItem {
                text,
                rc: main_rc,
                size_px: d(12.0),
                weight: DWRITE_FONT_WEIGHT_MEDIUM,
                color: rgb(46, 44, 62),
                center: false,
            }];
            if let Some(s) = sub {
                items.push(DWriteItem {
                    text: s,
                    rc: RECT {
                        left: text_left,
                        top: (py + d(24.5)).round() as i32,
                        right: text_right,
                        bottom: (py + pill_h - d(5.0)).round() as i32,
                    },
                    size_px: d(10.8),
                    weight: DWRITE_FONT_WEIGHT_NORMAL,
                    color: theme.text_dim,
                    center: false,
                });
            }
            draw_dwrite_batch_alpha(mem_dc, w, h, &items, fade);
        }
    }
}

/// 浅色白瓷冲突一键修复卡片（DirectWrite 灰阶抗锯齿）
#[allow(clippy::too_many_arguments)]
unsafe fn paint_light_conflict_card(
    mem_dc: HDC,
    bits: *mut u8,
    w: i32,
    h: i32,
    dpi: u32,
    accent: u8,
    title: &str,
    subtitle: &str,
    fix_label: &str,
    hover_btn: Option<BtnId>,
) -> Vec<(BtnId, RECT)> {
    let theme = Theme::for_accent(accent, true);
    let hairline_rgb = argb_rgb(theme.hairline);
    let hover_rgb = argb_rgb(theme.hover_bg);
    let pad = dp(6, dpi);
    let cw = (w - pad * 2) as f32;
    let ch = (h - pad * 2) as f32;
    let r = dp(14, dpi) as f32;

    let Some((bmp, g)) = begin_pargb_graphics(bits, w, h) else {
        return Vec::new();
    };

    fill_round_rect(
        g,
        pad as f32 - 2.0,
        pad as f32 + 3.0,
        cw + 4.0,
        ch + 2.0,
        r + 1.0,
        argb(20, 34, 30, 56),
    );
    fill_round_rect(g, pad as f32, pad as f32, cw, ch, r, argb(253, 252, 252, 255));
    stroke_round_rect(
        g,
        pad as f32 + 0.5,
        pad as f32 + 0.5,
        cw - 1.0,
        ch - 1.0,
        r - 0.5,
        argb(190, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2),
        1.0,
    );

    let warn_col = argb(255, 224, 138, 26);
    fill_circle(
        g,
        (pad + dp(20, dpi)) as f32,
        (pad + dp(21, dpi)) as f32,
        dp(6, dpi) as f32,
        warn_col,
    );

    let btn_top = pad + dp(58, dpi);
    let btn_h = dp(26, dpi);
    let r_btn = dp(8, dpi) as f32;

    let fix_rc = RECT {
        left: pad + dp(36, dpi),
        top: btn_top,
        right: pad + dp(172, dpi),
        bottom: btn_top + btn_h,
    };
    let fix_bg = if hover_btn == Some(BtnId::Fix) {
        theme.brand_strong
    } else {
        theme.brand
    };
    fill_round_rect(
        g,
        fix_rc.left as f32,
        fix_rc.top as f32,
        (fix_rc.right - fix_rc.left) as f32,
        btn_h as f32,
        r_btn,
        fix_bg,
    );

    let set_rc = RECT {
        left: fix_rc.right + dp(8, dpi),
        top: btn_top,
        right: fix_rc.right + dp(68, dpi),
        bottom: btn_top + btn_h,
    };
    let set_bg = if hover_btn == Some(BtnId::Settings) {
        let c = mix_rgb(hover_rgb, argb_rgb(theme.brand), 0.22);
        argb(255, c.0, c.1, c.2)
    } else {
        argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2)
    };
    fill_round_rect(
        g,
        set_rc.left as f32,
        set_rc.top as f32,
        (set_rc.right - set_rc.left) as f32,
        btn_h as f32,
        r_btn,
        set_bg,
    );

    let close_rc = RECT {
        left: set_rc.right + dp(6, dpi),
        top: btn_top,
        right: w - pad - dp(10, dpi),
        bottom: btn_top + btn_h,
    };
    if hover_btn == Some(BtnId::Close) {
        fill_round_rect(
            g,
            close_rc.left as f32,
            close_rc.top as f32,
            (close_rc.right - close_rc.left) as f32,
            btn_h as f32,
            r_btn,
            argb(255, hover_rgb.0, hover_rgb.1, hover_rgb.2),
        );
    }

    end_pargb_graphics(bmp, g);
    GdiFlush();

    let items = [
        DWriteItem {
            text: "!",
            rc: RECT {
                left: pad + dp(13, dpi),
                top: pad + dp(14, dpi),
                right: pad + dp(27, dpi),
                bottom: pad + dp(28, dpi),
            },
            size_px: dpf(10.5, dpi),
            weight: DWRITE_FONT_WEIGHT_SEMI_BOLD,
            color: rgb(255, 255, 255),
            center: true,
        },
        DWriteItem {
            text: title,
            rc: RECT {
                left: pad + dp(36, dpi),
                top: pad + dp(9, dpi),
                right: w - pad - dp(12, dpi),
                bottom: pad + dp(31, dpi),
            },
            size_px: dpf(13.5, dpi),
            weight: DWRITE_FONT_WEIGHT_SEMI_BOLD,
            color: theme.text,
            center: false,
        },
        DWriteItem {
            text: subtitle,
            rc: RECT {
                left: pad + dp(36, dpi),
                top: pad + dp(30, dpi),
                right: w - pad - dp(12, dpi),
                bottom: pad + dp(50, dpi),
            },
            size_px: dpf(11.5, dpi),
            weight: DWRITE_FONT_WEIGHT_NORMAL,
            color: theme.text_dim,
            center: false,
        },
        DWriteItem {
            text: fix_label,
            rc: fix_rc,
            size_px: dpf(12.0, dpi),
            weight: DWRITE_FONT_WEIGHT_MEDIUM,
            color: theme.selected_text,
            center: true,
        },
        DWriteItem {
            text: "设置",
            rc: set_rc,
            size_px: dpf(12.0, dpi),
            weight: DWRITE_FONT_WEIGHT_MEDIUM,
            color: theme.text,
            center: true,
        },
        DWriteItem {
            text: "关闭",
            rc: close_rc,
            size_px: dpf(12.0, dpi),
            weight: DWRITE_FONT_WEIGHT_NORMAL,
            color: theme.text_dim,
            center: true,
        },
    ];
    draw_dwrite_batch(mem_dc, w, h, &items);

    vec![
        (BtnId::Fix, fix_rc),
        (BtnId::Settings, set_rc),
        (BtnId::Close, close_rc),
    ]
}

unsafe fn make_round_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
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

unsafe fn fill_round_rect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
    let path = make_round_path(x, y, w, h, r);
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillPath(g, brush as *mut GpBrush, path);
    GdipDeleteBrush(brush as *mut GpBrush);
    GdipDeletePath(path);
}

unsafe fn stroke_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
    width: f32,
) {
    let path = make_round_path(x, y, w, h, r);
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, width, UnitPixel, &mut pen);
    GdipDrawPath(g, pen, path);
    GdipDeletePen(pen);
    GdipDeletePath(path);
}

unsafe fn fill_circle(g: *mut GpGraphics, cx: f32, cy: f32, r: f32, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillEllipse(g, brush as *mut GpBrush, cx - r, cy - r, r * 2.0, r * 2.0);
    GdipDeleteBrush(brush as *mut GpBrush);
}

/// 精致圆头矢量勾选图标（✓），用于点按免提态右侧「完成并上屏」按钮
unsafe fn draw_check_icon(
    g: *mut GpGraphics,
    cx: f32,
    cy: f32,
    size: f32,
    color: u32,
    width: f32,
) {
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, width, UnitPixel, &mut pen);
    GdipSetPenStartCap(pen, LineCapRound);
    GdipSetPenEndCap(pen, LineCapRound);
    GdipSetPenLineJoin(pen, LineJoinRound);
    let x1 = cx - size * 0.82;
    let y1 = cy + size * 0.04;
    let x2 = cx - size * 0.16;
    let y2 = cy + size * 0.68;
    let x3 = cx + size * 0.88;
    let y3 = cy - size * 0.62;
    GdipDrawLine(g, pen, x1, y1, x2, y2);
    GdipDrawLine(g, pen, x2, y2, x3, y3);
    GdipDeletePen(pen);
}
