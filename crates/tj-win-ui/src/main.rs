//! 纯 Rust 原生 Windows 候选窗与实时试打器（彻底替代 138MB Flutter 候选窗）
//! 特性：
//! - 零外部 UI 框架，直接调用 Win32 GDI 双缓冲 + DWM Windows 11 原生系统圆角 + 高 DPI 感知
//! - 支持微信输入法式「横排首屏 (Top 7) + `=`/`↓` 展开多行网格选字面板」双态
//! - 私有常驻内存 < 10 MB，冷启动 < 5 ms

use anyhow::Result;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use tj_core::EngineConfig;
use tj_dict::TjDict;
use tj_lm::GramLm;
use tj_session::{InputSession, KeyOutcome, SessionSnapshot};
use tj_userdb::UserDb;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, FW_BOLD, FW_NORMAL, HDC, HFONT, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, GetWindowLongPtrW,
    LoadCursorW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA, IDC_ARROW, MSG, SW_SHOW, WM_CHAR,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const DWMWCP_ROUND: u32 = 2;

struct AppState {
    session: InputSession,
    committed_buffer: String,
    grid_expanded: bool,
    grid_page: usize,
    font_ui: HFONT,
    font_pinyin: HFONT,
    font_num: HFONT,
    font_doc: HFONT,
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe fn create_ui_font(height: i32, bold: bool, face: &str) -> HFONT {
    let wide = to_wide(face);
    let mut lf_face = [0u16; 32];
    let n = wide.len().min(32);
    lf_face[..n].copy_from_slice(&wide[..n]);
    CreateFontW(
        -height,
        0,
        0,
        0,
        if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
        0,
        0,
        0,
        1,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        lf_face.as_ptr(),
    )
}

unsafe fn draw_text_line(hdc: HDC, text: &str, mut rect: RECT, color: COLORREF, font: HFONT) {
    SelectObject(hdc, font as _);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT as i32);
    let wide = to_wide(text);
    DrawTextW(
        hdc,
        wide.as_ptr(),
        (wide.len() - 1) as i32,
        &mut rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
}

unsafe fn paint_window(hwnd: HWND, state: &AppState) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    // 双缓冲零闪烁绘制
    let mem_dc = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp as _);

    let bg = CreateSolidBrush(rgb(245, 246, 248));
    FillRect(mem_dc, &rc, bg);
    DeleteObject(bg as _);

    // 标题与状态栏
    let snap: SessionSnapshot = state.session.snapshot();
    let mode_str = format!(
        "桐家输入法 Rust 原生预览（零 Flutter · 私有内存 <10MB）  [{}] [{}]  提示：打字试打 / 空格选词 / `=` 或 `↓` 展开网格 / Esc 取消",
        if snap.chinese_mode { "中文" } else { "英文" },
        if snap.chinese_punctuation { "全角标点" } else { "半角标点" }
    );
    draw_text_line(
        mem_dc,
        &mode_str,
        RECT {
            left: 24,
            top: 16,
            right: w - 24,
            bottom: 44,
        },
        rgb(100, 110, 125),
        state.font_num,
    );

    // 上屏文档区域卡片
    let doc_brush = CreateSolidBrush(rgb(255, 255, 255));
    let border_pen = CreatePen(PS_SOLID as i32, 1, rgb(222, 226, 232));
    let old_b = SelectObject(mem_dc, doc_brush as _);
    let old_p = SelectObject(mem_dc, border_pen as _);
    RoundRect(mem_dc, 24, 52, w - 24, 150, 12, 12);
    SelectObject(mem_dc, old_b);
    SelectObject(mem_dc, old_p);
    DeleteObject(doc_brush as _);
    DeleteObject(border_pen as _);

    let doc_display = if state.committed_buffer.is_empty() {
        "（在此直接敲拼音体验：支持整句、简拼 bjtq、错拼 mihao/xiazia、V模式 v12*3、中英混输 woxihuanrust）"
            .to_string()
    } else {
        format!("{}|", state.committed_buffer)
    };
    draw_text_line(
        mem_dc,
        &doc_display,
        RECT {
            left: 40,
            top: 66,
            right: w - 40,
            bottom: 136,
        },
        if state.committed_buffer.is_empty() {
            rgb(155, 162, 175)
        } else {
            rgb(24, 28, 36)
        },
        state.font_doc,
    );

    // 微信式现代圆角候选窗面板
    if !snap.preedit_display.is_empty() || !snap.candidates.is_empty() {
        let panel_top = 172;
        let panel_h = if state.grid_expanded { 300 } else { 104 };
        let card_brush = CreateSolidBrush(rgb(255, 255, 255));
        let card_pen = CreatePen(PS_SOLID as i32, 1, rgb(210, 218, 230));
        let ob = SelectObject(mem_dc, card_brush as _);
        let op = SelectObject(mem_dc, card_pen as _);
        RoundRect(mem_dc, 24, panel_top, w - 24, panel_top + panel_h, 14, 14);
        SelectObject(mem_dc, ob);
        SelectObject(mem_dc, op);
        DeleteObject(card_brush as _);
        DeleteObject(card_pen as _);

        // 拼音音节条（jin'tian'tian'qi'bu'cuo）
        draw_text_line(
            mem_dc,
            &snap.preedit_display,
            RECT {
                left: 40,
                top: panel_top + 10,
                right: w - 40,
                bottom: panel_top + 40,
            },
            rgb(18, 122, 86),
            state.font_pinyin,
        );

        if !state.grid_expanded {
            // 横排首屏 Top-7
            let mut x = 40;
            for (i, c) in snap.candidates.iter().take(7).enumerate() {
                let is_hi = i == snap.highlighted;
                let item_w = ((c.text.chars().count() as i32) * 24 + 52).max(76);
                if x + item_w > w - 40 {
                    break;
                }
                if is_hi {
                    let hi_b = CreateSolidBrush(rgb(232, 247, 240));
                    let hi_p = CreatePen(PS_SOLID as i32, 1, rgb(172, 226, 204));
                    let ob2 = SelectObject(mem_dc, hi_b as _);
                    let op2 = SelectObject(mem_dc, hi_p as _);
                    RoundRect(mem_dc, x - 6, panel_top + 48, x + item_w - 8, panel_top + 88, 8, 8);
                    SelectObject(mem_dc, ob2);
                    SelectObject(mem_dc, op2);
                    DeleteObject(hi_b as _);
                    DeleteObject(hi_p as _);
                }
                let label = format!("{}. {}", i + 1, c.text);
                draw_text_line(
                    mem_dc,
                    &label,
                    RECT {
                        left: x,
                        top: panel_top + 50,
                        right: x + item_w,
                        bottom: panel_top + 86,
                    },
                    if is_hi { rgb(12, 118, 80) } else { rgb(32, 36, 44) },
                    state.font_ui,
                );
                x += item_w + 8;
            }
        } else {
            // 多行网格展开面板（5 行 x 6 列，对标微信 A17）
            let cols = 6;
            let rows = 5;
            let per_page = cols * rows;
            let start_idx = state.grid_page * per_page;
            let cell_w = (w - 80) / cols as i32;
            let cell_h = 44;
            for r in 0..rows {
                for col in 0..cols {
                    let idx = start_idx + r * cols + col;
                    let Some(c) = snap.candidates.get(idx) else {
                        break;
                    };
                    let cx = 40 + (col as i32) * cell_w;
                    let cy = panel_top + 52 + (r as i32) * cell_h;
                    let label = if r == 0 {
                        format!("{}. {}", col + 1, c.text)
                    } else {
                        c.text.clone()
                    };
                    draw_text_line(
                        mem_dc,
                        &label,
                        RECT {
                            left: cx,
                            top: cy,
                            right: cx + cell_w - 8,
                            bottom: cy + cell_h - 4,
                        },
                        if idx == snap.highlighted {
                            rgb(12, 118, 80)
                        } else {
                            rgb(36, 40, 48)
                        },
                        state.font_ui,
                    );
                }
            }
        }
    }

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(bmp as _);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            if !ptr.is_null() {
                paint_window(hwnd, &*ptr);
            }
            0
        }
        WM_KEYDOWN => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                let vk = wparam as u16;
                match vk {
                    VK_BACK => {
                        if st.session.handle_backspace() == KeyOutcome::PassThrough {
                            st.committed_buffer.pop();
                        }
                        if !st.session.is_composing() {
                            st.grid_expanded = false;
                            st.grid_page = 0;
                        }
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_RETURN => {
                        if let KeyOutcome::Commit(t) = st.session.handle_enter() {
                            st.committed_buffer.push_str(&t);
                        } else {
                            st.committed_buffer.push('\n');
                        }
                        st.grid_expanded = false;
                        st.grid_page = 0;
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_ESCAPE => {
                        st.session.handle_escape();
                        st.grid_expanded = false;
                        st.grid_page = 0;
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_LEFT => {
                        st.session.handle_left();
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_RIGHT => {
                        st.session.handle_right();
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                    VK_DOWN | VK_NEXT => {
                        if st.session.is_composing() {
                            if !st.grid_expanded {
                                st.grid_expanded = true;
                                st.grid_page = 0;
                            } else {
                                st.grid_page += 1;
                            }
                            InvalidateRect(hwnd, null(), 0);
                            return 0;
                        }
                    }
                    VK_UP | VK_PRIOR => {
                        if st.grid_expanded {
                            if st.grid_page > 0 {
                                st.grid_page -= 1;
                            } else {
                                st.grid_expanded = false;
                            }
                            InvalidateRect(hwnd, null(), 0);
                            return 0;
                        }
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                if let Some(ch) = char::from_u32(wparam as u32) {
                    if !ch.is_control() {
                        // `=` 展开/翻页网格，`-` 回退网格（对标微信 A17/A22）
                        if st.session.is_composing() && ch == '=' {
                            if !st.grid_expanded {
                                st.grid_expanded = true;
                                st.grid_page = 0;
                            } else {
                                st.grid_page += 1;
                            }
                            InvalidateRect(hwnd, null(), 0);
                            return 0;
                        }
                        if st.session.is_composing() && ch == '-' && st.grid_expanded {
                            if st.grid_page > 0 {
                                st.grid_page -= 1;
                            } else {
                                st.grid_expanded = false;
                            }
                            InvalidateRect(hwnd, null(), 0);
                            return 0;
                        }
                        let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                        match st.session.handle_char(ch, shift) {
                            KeyOutcome::Commit(t) => {
                                st.committed_buffer.push_str(&t);
                                st.grid_expanded = false;
                                st.grid_page = 0;
                            }
                            KeyOutcome::PassThrough => {
                                st.committed_buffer.push(ch);
                            }
                            KeyOutcome::Consumed => {}
                        }
                        InvalidateRect(hwnd, null(), 0);
                        return 0;
                    }
                }
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() -> Result<()> {
    let data_dir = std::env::var_os("TJ_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("data")))
                .filter(|d| d.join("tongjia.tjdict").exists())
        })
        .or_else(|| {
            let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
            Some(manifest.parent()?.parent()?.join("data"))
        })
        .unwrap_or_else(|| PathBuf::from("data"));
    let dict = Arc::new(TjDict::open(data_dir.join("tongjia.tjdict"), false)?);
    let lm_path = {
        let wx = data_dir.join("wanxiang-lts-zh-hans.gram");
        if wx.exists() {
            wx
        } else {
            data_dir.join("tons.gram")
        }
    };
    let lm = Arc::new(GramLm::open(lm_path)?);
    let userdb = UserDb::open(data_dir.join("userdb.json"))?;
    let session = InputSession::new(dict, lm, userdb, EngineConfig::default());

    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(null());
        let cls_name = to_wide("TongjiaNativeCandidateWindow");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = to_wide("桐家输入法 · Rust 原生引擎预览（零 Flutter）");
        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            920,
            560,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );

        // Windows 11 原生系统圆角
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &pref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let dp = |v: i32| (v * dpi + 48) / 96;
        let _ = windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            dp(920),
            dp(560),
            windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
        );

        let mut state = Box::new(AppState {
            session,
            committed_buffer: String::new(),
            grid_expanded: false,
            grid_page: 0,
            font_ui: create_ui_font(dp(22), false, "Microsoft YaHei UI"),
            font_pinyin: create_ui_font(dp(19), true, "Consolas"),
            font_num: create_ui_font(dp(15), false, "Microsoft YaHei UI"),
            font_doc: create_ui_font(dp(24), false, "Microsoft YaHei UI"),
        });

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = state.session.userdb().save();
    }
    Ok(())
}
