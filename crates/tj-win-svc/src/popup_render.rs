//! 候选窗与扩展面板 Win32/GDI+ 抗锯齿渲染、动画状态机与窗口消息处理。
use super::*;

pub(crate) fn dpf(val: f32, dpi: u32) -> f32 {
    val * (dpi as f32) / 96.0
}

// =========================================================================
// GDI+ 抗锯齿矢量绘图封装
// =========================================================================

pub(crate) unsafe fn gdip_make_rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    let d = (r * 2.0).min(w).min(h).max(1.0);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    path
}

unsafe fn gdip_fill_rrect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
    let path = gdip_make_rrect_path(x, y, w, h, r);
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillPath(g, brush as *mut GpBrush, path);
    GdipDeleteBrush(brush as *mut GpBrush);
    GdipDeletePath(path);
}

unsafe fn gdip_stroke_rrect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
    width: f32,
) {
    let path = gdip_make_rrect_path(x, y, w, h, r);
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, width, UnitPixel, &mut pen);
    GdipDrawPath(g, pen, path);
    GdipDeletePen(pen);
    GdipDeletePath(path);
}

/// 绘制选中胶囊：利落实底圆角胶囊
unsafe fn gdip_fill_selected_pill(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    theme: &Theme,
) {
    gdip_fill_rrect(g, x, y, w, h, r, theme.selected_bg);
}

unsafe fn gdip_fill_circle(g: *mut GpGraphics, cx: f32, cy: f32, radius: f32, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(color, &mut brush);
    GdipFillEllipse(
        g,
        brush as *mut GpBrush,
        cx - radius,
        cy - radius,
        radius * 2.0,
        radius * 2.0,
    );
    GdipDeleteBrush(brush as *mut GpBrush);
}

unsafe fn gdip_draw_line(
    g: *mut GpGraphics,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    color: u32,
    width: f32,
) {
    let mut pen: *mut GpPen = null_mut();
    GdipCreatePen1(color, width, UnitPixel, &mut pen);
    GdipDrawLine(g, pen, x1, y1, x2, y2);
    GdipDeletePen(pen);
}

unsafe fn draw_chevron_down_icon(g: *mut GpGraphics, rc: RECT, color: u32, dpi: u32) {
    let cx = ((rc.left + rc.right) as f32) * 0.5;
    let cy = ((rc.top + rc.bottom) as f32) * 0.5;
    let stroke = dpf(1.35, dpi);
    let dx = dpf(4.2, dpi);
    let dy = dpf(2.3, dpi);
    gdip_draw_line(g, cx - dx, cy - dy, cx, cy + dy, color, stroke);
    gdip_draw_line(g, cx, cy + dy, cx + dx, cy - dy, color, stroke);
}

unsafe fn draw_chevron_right_icon(g: *mut GpGraphics, rc: RECT, color: u32, dpi: u32) {
    let cx = ((rc.left + rc.right) as f32) * 0.5;
    let cy = ((rc.top + rc.bottom) as f32) * 0.5;
    let stroke = dpf(1.35, dpi);
    let dx = dpf(2.3, dpi);
    let dy = dpf(4.2, dpi);
    gdip_draw_line(g, cx - dx, cy - dy, cx + dx, cy, color, stroke);
    gdip_draw_line(g, cx + dx, cy, cx - dx, cy + dy, color, stroke);
}

unsafe fn draw_chevron_left_icon(g: *mut GpGraphics, rc: RECT, color: u32, dpi: u32) {
    let cx = ((rc.left + rc.right) as f32) * 0.5;
    let cy = ((rc.top + rc.bottom) as f32) * 0.5;
    let stroke = dpf(1.35, dpi);
    let dx = dpf(2.3, dpi);
    let dy = dpf(4.2, dpi);
    gdip_draw_line(g, cx + dx, cy - dy, cx - dx, cy, color, stroke);
    gdip_draw_line(g, cx - dx, cy, cx + dx, cy + dy, color, stroke);
}

unsafe fn draw_more_dots_icon(g: *mut GpGraphics, rc: RECT, color: u32, dpi: u32) {
    let cx = ((rc.left + rc.right) as f32) * 0.5;
    let cy = ((rc.top + rc.bottom) as f32) * 0.5;
    let r = dpf(1.15, dpi);
    let step = dpf(3.9, dpi);
    gdip_fill_circle(g, cx - step, cy, r, color);
    gdip_fill_circle(g, cx, cy, r, color);
    gdip_fill_circle(g, cx + step, cy, r, color);
}

/// 手绘极简线性矢量图标（7 项功能：0 翻译 / 1 语音输入 / 2 剪贴板 / 3 常用语 / 4 符号 / 5 计算 / 6 设置）
unsafe fn draw_tool_icon(g: *mut GpGraphics, cx: f32, cy: f32, idx: usize, color: u32, dpi: u32) {
    let s = dpf(1.3, dpi);
    match idx {
        0 => {
            // 1 翻译：左侧精简「文」 + 右侧精简「A」双语矢量线框
            let lx = cx - dpf(2.8, dpi);
            let ty = cy - dpf(4.6, dpi);
            // 「文」顶横、中点、交叉撇捺
            gdip_draw_line(g, lx, ty - dpf(1.1, dpi), lx, ty + dpf(0.3, dpi), color, s);
            gdip_draw_line(g, lx - dpf(3.4, dpi), ty + dpf(1.2, dpi), lx + dpf(3.0, dpi), ty + dpf(1.2, dpi), color, s);
            gdip_draw_line(g, lx + dpf(1.6, dpi), ty + dpf(1.2, dpi), lx - dpf(2.8, dpi), cy + dpf(2.4, dpi), color, s);
            gdip_draw_line(g, lx - dpf(1.8, dpi), ty + dpf(2.4, dpi), lx + dpf(2.0, dpi), cy + dpf(2.2, dpi), color, s);
            // 右下角精简「A」
            let ax = cx + dpf(3.3, dpi);
            let ay0 = cy - dpf(1.2, dpi);
            let ay1 = cy + dpf(5.2, dpi);
            gdip_draw_line(g, ax, ay0, ax - dpf(2.7, dpi), ay1, color, s);
            gdip_draw_line(g, ax, ay0, ax + dpf(2.7, dpi), ay1, color, s);
            gdip_draw_line(g, ax - dpf(1.6, dpi), cy + dpf(3.0, dpi), ax + dpf(1.6, dpi), cy + dpf(3.0, dpi), color, s);
        }
        1 => {
            // 2 语音输入：极简线性麦克风胶囊 + 托架 + 底座
            let mw = dpf(4.6, dpi);
            let mh = dpf(7.2, dpi);
            gdip_stroke_rrect(
                g,
                cx - mw * 0.5,
                cy - dpf(5.6, dpi),
                mw,
                mh,
                mw * 0.5,
                color,
                s,
            );
            let ar = dpf(4.3, dpi);
            gdip_draw_line(g, cx - ar, cy - dpf(0.8, dpi), cx - ar, cy + dpf(1.0, dpi), color, s);
            gdip_draw_line(g, cx + ar, cy - dpf(0.8, dpi), cx + ar, cy + dpf(1.0, dpi), color, s);
            gdip_draw_line(g, cx - ar, cy + dpf(1.0, dpi), cx - dpf(2.2, dpi), cy + dpf(3.2, dpi), color, s);
            gdip_draw_line(g, cx + ar, cy + dpf(1.0, dpi), cx + dpf(2.2, dpi), cy + dpf(3.2, dpi), color, s);
            gdip_draw_line(g, cx - dpf(2.2, dpi), cy + dpf(3.2, dpi), cx + dpf(2.2, dpi), cy + dpf(3.2, dpi), color, s);
            gdip_draw_line(g, cx, cy + dpf(3.2, dpi), cx, cy + dpf(5.4, dpi), color, s);
            gdip_draw_line(g, cx - dpf(2.6, dpi), cy + dpf(5.4, dpi), cx + dpf(2.6, dpi), cy + dpf(5.4, dpi), color, s);
        }
        2 => {
            // 3 剪贴板：圆角板身 + 顶部夹头 + 两条横线
            let w = dpf(10.0, dpi);
            let h = dpf(11.4, dpi);
            let x0 = cx - w * 0.5;
            let y0 = cy - h * 0.5 + dpf(0.8, dpi);
            gdip_stroke_rrect(g, x0, y0, w, h, dpf(2.0, dpi), color, s);
            let cw = dpf(4.6, dpi);
            let ch = dpf(2.2, dpi);
            gdip_stroke_rrect(g, cx - cw * 0.5, y0 - dpf(1.2, dpi), cw, ch, dpf(0.9, dpi), color, s);
            gdip_draw_line(g, cx - dpf(2.6, dpi), cy + dpf(0.3, dpi), cx + dpf(2.6, dpi), cy + dpf(0.3, dpi), color, s);
            gdip_draw_line(g, cx - dpf(2.6, dpi), cy + dpf(3.2, dpi), cx + dpf(1.6, dpi), cy + dpf(3.2, dpi), color, s);
        }
        3 => {
            // 4 常用语：六角等距立方体
            let r = dpf(6.2, dpi);
            let dx = r * 0.866;
            let dy = r * 0.5;
            let pts = [
                (cx, cy - r),
                (cx + dx, cy - dy),
                (cx + dx, cy + dy),
                (cx, cy + r),
                (cx - dx, cy + dy),
                (cx - dx, cy - dy),
            ];
            for i in 0..6 {
                let (x1, y1) = pts[i];
                let (x2, y2) = pts[(i + 1) % 6];
                gdip_draw_line(g, x1, y1, x2, y2, color, s);
            }
            gdip_draw_line(g, cx, cy, pts[1].0, pts[1].1, color, s);
            gdip_draw_line(g, cx, cy, pts[5].0, pts[5].1, color, s);
            gdip_draw_line(g, cx, cy, pts[3].0, pts[3].1, color, s);
        }
        4 => {
            // 5 符号：2×2 几何图形（三角、圆、方块、菱形）
            let o = dpf(3.2, dpi);
            let r = dpf(2.2, dpi);
            gdip_draw_line(g, cx - o, cy - o - r, cx - o - r, cy - o + r, color, s);
            gdip_draw_line(g, cx - o, cy - o - r, cx - o + r, cy - o + r, color, s);
            gdip_draw_line(g, cx - o - r, cy - o + r, cx - o + r, cy - o + r, color, s);
            gdip_stroke_rrect(g, cx + o - r, cy - o - r, r * 2.0, r * 2.0, r, color, s);
            gdip_stroke_rrect(g, cx - o - r, cy + o - r, r * 2.0, r * 2.0, dpf(0.8, dpi), color, s);
            gdip_draw_line(g, cx + o, cy + o - r, cx + o + r, cy + o, color, s);
            gdip_draw_line(g, cx + o + r, cy + o, cx + o, cy + o + r, color, s);
            gdip_draw_line(g, cx + o, cy + o + r, cx + o - r, cy + o, color, s);
            gdip_draw_line(g, cx + o - r, cy + o, cx + o, cy + o - r, color, s);
        }
        5 => {
            // 6 计算：+ = × ÷ 四象限运算符
            let o = dpf(3.6, dpi);
            let a = dpf(2.2, dpi);
            gdip_draw_line(g, cx - o - a, cy - o, cx - o + a, cy - o, color, s);
            gdip_draw_line(g, cx - o, cy - o - a, cx - o, cy - o + a, color, s);
            gdip_draw_line(g, cx + o - a, cy - o - dpf(1.1, dpi), cx + o + a, cy - o - dpf(1.1, dpi), color, s);
            gdip_draw_line(g, cx + o - a, cy - o + dpf(1.1, dpi), cx + o + a, cy - o + dpf(1.1, dpi), color, s);
            let k = dpf(1.7, dpi);
            gdip_draw_line(g, cx - o - k, cy + o - k, cx - o + k, cy + o + k, color, s);
            gdip_draw_line(g, cx - o + k, cy + o - k, cx - o - k, cy + o + k, color, s);
            gdip_draw_line(g, cx + o - a, cy + o, cx + o + a, cy + o, color, s);
            gdip_fill_circle(g, cx + o, cy + o - dpf(2.1, dpi), dpf(0.78, dpi), color);
            gdip_fill_circle(g, cx + o, cy + o + dpf(2.1, dpi), dpf(0.78, dpi), color);
        }
        _ => {
            // 7 设置：极简六角齿轮
            let ro = dpf(4.8, dpi);
            let ri = dpf(2.2, dpi);
            gdip_stroke_rrect(g, cx - ro, cy - ro, ro * 2.0, ro * 2.0, ro, color, s);
            gdip_stroke_rrect(g, cx - ri, cy - ri, ri * 2.0, ri * 2.0, ri, color, s);
            let t0 = ro;
            let t1 = ro + dpf(1.8, dpi);
            for i in 0..6 {
                let ang = (i as f32) * std::f32::consts::PI / 3.0;
                let ca = ang.cos();
                let sa = ang.sin();
                gdip_draw_line(g, cx + ca * t0, cy + sa * t0, cx + ca * t1, cy + sa * t1, color, s);
            }
        }
    }
}

/// 图二右侧极细圆角淡灰滚动条（支持指定起始纵坐标 top_y，避开顶部 Tab 栏）
unsafe fn draw_thin_scrollbar_range(
    g: *mut GpGraphics,
    win_w: i32,
    top_y: i32,
    area_h: i32,
    scroll_row: usize,
    total_rows: usize,
    color: u32,
    dpi: u32,
) {
    if total_rows <= EXPANDED_VISIBLE_ROWS {
        return;
    }
    let bar_w = dpf(3.5, dpi);
    let pad_y = dpf(8.0, dpi);
    let min_thumb = dpf(12.0, dpi);
    let track_h = (area_h as f32 - pad_y * 2.0).max(min_thumb.max(20.0));
    let thumb_h = (track_h * (EXPANDED_VISIBLE_ROWS as f32 / total_rows as f32))
        .clamp(min_thumb, track_h);
    let max_scroll = (total_rows - EXPANDED_VISIBLE_ROWS) as f32;
    let frac = (scroll_row as f32 / max_scroll).clamp(0.0, 1.0);
    let thumb_y = top_y as f32 + pad_y + (track_h - thumb_h) * frac;
    let bar_x = win_w as f32 - dpf(4.5, dpi) - bar_w;
    gdip_fill_rrect(g, bar_x, thumb_y, bar_w, thumb_h, bar_w * 0.5, color);
}

unsafe fn draw_thin_scrollbar(
    g: *mut GpGraphics,
    win_w: i32,
    win_h: i32,
    scroll_row: usize,
    total_rows: usize,
    color: u32,
    dpi: u32,
) {
    draw_thin_scrollbar_range(g, win_w, 0, win_h, scroll_row, total_rows, color, dpi);
}

pub(crate) struct FontSet {
    dpi: u32,
    font_size: i32,
    pub(crate) word: HFONT,
    word_fallback: HFONT,
    num: HFONT,
    char_cell: HFONT,
    pub(crate) band_label: HFONT,
    pinyin: HFONT,
    toast: HFONT,
}

impl FontSet {
    pub(crate) unsafe fn create(dpi: u32, font_size: i32) -> Self {
        let sz = font_size.clamp(15, 27);
        let num_sz = (sz * 14 / 19).clamp(11, 19);
        let py_sz = (sz * 15 / 19).clamp(13, 21);
        Self {
            dpi,
            font_size: sz,
            // 默认 sz=19 对齐微信输入法 96 DPI 实测字形；用户可在外观页滑块自由调节 15~27
            word: create_font(dp(sz, dpi), FW_NORMAL as i32, "Microsoft YaHei UI"),
            // 扩展 A 及生僻古字/异体字回退字体，彻底杜绝微软雅黑缺字变空白格
            word_fallback: create_font(dp((sz - 1).max(14), dpi), FW_NORMAL as i32, "SimSun"),
            num: create_font(dp(num_sz, dpi), FW_NORMAL as i32, "Segoe UI"),
            char_cell: create_font(dp(sz, dpi), FW_MEDIUM as i32, "Microsoft YaHei UI"),
            band_label: create_font(dp(12, dpi), FW_NORMAL as i32, "Microsoft YaHei UI"),
            pinyin: create_font(dp(py_sz, dpi), FW_MEDIUM as i32, "Microsoft YaHei UI"),
            toast: create_font(dp(18, dpi), 700, "Microsoft YaHei UI"),
        }
    }

    pub(crate) unsafe fn destroy(&mut self) {
        DeleteObject(self.word as _);
        DeleteObject(self.word_fallback as _);
        DeleteObject(self.num as _);
        DeleteObject(self.char_cell as _);
        DeleteObject(self.band_label as _);
        DeleteObject(self.pinyin as _);
        DeleteObject(self.toast as _);
    }

    /// 检查微软雅黑是否包含 text 的全部字形；遇到扩展 A 等生僻字缺字时自动切到 SimSun 宋体！
    unsafe fn pick_word_font(&self, hdc: HDC, text: &str) -> HFONT {
        // 快路径：纯 ASCII 或常见 BMP 基本汉字（微软雅黑 100% 完整覆盖）直接返回主字体，零额外开销
        let needs_check = text.chars().any(|c| {
            let cp = c as u32;
            (0x3400..=0x4DBF).contains(&cp) || (0xF900..=0xFAFF).contains(&cp) || cp >= 0x20000
        });
        if !needs_check {
            return self.word;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() || wide.len() > 32 {
            return self.word;
        }
        let old = SelectObject(hdc, self.word as _);
        let mut glyphs = [0u16; 32];
        let got = GetGlyphIndicesW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            glyphs.as_mut_ptr(),
            GGI_MARK_NONEXISTING_GLYPHS,
        );
        SelectObject(hdc, old);
        if got != u32::MAX && glyphs[..wide.len()].contains(&0xFFFF) {
            self.word_fallback
        } else {
            self.word
        }
    }
}

/// 判定文本是否包含需要 DirectWrite/Direct2D 彩色渲染的 Emoji（如 😊🍉🔥🎉❤️👍😂✨♻️）
#[inline]
fn contains_color_emoji(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        (0x1F000..=0x1FAFF).contains(&cp)
            || cp == 0xFE0F
            || matches!(
                cp,
                0x23F0
                    | 0x2614..=0x2615
                    | 0x263A
                    | 0x267B
                    | 0x26A1
                    | 0x26BD..=0x26BE
                    | 0x26C4..=0x26C5
                    | 0x26D4
                    | 0x26EA
                    | 0x26F2..=0x26F5
                    | 0x26FA
                    | 0x26FD
                    | 0x2705
                    | 0x270A..=0x270D
                    | 0x2728
                    | 0x274C
                    | 0x274E
                    | 0x2753..=0x2755
                    | 0x2757
                    | 0x2764
                    | 0x2B50
            )
    })
}

/// Win11 原生 Direct2D + DirectWrite 彩色 Emoji 渲染器（按需懒初始化，叠加到现有 mem_dc 零重构）
pub(crate) struct ColorEmojiRenderer {
    _d2d_factory: ID2D1Factory,
    dc_target: ID2D1DCRenderTarget,
    dw_factory: IDWriteFactory,
    text_format: IDWriteTextFormat,
    dpi: u32,
}

impl ColorEmojiRenderer {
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
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let dc_target = d2d_factory.CreateDCRenderTarget(&props).ok()?;
        let dw_factory: IDWriteFactory =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let text_format = Self::make_format(&dw_factory, dpi)?;
        Some(Self {
            _d2d_factory: d2d_factory,
            dc_target,
            dw_factory,
            text_format,
            dpi,
        })
    }

    unsafe fn make_format(dw_factory: &IDWriteFactory, dpi: u32) -> Option<IDWriteTextFormat> {
        let face = to_wide("Segoe UI Emoji");
        let locale = to_wide("zh-CN");
        let fmt = dw_factory
            .CreateTextFormat(
                WinPcwstr(face.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                dpf(16.5, dpi),
                WinPcwstr(locale.as_ptr()),
            )
            .ok()?;
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        Some(fmt)
    }

    pub(crate) unsafe fn ensure_dpi(&mut self, dpi: u32) {
        if self.dpi != dpi {
            if let Some(fmt) = Self::make_format(&self.dw_factory, dpi) {
                self.text_format = fmt;
                self.dpi = dpi;
            }
        }
    }

    unsafe fn draw_batch(
        &mut self,
        mem_dc: HDC,
        win_rc: RECT,
        dpi: u32,
        items: &[(String, RECT, COLORREF)],
    ) {
        if items.is_empty() {
            return;
        }
        self.ensure_dpi(dpi);
        let sub_rc = WinRect {
            left: win_rc.left,
            top: win_rc.top,
            right: win_rc.right,
            bottom: win_rc.bottom,
        };
        if self
            .dc_target
            .BindDC(WinHdc(mem_dc as *mut _), &sub_rc)
            .is_err()
        {
            return;
        }
        self.dc_target.BeginDraw();
        for (text, rc, color) in items {
            let r = (color & 0xFF) as f32 / 255.0;
            let g = ((color >> 8) & 0xFF) as f32 / 255.0;
            let b = ((color >> 16) & 0xFF) as f32 / 255.0;
            if let Ok(brush) = self.dc_target.CreateSolidColorBrush(
                &D2D1_COLOR_F { r, g, b, a: 1.0 },
                None,
            ) {
                let wide: Vec<u16> = text.encode_utf16().collect();
                let layout_rc = D2D_RECT_F {
                    left: rc.left as f32,
                    top: rc.top as f32,
                    right: (rc.right + dp(8, dpi)) as f32,
                    bottom: rc.bottom as f32,
                };
                self.dc_target.DrawText(
                    &wide,
                    &self.text_format,
                    &layout_rc,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        let _ = self.dc_target.EndDraw(None, None);
    }
}

/// 候选窗原生零震动、零闪烁动效状态机（仅首次弹出柔光淡入 + 切词胶囊贴轨滑行，文字全程 100% 清晰实色，静止即 KillTimer 零 CPU）
pub(crate) struct PopupAnimState {
    was_visible: bool,
    timer_running: bool,
    last_tick: Instant,
    /// 首次弹出纯柔光淡入 (0.0 -> 1.0，零窗口位移)
    pub(crate) reveal_t: f32,
    /// 紧凑候选栏高亮选中胶囊贴轨滑行状态
    pill_active: bool,
    pill_vertical: bool,
    pill_page: usize,
    pub(crate) pill_x: f32,
    pill_y: f32,
    pill_w: f32,
    pill_h: f32,
    target_pill_x: f32,
    target_pill_y: f32,
    target_pill_w: f32,
    target_pill_h: f32,
}

impl PopupAnimState {
    pub(crate) fn new() -> Self {
        Self {
            was_visible: false,
            timer_running: false,
            last_tick: Instant::now(),
            reveal_t: 1.0,
            pill_active: false,
            pill_vertical: false,
            pill_page: 0,
            pill_x: 0.0,
            pill_y: 0.0,
            pill_w: 0.0,
            pill_h: 0.0,
            target_pill_x: 0.0,
            target_pill_y: 0.0,
            target_pill_w: 0.0,
            target_pill_h: 0.0,
        }
    }

    pub(crate) fn show(&mut self, motion: &str) {
        if !Self::enabled(motion) {
            self.reveal_t = 1.0;
            self.pill_active = false;
        } else if !self.was_visible {
            self.last_tick = Instant::now();
            self.reveal_t = 0.42;
            self.pill_active = false;
        }
        self.was_visible = true;
    }

    pub(crate) fn reset_hidden(&mut self) {
        self.was_visible = false;
        self.timer_running = false;
        self.reveal_t = 1.0;
        self.pill_active = false;
    }

    #[inline]
    fn enabled(motion: &str) -> bool {
        motion != "off"
    }

    fn damp(cur: f32, target: f32, dt: f32, tau: f32) -> f32 {
        let factor = 1.0 - (-dt / tau.max(0.004)).exp();
        cur + (target - cur) * factor
    }

    pub(crate) fn needs_tick(&self, motion: &str) -> bool {
        if !Self::enabled(motion) || !self.was_visible {
            return false;
        }
        let pill_diff = if self.pill_active {
            (self.target_pill_x - self.pill_x)
                .abs()
                .max((self.target_pill_y - self.pill_y).abs())
                .max((self.target_pill_w - self.pill_w).abs())
                .max((self.target_pill_h - self.pill_h).abs())
        } else {
            0.0
        };
        pill_diff > 0.4 || self.reveal_t < 0.992
    }

    /// 推进一帧柔和过渡（不改窗口坐标、不闪文字），返回是否需要重绘
    pub(crate) fn step(&mut self, motion: &str) -> bool {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.004, 0.040);
        self.last_tick = now;

        if !Self::enabled(motion) {
            self.reveal_t = 1.0;
            self.pill_x = self.target_pill_x;
            self.pill_y = self.target_pill_y;
            self.pill_w = self.target_pill_w;
            self.pill_h = self.target_pill_h;
            return false;
        }

        let mut need_repaint = false;
        if self.reveal_t < 0.999 {
            self.reveal_t = Self::damp(self.reveal_t, 1.0, dt, 0.020);
            if self.reveal_t >= 0.985 {
                self.reveal_t = 1.0;
            }
            need_repaint = true;
        }
        if self.pill_active {
            let p_diff = (self.target_pill_x - self.pill_x)
                .abs()
                .max((self.target_pill_y - self.pill_y).abs())
                .max((self.target_pill_w - self.pill_w).abs())
                .max((self.target_pill_h - self.pill_h).abs());
            if p_diff > 0.4 {
                self.pill_x = Self::damp(self.pill_x, self.target_pill_x, dt, 0.018);
                self.pill_y = Self::damp(self.pill_y, self.target_pill_y, dt, 0.018);
                self.pill_w = Self::damp(self.pill_w, self.target_pill_w, dt, 0.018);
                self.pill_h = Self::damp(self.pill_h, self.target_pill_h, dt, 0.018);
                if (self.target_pill_x - self.pill_x).abs() <= 0.4 { self.pill_x = self.target_pill_x; }
                if (self.target_pill_y - self.pill_y).abs() <= 0.4 { self.pill_y = self.target_pill_y; }
                if (self.target_pill_w - self.pill_w).abs() <= 0.4 { self.pill_w = self.target_pill_w; }
                if (self.target_pill_h - self.pill_h).abs() <= 0.4 { self.pill_h = self.target_pill_h; }
                need_repaint = true;
            }
        }
        need_repaint
    }

    /// 同步当前选中胶囊的目标矩形：同页切候选时丝滑贴轨滑行，换页或首次显示时直接锚定
    pub(crate) fn sync_pill(
        &mut self,
        rc: RECT,
        vertical: bool,
        page: usize,
        motion: &str,
    ) -> (f32, f32, f32, f32) {
        let tx = rc.left as f32;
        let ty = rc.top as f32;
        let tw = (rc.right - rc.left).max(1) as f32;
        let th = (rc.bottom - rc.top).max(1) as f32;
        let snap_now = !Self::enabled(motion)
            || !self.pill_active
            || self.pill_vertical != vertical
            || self.pill_page != page;
        self.pill_active = true;
        self.pill_vertical = vertical;
        self.pill_page = page;
        self.target_pill_x = tx;
        self.target_pill_y = ty;
        self.target_pill_w = tw;
        self.target_pill_h = th;
        if snap_now {
            self.pill_x = tx;
            self.pill_y = ty;
            self.pill_w = tw;
            self.pill_h = th;
        }
        (self.pill_x, self.pill_y, self.pill_w, self.pill_h)
    }
}

pub(crate) struct WindowCtx {
    pub(crate) core: Arc<ServiceCore>,
    pub(crate) fonts: FontSet,
    emoji_renderer: Option<ColorEmojiRenderer>,
    tracking_mouse: bool,
    last_toast_seq: u64,
    last_personal_hint_seq: u64,
    last_light_theme: Option<bool>,
    last_dwm_border: Option<COLORREF>,
    dwm_backdrop_ready: bool,
    /// 最近一次活跃会话 ID（切换应用/焦点时立即清空历史锚点，防跨窗残影瞬移）
    last_session_id: u64,
    /// 最近一次有效光标位置（防宿主偶发上报 (0,0) 时候选窗飞去追鼠标）
    last_valid_caret: Option<CaretRect>,
    /// 同一次连续组合的基准锚点（锁定起打首字母列位置，防长输入随预编辑右移或贴边反复乱跳）
    session_anchor: Option<CaretRect>,
    /// 当前 session_anchor 是否已由精确 UpdateCaret 校准
    session_anchor_confirmed: bool,
    /// 本次紧凑组合是否固定在光标上方（展开大面板独立判定避障，收起可自动回正）
    session_above: Option<bool>,
    /// 原生微动效弹簧状态
    pub(crate) anim: PopupAnimState,
    /// 最近一次 reposition_and_show 选定的目标显示器 DPI（供 paint_popup 复用保证测宽与绘制严格同源）
    pub(crate) active_dpi: u32,
    /// 持久化复用的离屏 32-bit DIB 后缓冲（仅窗口尺寸变化时重建，消除 100Hz 动画逐帧内核对象分配）
    cached_mem_dc: HDC,
    cached_dib: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    cached_old_bmp: windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
    cached_dib_bits: *mut std::ffi::c_void,
    cached_dib_w: i32,
    cached_dib_h: i32,
}

impl WindowCtx {
    pub(crate) unsafe fn new(core: Arc<ServiceCore>, dpi: u32, font_size: i32) -> Self {
        Self {
            core,
            fonts: FontSet::create(dpi, font_size),
            emoji_renderer: None,
            tracking_mouse: false,
            last_toast_seq: 0,
            last_personal_hint_seq: 0,
            last_light_theme: None,
            last_dwm_border: None,
            dwm_backdrop_ready: false,
            last_session_id: 0,
            last_valid_caret: None,
            session_anchor: None,
            session_anchor_confirmed: false,
            session_above: None,
            anim: PopupAnimState::new(),
            active_dpi: dpi,
            cached_mem_dc: null_mut(),
            cached_dib: null_mut(),
            cached_old_bmp: null_mut(),
            cached_dib_bits: null_mut(),
            cached_dib_w: 0,
            cached_dib_h: 0,
        }
    }

    unsafe fn ensure_backbuffer(
        &mut self,
        hdc: HDC,
        w: i32,
        h: i32,
    ) -> (HDC, *mut std::ffi::c_void) {
        if !self.cached_mem_dc.is_null()
            && !self.cached_dib.is_null()
            && self.cached_dib_w == w
            && self.cached_dib_h == h
        {
            if !self.cached_dib_bits.is_null() {
                std::ptr::write_bytes(self.cached_dib_bits as *mut u8, 0, (w as usize) * (h as usize) * 4);
            }
            return (self.cached_mem_dc, self.cached_dib_bits);
        }
        self.destroy_backbuffer();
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
        self.cached_mem_dc = mem_dc;
        self.cached_dib = bmp;
        self.cached_old_bmp = old_bmp;
        self.cached_dib_bits = dib_bits;
        self.cached_dib_w = w;
        self.cached_dib_h = h;
        (mem_dc, dib_bits)
    }

    pub(crate) unsafe fn destroy_backbuffer(&mut self) {
        if !self.cached_mem_dc.is_null() {
            if !self.cached_old_bmp.is_null() {
                SelectObject(self.cached_mem_dc, self.cached_old_bmp);
            }
            if !self.cached_dib.is_null() {
                DeleteObject(self.cached_dib as _);
            }
            DeleteDC(self.cached_mem_dc);
            self.cached_mem_dc = null_mut();
            self.cached_dib = null_mut();
            self.cached_old_bmp = null_mut();
            self.cached_dib_bits = null_mut();
            self.cached_dib_w = 0;
            self.cached_dib_h = 0;
        }
    }

    unsafe fn ensure_dpi(&mut self, hwnd: HWND) -> u32 {
        let dpi = if self.active_dpi >= 96 {
            self.active_dpi
        } else {
            GetDpiForWindow(hwnd).max(96)
        };
        let target_sz = self.core.snapshot_prefs().candidate_font_size as i32;
        if self.fonts.dpi != dpi || self.fonts.font_size != target_sz {
            self.fonts.destroy();
            self.fonts = FontSet::create(dpi, target_sz);
            self.emoji_renderer = None;
        }
        dpi
    }

    /// 优先按目标显示器真实 DPI 更新字体与排版（解决跨不同缩放比多屏打字首帧尺寸错乱）
    unsafe fn ensure_dpi_for_monitor(&mut self, mon: windows_sys::Win32::Graphics::Gdi::HMONITOR, hwnd: HWND) -> u32 {
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        let dpi = if !mon.is_null()
            && GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
            && dpi_x >= 96
        {
            dpi_x
        } else {
            GetDpiForWindow(hwnd).max(96)
        };
        self.active_dpi = dpi;
        let target_sz = self.core.snapshot_prefs().candidate_font_size as i32;
        if self.fonts.dpi != dpi || self.fonts.font_size != target_sz {
            self.fonts.destroy();
            self.fonts = FontSet::create(dpi, target_sz);
            self.emoji_renderer = None;
        }
        dpi
    }

    unsafe fn sync_dwm_border(
        &mut self,
        hwnd: HWND,
        light: bool,
        theme: &Theme,
        kick_backdrop: bool,
    ) {
        // 浅色纯色模式在白底应用上适当加柔和轮廓边，保持利落不发飘
        let border = if light {
            rgb(206, 206, 220)
        } else {
            theme.dwm_border
        };
        if self.last_dwm_border != Some(border) {
            self.last_dwm_border = Some(border);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                &border as *const COLORREF as *const _,
                std::mem::size_of::<COLORREF>() as u32,
            );
        }
        let theme_changed = self.last_light_theme != Some(light);
        if theme_changed || (kick_backdrop && !self.dwm_backdrop_ready) {
            self.last_light_theme = Some(light);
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
            let none_bd = DWMSBT_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &none_bd as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
            if kick_backdrop || theme_changed {
                self.dwm_backdrop_ready = true;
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
    }

    pub(crate) unsafe fn ensure_anim_timer(&mut self, hwnd: HWND, motion: &str) {
        if self.anim.needs_tick(motion) {
            if !self.anim.timer_running {
                self.anim.last_tick = Instant::now();
                SetTimer(hwnd, TIMER_ANIM_ID, ANIM_FRAME_MS, None);
                self.anim.timer_running = true;
            }
        } else if self.anim.timer_running {
            KillTimer(hwnd, TIMER_ANIM_ID);
            self.anim.timer_running = false;
        }
    }
}

unsafe fn create_font(height: i32, weight: i32, face: &str) -> HFONT {
    let wide = to_wide(face);
    let mut lf_face = [0u16; 32];
    let n = wide.len().min(32);
    lf_face[..n].copy_from_slice(&wide[..n]);
    CreateFontW(
        -height,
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
        lf_face.as_ptr(),
    )
}

pub(crate) unsafe fn measure_text_px(hdc: HDC, font: HFONT, text: &str) -> i32 {
    let old = SelectObject(hdc, font as _);
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut sz = SIZE { cx: 0, cy: 0 };
    if !wide.is_empty() {
        GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
    }
    SelectObject(hdc, old);
    sz.cx
}

pub(crate) unsafe fn draw_text_aligned(
    hdc: HDC,
    text: &str,
    mut rc: RECT,
    color: COLORREF,
    font: HFONT,
    flags: u32,
) {
    let old = SelectObject(hdc, font as _);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT as i32);
    let wide = to_wide(text);
    DrawTextW(
        hdc,
        wide.as_ptr(),
        (wide.len() - 1) as i32,
        &mut rc,
        flags | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
}

/// COLORREF (0x00BBGGRR) 转 GDI+ ARGB (0xFFRRGGBB)
#[inline]
fn colorref_to_argb(c: u32) -> u32 {
    0xFF00_0000 | ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

#[inline]
fn argb_to_colorref(c: u32) -> COLORREF {
    let r = (c >> 16) & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = c & 0xFF;
    r | (g << 8) | (b << 16)
}

#[inline]
fn argb_with_alpha(c: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (c & 0x00FF_FFFF)
}

/// 候选窗顶部拼音行的样式分类
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinyinSegStyle {
    /// 常规已定稿中文前缀或无歧义音节
    Normal,
    /// 音节分隔撇号 `'`
    Separator,
    /// 歧义切分音节 / 纠错或模糊音片段 / 混拼未完成声母 / 中英混输英文段（使用当前主题色高亮）
    Accent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinyinRowSeg {
    pub(crate) text: String,
    pub(crate) style: PinyinSegStyle,
}

/// 判定两个相邻合法音节之间是否存在汉语拼音边界切分歧义：
/// - 合并歧义：如 `xi` + `an` = `xian`、`pi` + `ao` = `piao`、`gu` + `o` = `guo`
/// - 边界滑移歧义：如 `fang` + `an` ↔ `fan` + `gan`、`chang` + `e` ↔ `chan` + `ge`、`ping` + `an` ↔ `pin` + `gan`
pub(crate) fn has_adjacent_pinyin_boundary_ambiguity(left: &str, right: &str) -> bool {
    if left.is_empty()
        || right.is_empty()
        || !left.bytes().all(|b| b.is_ascii_lowercase())
        || !right.bytes().all(|b| b.is_ascii_lowercase())
    {
        return false;
    }
    let syl_tbl = SyllableTable::global();
    if !syl_tbl.is_normal_syllable(left) || !syl_tbl.is_normal_syllable(right) {
        return false;
    }
    let total = left.len() + right.len();
    if total <= 6 {
        let mut combined = String::with_capacity(total);
        combined.push_str(left);
        combined.push_str(right);
        if syl_tbl.is_normal_syllable(&combined) {
            return true;
        }
    }
    // 左尾字母移至右首（如 fang + an -> fan + gan、chang + e -> chan + ge、nan + an -> na + nan）
    if left.len() >= 2 && right.len() < 6 {
        let new_l = &left[..left.len() - 1];
        let mut new_r = String::with_capacity(right.len() + 1);
        new_r.push(left.as_bytes()[left.len() - 1] as char);
        new_r.push_str(right);
        if syl_tbl.is_normal_syllable(new_l) && syl_tbl.is_normal_syllable(&new_r) {
            return true;
        }
    }
    // 右首字母移至左尾（如 fan + gan -> fang + an、chan + ge -> chang + e、ji + nan -> jin + an）
    if right.len() >= 2 && left.len() < 6 {
        let mut new_l = String::with_capacity(left.len() + 1);
        new_l.push_str(left);
        new_l.push(right.as_bytes()[0] as char);
        let new_r = &right[1..];
        if syl_tbl.is_normal_syllable(&new_l) && syl_tbl.is_normal_syllable(new_r) {
            return true;
        }
    }
    false
}

/// 生成候选窗顶部拼音行的富彩分段列表：
/// 自动识别并高亮：① 汉语拼音切分歧义音节（跨界重切如 fang'an/fan'gan，或前 4 候选出现不同音节切分如 xian/xi'an）；
/// ② 拼写纠错/模糊音片段；③ 混拼中的未完成声母/尾字母（如 wo'men'g 中的 g、shu'r'f'logo 中的 r/f）；
/// ④ 中英混输句中的英文词片段（如 shu'r'f'logo 中的 logo）。
pub(crate) fn build_pinyin_row_segments(snap: &SessionSnapshot) -> Vec<PinyinRowSeg> {
    let mut out: Vec<PinyinRowSeg> = Vec::new();
    if !snap.confirmed_prefix.is_empty() {
        out.push(PinyinRowSeg {
            text: snap.confirmed_prefix.clone(),
            style: PinyinSegStyle::Normal,
        });
    }
    let display = snap.active_pinyin_display.as_str();
    if display.is_empty() {
        return out;
    }

    let top = snap.candidates.first();
    // 纯英文整词输入保持清爽本色，不大面积染色
    if top.is_some_and(|c| c.source == CandidateSource::English) {
        out.push(PinyinRowSeg {
            text: display.to_string(),
            style: PinyinSegStyle::Normal,
        });
        return out;
    }

    // 按撇号拆分 token，同时计算每个 token 在无撇号 raw_active_input 中的字节起止区间
    let mut tokens: Vec<(&str, usize, usize)> = Vec::new();
    let mut raw_pos = 0usize;
    for part in display.split('\'') {
        if !part.is_empty() {
            let len = part.len();
            tokens.push((part, raw_pos, raw_pos + len));
            raw_pos += len;
        }
    }
    if tokens.is_empty() {
        out.push(PinyinRowSeg {
            text: display.to_string(),
            style: PinyinSegStyle::Normal,
        });
        return out;
    }

    let syl_tbl = SyllableTable::global();
    let tok_cnt = tokens.len();
    let mut accent = vec![false; tok_cnt];

    // 1. 结合 Top-1 步骤标记：纠错步 / 模糊音步 / 中英混输中的英文步
    if let Some(t) = top {
        let is_mixed_en_sentence = t.steps.len() >= 2
            && t.steps.iter().any(|s| s.kind == EdgeKind::English)
            && t.steps.iter().any(|s| s.kind != EdgeKind::English);
        for (idx, &(_, ts, te)) in tokens.iter().enumerate() {
            for step in &t.steps {
                let ss = step.start as usize;
                let se = step.end as usize;
                if se <= ts || ss >= te {
                    continue;
                }
                let is_corrected_step = matches!(
                    step.kind,
                    EdgeKind::TypoSub
                        | EdgeKind::TypoSwap
                        | EdgeKind::TypoDel
                        | EdgeKind::TypoIns
                        | EdgeKind::Fuzzy
                );
                let is_mixed_en_step = is_mixed_en_sentence && step.kind == EdgeKind::English;
                if is_corrected_step || is_mixed_en_step {
                    accent[idx] = true;
                }
            }
        }
    }

    // 2. 混拼/残尾声母高亮（仅当存在至少 1 个完整合法音节时才高亮非完整声母，避免纯短简拼 nh/wm 整行染色）
    let has_full_syl = tokens
        .iter()
        .any(|(tok, _, _)| tok.bytes().all(|b| b.is_ascii_lowercase()) && syl_tbl.is_normal_syllable(tok));
    if has_full_syl {
        for (idx, &(tok, _, _)) in tokens.iter().enumerate() {
            if tok.bytes().all(|b| b.is_ascii_lowercase())
                && tok.len() <= 2
                && !syl_tbl.is_normal_syllable(tok)
            {
                accent[idx] = true;
            }
        }
    }

    // 3. 相邻合法音节的汉语拼音切分歧义（如 fang'an ↔ fan'gan、xi'an ↔ xian、chang'e ↔ chan'ge）
    if tok_cnt >= 2 {
        for idx in 0..(tok_cnt - 1) {
            if has_adjacent_pinyin_boundary_ambiguity(tokens[idx].0, tokens[idx + 1].0) {
                accent[idx] = true;
                accent[idx + 1] = true;
            }
        }
    }

    // 4. 实时候选切分歧义：若前 4 个无错拼全覆盖候选之间对当前串存在不同的音节切分（如 xian 出现 先[xian] vs 西安[xi'an]），
    //    精准点亮发生切分差异的音节段！
    let clean_len = snap
        .raw_active_input
        .bytes()
        .filter(|&b| b != b'\'')
        .count();
    if let Some(t) = top {
        let top_sig = t.reading_signature();
        if !top_sig.is_empty() && t.evidence.edits.total_typos() == 0 {
            let top_clean: String = top_sig.bytes().filter(|&b| b != b'\'').map(|b| b as char).collect();
            if top_clean.len() == clean_len {
                let top_cuts: Vec<usize> = {
                    let mut cuts = Vec::new();
                    let mut acc = 0usize;
                    for p in top_sig.split('\'') {
                        acc += p.len();
                        if acc < clean_len {
                            cuts.push(acc);
                        }
                    }
                    cuts
                };
                for cand in snap.candidates.iter().skip(1).take(4) {
                    if !cand.is_full_coverage(clean_len) || cand.evidence.edits.total_typos() > 0 {
                        continue;
                    }
                    let sig = cand.reading_signature();
                    if sig.is_empty() || sig == top_sig {
                        continue;
                    }
                    let cand_clean: String = sig.bytes().filter(|&b| b != b'\'').map(|b| b as char).collect();
                    if cand_clean != top_clean {
                        continue;
                    }
                    let mut cand_cuts = Vec::new();
                    let mut acc = 0usize;
                    for p in sig.split('\'') {
                        acc += p.len();
                        if acc < clean_len {
                            cand_cuts.push(acc);
                        }
                    }
                    if cand_cuts == top_cuts {
                        continue;
                    }
                    // 凡是内部出现了不同切分点的 token，或位于不同切分点两侧的 token，全部高亮
                    for &cut in &cand_cuts {
                        if !top_cuts.contains(&cut) {
                            for (idx, &(_, ts, te)) in tokens.iter().enumerate() {
                                if ts < cut && cut < te {
                                    accent[idx] = true;
                                }
                            }
                        }
                    }
                    for &cut in &top_cuts {
                        if !cand_cuts.contains(&cut) {
                            for (idx, &(_, ts, te)) in tokens.iter().enumerate() {
                                if te == cut || ts == cut {
                                    accent[idx] = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 按原始显示顺序拼回结果（保留撇号作为柔和分隔符）
    let mut tok_idx = 0usize;
    let bytes = display.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\'' {
            out.push(PinyinRowSeg {
                text: "'".to_string(),
                style: PinyinSegStyle::Separator,
            });
            pos += 1;
        } else if let Some(&(tok, _, _)) = tokens.get(tok_idx) {
            out.push(PinyinRowSeg {
                text: tok.to_string(),
                style: if accent[tok_idx] {
                    PinyinSegStyle::Accent
                } else {
                    PinyinSegStyle::Normal
                },
            });
            pos += tok.len();
            tok_idx += 1;
        } else {
            out.push(PinyinRowSeg {
                text: display[pos..].to_string(),
                style: PinyinSegStyle::Normal,
            });
            break;
        }
    }
    out
}

unsafe fn pinyin_header_height(fonts: &FontSet, dpi: u32) -> i32 {
    dp(((fonts.font_size * 15 / 19) + 12).clamp(25, 34), dpi)
}

unsafe fn measure_pinyin_row_width(
    hdc: HDC,
    fonts: &FontSet,
    snap: &SessionSnapshot,
    dpi: u32,
) -> i32 {
    let segs = build_pinyin_row_segments(snap);
    let mut total = dp(24, dpi); // 左右边距 + 光标余量
    for seg in &segs {
        let w = measure_text_px(hdc, fonts.pinyin, &seg.text);
        total += w;
        if seg.style == PinyinSegStyle::Accent {
            total += dp(4, dpi);
        }
    }
    total
}

unsafe fn draw_pinyin_header_row(
    hdc: HDC,
    g: *mut GpGraphics,
    fonts: &FontSet,
    theme: &Theme,
    light: bool,
    snap: &SessionSnapshot,
    win_w: i32,
    header_h: i32,
    dpi: u32,
) {
    let segs = build_pinyin_row_segments(snap);
    let pad_l = dp(12, dpi);
    let pad_r = dp(12, dpi);
    let max_x = (win_w - pad_r).max(pad_l + dp(20, dpi));
    let mut x = pad_l;
    let accent_col = argb_to_colorref(theme.brand_strong);
    let accent_pill_bg = argb_with_alpha(theme.brand, if light { 30 } else { 44 });
    let pill_h = (header_h - dp(8, dpi)).max(dp(16, dpi));
    let pill_top = (header_h - pill_h) / 2;
    let pill_r = dpf(4.5, dpi);

    for seg in &segs {
        if x >= max_x {
            break;
        }
        let tw = measure_text_px(hdc, fonts.pinyin, &seg.text);
        let pad_seg = if seg.style == PinyinSegStyle::Accent {
            dp(2, dpi)
        } else {
            0
        };
        let draw_w = (tw + pad_seg * 2).min(max_x - x);
        if draw_w <= 0 {
            break;
        }

        if seg.style == PinyinSegStyle::Accent {
            gdip_fill_rrect(
                g,
                x as f32,
                pill_top as f32,
                draw_w as f32,
                pill_h as f32,
                pill_r,
                accent_pill_bg,
            );
        }

        let col = match seg.style {
            PinyinSegStyle::Normal => theme.text,
            PinyinSegStyle::Separator => theme.text_faint,
            PinyinSegStyle::Accent => accent_col,
        };
        let text_rc = RECT {
            left: x + pad_seg,
            top: 0,
            right: (x + draw_w - pad_seg).max(x + pad_seg + 1),
            bottom: header_h,
        };
        draw_text_aligned(
            hdc,
            &seg.text,
            text_rc,
            col,
            fonts.pinyin,
            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        );
        x += draw_w;
    }

    // 末尾精致主题色细光标竖线
    let caret_x = (x + dp(2, dpi)).min(max_x) as f32;
    let caret_top = dp(6, dpi) as f32;
    let caret_bot = (header_h - dp(6, dpi)).max(dp(14, dpi)) as f32;
    gdip_draw_line(g, caret_x, caret_top, caret_x, caret_bot, theme.brand_strong, dpf(1.5, dpi));

    // 底部分隔细线
    let div_y = (header_h - 1) as f32;
    gdip_draw_line(
        g,
        dp(8, dpi) as f32,
        div_y,
        (win_w - dp(8, dpi)) as f32,
        div_y,
        theme.hairline,
        1.0,
    );
}

/// 绘制候选胶囊内 14×14dp 精致线框矢量小图标（1:1 复刻微信输入法「2 📅 日期」风格）
unsafe fn draw_action_chip_icon(
    g: *mut GpGraphics,
    cx: f32,
    cy: f32,
    action: tj_filter::vmode::QuickAction,
    color: u32,
    dpi: u32,
) {
    let s = dpf(1.25, dpi);
    match action {
        tj_filter::vmode::QuickAction::Date(_) | tj_filter::vmode::QuickAction::Weekday => {
            // 线框日历：圆角外框 + 顶部双耳 + 横隔线 + 2×3 极细日期点阵
            let w = dpf(13.0, dpi);
            let h = dpf(11.6, dpi);
            let x = cx - w * 0.5;
            let y = cy - h * 0.5 + dpf(0.8, dpi);
            gdip_stroke_rrect(g, x, y, w, h, dpf(2.2, dpi), color, s);
            gdip_draw_line(g, x + dpf(3.4, dpi), y - dpf(1.9, dpi), x + dpf(3.4, dpi), y + dpf(1.0, dpi), color, s);
            gdip_draw_line(g, x + w - dpf(3.4, dpi), y - dpf(1.9, dpi), x + w - dpf(3.4, dpi), y + dpf(1.0, dpi), color, s);
            gdip_draw_line(g, x + dpf(0.6, dpi), y + dpf(3.8, dpi), x + w - dpf(0.6, dpi), y + dpf(3.8, dpi), color, s);
            let dr = dpf(0.85, dpi);
            for row in 0..2 {
                let py = y + dpf(6.5, dpi) + (row as f32) * dpf(2.6, dpi);
                for col in 0..3 {
                    let px = x + dpf(3.3, dpi) + (col as f32) * dpf(3.2, dpi);
                    gdip_fill_circle(g, px, py, dr, color);
                }
            }
        }
        tj_filter::vmode::QuickAction::Time => {
            // 线框圆钟 + 12 点/3 点指针
            let r = dpf(6.1, dpi);
            gdip_stroke_rrect(g, cx - r, cy - r, r * 2.0, r * 2.0, r, color, s);
            gdip_draw_line(g, cx, cy - dpf(3.4, dpi), cx, cy + dpf(0.4, dpi), color, s);
            gdip_draw_line(g, cx, cy + dpf(0.4, dpi), cx + dpf(2.9, dpi), cy + dpf(1.6, dpi), color, s);
        }
        tj_filter::vmode::QuickAction::PanelSymbols => {
            // 四点星芒 / 符号井字
            let o = dpf(4.4, dpi);
            let a = dpf(2.2, dpi);
            gdip_draw_line(g, cx - a, cy - o, cx - a, cy + o, color, s);
            gdip_draw_line(g, cx + a, cy - o, cx + a, cy + o, color, s);
            gdip_draw_line(g, cx - o, cy - a, cx + o, cy - a, color, s);
            gdip_draw_line(g, cx - o, cy + a, cx + o, cy + a, color, s);
        }
        tj_filter::vmode::QuickAction::PanelEmoji => {
            // 线框笑脸
            let r = dpf(6.1, dpi);
            gdip_stroke_rrect(g, cx - r, cy - r, r * 2.0, r * 2.0, r, color, s);
            gdip_fill_circle(g, cx - dpf(2.1, dpi), cy - dpf(1.4, dpi), dpf(0.95, dpi), color);
            gdip_fill_circle(g, cx + dpf(2.1, dpi), cy - dpf(1.4, dpi), dpf(0.95, dpi), color);
            gdip_draw_line(g, cx - dpf(2.3, dpi), cy + dpf(1.8, dpi), cx, cy + dpf(3.0, dpi), color, s);
            gdip_draw_line(g, cx, cy + dpf(3.0, dpi), cx + dpf(2.3, dpi), cy + dpf(1.8, dpi), color, s);
        }
        tj_filter::vmode::QuickAction::PanelKaomoji => {
            // 线框颜文字 ^ ^
            let y1 = cy + dpf(1.2, dpi);
            let y0 = cy - dpf(2.2, dpi);
            gdip_draw_line(g, cx - dpf(5.0, dpi), y1, cx - dpf(2.8, dpi), y0, color, s);
            gdip_draw_line(g, cx - dpf(2.8, dpi), y0, cx - dpf(0.6, dpi), y1, color, s);
            gdip_draw_line(g, cx + dpf(0.6, dpi), y1, cx + dpf(2.8, dpi), y0, color, s);
            gdip_draw_line(g, cx + dpf(2.8, dpi), y0, cx + dpf(5.0, dpi), y1, color, s);
        }
        tj_filter::vmode::QuickAction::PanelClipboard => {
            // 线框剪贴板
            let w = dpf(10.6, dpi);
            let h = dpf(12.2, dpi);
            let x = cx - w * 0.5;
            let y = cy - h * 0.5 + dpf(0.6, dpi);
            gdip_stroke_rrect(g, x, y, w, h, dpf(2.0, dpi), color, s);
            gdip_stroke_rrect(g, cx - dpf(2.6, dpi), y - dpf(1.6, dpi), dpf(5.2, dpi), dpf(2.8, dpi), dpf(1.1, dpi), color, s);
            gdip_draw_line(g, x + dpf(2.5, dpi), y + dpf(5.6, dpi), x + w - dpf(2.5, dpi), y + dpf(5.6, dpi), color, s);
            gdip_draw_line(g, x + dpf(2.5, dpi), y + dpf(8.5, dpi), x + w - dpf(3.8, dpi), y + dpf(8.5, dpi), color, s);
        }
        tj_filter::vmode::QuickAction::PanelSnippets => {
            // 线框闪电快捷图标
            gdip_draw_line(g, cx + dpf(1.2, dpi), cy - dpf(5.8, dpi), cx - dpf(3.4, dpi), cy + dpf(0.6, dpi), color, s);
            gdip_draw_line(g, cx - dpf(3.4, dpi), cy + dpf(0.6, dpi), cx + dpf(0.6, dpi), cy + dpf(0.6, dpi), color, s);
            gdip_draw_line(g, cx + dpf(0.6, dpi), cy + dpf(0.6, dpi), cx - dpf(1.2, dpi), cy + dpf(5.8, dpi), color, s);
            gdip_draw_line(g, cx - dpf(1.2, dpi), cy + dpf(5.8, dpi), cx + dpf(3.4, dpi), cy - dpf(0.8, dpi), color, s);
            gdip_draw_line(g, cx + dpf(3.4, dpi), cy - dpf(0.8, dpi), cx - dpf(0.5, dpi), cy - dpf(0.8, dpi), color, s);
            gdip_draw_line(g, cx - dpf(0.5, dpi), cy - dpf(0.8, dpi), cx + dpf(1.2, dpi), cy - dpf(5.8, dpi), color, s);
        }
    }
}

/// 共享测算单个候选词胶囊宽度（短词紧贴文字不拉宽；超长整句按传入可用预算 `max_chip_w` 完整舒展，仅超出屏幕上限时省略）
pub(crate) unsafe fn measure_chip_width(
    dc: HDC,
    fonts: &FontSet,
    cand: &tj_core::Candidate,
    with_num: bool,
    max_chip_w: i32,
    dpi: u32,
) -> (i32, i32, i32) {
    let chip_pad_l = dp(8, dpi);
    let chip_pad_r = dp(9, dpi);
    let num_part = if with_num {
        dp(10, dpi) + dp(3, dpi)
    } else {
        0
    };
    let has_action_icon = tj_filter::vmode::parse_action_tag(cand.comment.as_deref()).is_some();
    let icon_part = if has_action_icon { dp(18, dpi) } else { 0 };
    let tw = if contains_color_emoji(&cand.text) {
        measure_text_px(dc, fonts.word, &cand.text).max(dp(20, dpi))
    } else {
        measure_text_px(dc, fonts.word, &cand.text)
    };
    let comment_w = if has_action_icon {
        0
    } else {
        match &cand.comment {
            Some(tag) if !tag.is_empty() => dp(4, dpi) + measure_text_px(dc, fonts.band_label, tag),
            _ => 0,
        }
    };
    // 对齐微信输入法图一实测单字色块宽度 46dp；长句上限由当前视图与屏幕工作区动态决定，绝不硬砍在 300dp
    let min_chip_w = dp(46, dpi);
    let eff_max_chip_w = max_chip_w.max(min_chip_w);
    let max_content_w = (eff_max_chip_w - chip_pad_l - num_part - icon_part - chip_pad_r).max(dp(40, dpi));
    let (clamped_tw, clamped_comment_w) = if tw + comment_w > max_content_w {
        if tw >= max_content_w {
            (max_content_w, 0)
        } else {
            (tw, (max_content_w - tw).max(0))
        }
    } else {
        (tw, comment_w)
    };
    let natural_w = chip_pad_l + num_part + icon_part + clamped_tw + clamped_comment_w + chip_pad_r;
    let item_w = natural_w.clamp(min_chip_w, eff_max_chip_w);
    (item_w, clamped_tw, clamped_comment_w)
}

pub(crate) unsafe fn measure_window_size(
    fonts: &FontSet,
    snap_opt: Option<&SessionSnapshot>,
    page_size: usize,
    view: PopupView,
    selected_index: usize,
    clipboard_count: usize,
    snippet_count: usize,
    quick_menu_items: &[String],
    work_w: i32,
    dpi: u32,
    vertical: bool,
    show_pinyin_row: bool,
) -> (i32, i32) {
    match view {
        PopupView::QuickMenu => {
            // 图一/图二同款紧凑竖向多格式菜单：自适应最长条目宽度，行高 40dp，一次性完整展示 5~7 项
            let vis_rows = quick_menu_items.len().clamp(1, 9) as i32;
            let dc = CreateCompatibleDC(null_mut());
            let mut max_tw = dp(130, dpi);
            for item in quick_menu_items.iter().take(9) {
                let tw = measure_text_px(dc, fonts.word, item);
                if tw > max_tw {
                    max_tw = tw;
                }
            }
            DeleteDC(dc);
            let w = (max_tw + dp(56, dpi)).clamp(dp(206, dpi), dp(360, dpi));
            let h = dp(40 * vis_rows, dpi);
            return (w, h);
        }
        PopupView::ToolsMenu => {
            // 7 项功能面板：上方 3×2 输入工具网格 + 第 4 行底部通栏「设置」，布局紧致对称
            let w = dp(384, dpi);
            let h = dp(41 * 4 + 1, dpi);
            return (w, h);
        }
        PopupView::TranslateBar => {
            let has_cands = snap_opt
                .is_some_and(|s| !s.preedit_display.is_empty() && !s.candidates.is_empty());
            let base_h = dp(42 + 34, dpi);
            let h = if has_cands {
                base_h + dp(22 + fonts.font_size, dpi)
            } else {
                base_h
            };
            return (dp(420, dpi), h);
        }
        PopupView::SymbolPicker => {
            // 8 分类全能符号/Emoji/颜文字面板：570×(36 Tab 栏 + 5 行 × 41dp) = 570×241dp
            let w = dp(570, dpi);
            let h = dp(SYMBOL_TAB_BAR_H + 41 * (EXPANDED_VISIBLE_ROWS as i32), dpi);
            return (w, h);
        }
        PopupView::ClipboardPicker => {
            let vis_rows = clipboard_count.clamp(1, EXPANDED_VISIBLE_ROWS) as i32;
            let w = dp(420, dpi);
            let h = dp(41 * vis_rows, dpi);
            return (w, h);
        }
        PopupView::SnippetPicker => {
            let total_rows = snippet_count + 1; // 含末行「编辑常用语」
            let vis_rows = total_rows.clamp(1, EXPANDED_VISIBLE_ROWS) as i32;
            let w = dp(420, dpi);
            let h = dp(41 * vis_rows, dpi);
            return (w, h);
        }
        PopupView::ExpandedList => {
            let Some(snap) = snap_opt else {
                return (dp(570, dpi), dp(41, dpi));
            };
            let py_h = if show_pinyin_row && !snap.preedit_display.is_empty() {
                pinyin_header_height(fonts, dpi)
            } else {
                0
            };
            if vertical {
                // 竖版向右展开：保持竖排高度，向右铺开最多 4 列（按实际候选列数自适应宽度）
                let v_rows = page_size.clamp(5, 9);
                let page_cap = v_rows * VERT_EXPAND_COLS;
                let block_start = (selected_index / page_cap) * page_cap;
                let rem = snap.candidates.len().saturating_sub(block_start);
                let vis_cols = rem.div_ceil(v_rows).clamp(2, VERT_EXPAND_COLS);
                let vis_rows = rem.min(v_rows).max(1) as i32;
                let row_h = dp(17 + fonts.font_size, dpi);
                let pad_v = dp(5, dpi);
                let footer_h = dp(32, dpi);
                let max_exp_w = (work_w * 78 / 100).min(dp(860, dpi)).max(dp(360, dpi));
                let dc = CreateCompatibleDC(null_mut());
                let mut col_w = dp(132, dpi);
                for c in snap.candidates.iter().skip(block_start).take(page_cap) {
                    let (iw, _, _) = measure_chip_width(dc, fonts, c, true, dp(196, dpi), dpi);
                    col_w = col_w.max(iw + dp(8, dpi));
                }
                let py_w = if py_h > 0 {
                    measure_pinyin_row_width(dc, fonts, snap, dpi)
                } else {
                    0
                };
                DeleteDC(dc);
                col_w = col_w.clamp(dp(128, dpi), dp(196, dpi));
                let w = (dp(10, dpi) + col_w * (vis_cols as i32))
                    .max(py_w)
                    .clamp(dp(276, dpi), max_exp_w);
                let h = py_h + pad_v * 2 + vis_rows * row_h + footer_h;
                return (w, h);
            }
            let rows = build_expanded_rows(&snap.candidates);
            let vis_rows = rows.len().clamp(1, EXPANDED_VISIBLE_ROWS) as i32;
            // 默认保持 570dp 精致 5×6 比例；若存在超长整句，按需舒展至屏幕工作区 82%（最高 1060dp）避免末尾截断
            let base_w = dp(570, dpi);
            let max_exp_w = (work_w * 82 / 100).min(dp(1060, dpi)).max(base_w);
            let mut w = base_w;
            if snap.candidates.iter().take(24).any(|c| c.text.chars().count() >= 12) {
                let dc = CreateCompatibleDC(null_mut());
                let mut need_w = base_w;
                for c in snap.candidates.iter().take(24) {
                    if c.text.chars().count() >= 12 {
                        let tw = measure_text_px(dc, fonts.word, &c.text);
                        // pad_x(5) + num_offset(19) + text + right_pad(10) + scrollbar(14)
                        need_w = need_w.max(tw + dp(56, dpi));
                    }
                }
                DeleteDC(dc);
                w = need_w.clamp(base_w, max_exp_w);
            }
            let h = py_h + dp(41 * vis_rows, dpi);
            return (w, h);
        }
        PopupView::Compact => {}
    }

    let Some(snap) = snap_opt else {
        return (dp(200, dpi), dp(41, dpi));
    };
    let dc = CreateCompatibleDC(null_mut());
    let pad_h = dp(5, dpi);
    let chip_gap = dp(4, dpi);
    // 右侧仅 2 个按钮：左留白 6 + 竖线 1 + 右留白 6 + [∨ 下拉 26dp] + 间距 2 + [⋯ 功能 26dp]
    let btn_sz = dp(26, dpi);
    let btn_gap = dp(2, dpi);
    let phrase_page = selected_index / page_size;
    let total_pages = snap.candidates.len().div_ceil(page_size).max(1);
    let pager_badge_w = if !vertical && total_pages > 1 && phrase_page > 0 {
        dp(34, dpi)
    } else {
        0
    };
    let action_cluster_w = dp(6, dpi) + 1 + dp(6, dpi) + btn_sz * 2 + btn_gap + pager_badge_w;
    let start = phrase_page * page_size;
    let slice = if start < snap.candidates.len() {
        &snap.candidates[start..(start + page_size).min(snap.candidates.len())]
    } else {
        &snap.candidates[..snap.candidates.len().min(page_size)]
    };

    let py_h = if show_pinyin_row && !snap.preedit_display.is_empty() {
        pinyin_header_height(fonts, dpi)
    } else {
        0
    };
    let py_w = if py_h > 0 {
        measure_pinyin_row_width(dc, fonts, snap, dpi)
    } else {
        0
    };

    if vertical {
        let row_h = dp(17 + fonts.font_size, dpi);
        let pad_v = dp(5, dpi);
        let footer_h = dp(32, dpi);
        let max_vert_w = (work_w * 65 / 100).min(dp(860, dpi)).max(dp(360, dpi));
        let max_vert_chip_w = (max_vert_w - pad_h * 2).max(dp(200, dpi));
        let mut max_row_w = dp(216, dpi).max(py_w);
        for c in slice {
            let (item_w, _, _) = measure_chip_width(dc, fonts, c, true, max_vert_chip_w, dpi);
            max_row_w = max_row_w.max(item_w + pad_h * 2 + dp(12, dpi));
        }
        DeleteDC(dc);
        let w = max_row_w.clamp(dp(216, dpi), max_vert_w);
        let rows_cnt = slice.len().max(1) as i32;
        let h = py_h + pad_v * 2 + rows_cnt * row_h + footer_h;
        return (w, h);
    }

    // 与 paint_popup 完全同源的逐个装入测宽：
    // 常规输入严格维持原有 min(640dp, 屏幕工作区 55%) 上限（保持原先紧凑宽度与精准候选条数，不拉宽普通词）；
    // 仅当第 1 条超长句本身超过 300dp（乃至超过 640dp 可用区）时，允许该条完整舒展至屏幕安全宽度，绝不砍尾巴也不压盖按钮！
    let base_max_win_w = dp(640, dpi).min((work_w * 55 / 100).max(dp(360, dpi)));
    let screen_max_win_w = (work_w - dp(32, dpi)).max(base_max_win_w);
    let base_chips_budget =
        (base_max_win_w - pad_h * 2 - chip_gap - action_cluster_w).max(dp(120, dpi));
    let single_chip_cap =
        (screen_max_win_w - pad_h * 2 - chip_gap - action_cluster_w).max(base_chips_budget);

    // 后续候选不再封顶 196dp：在总宽预算内完整展示邮箱/网址等长候选（不再把 wotrix@foxmail.com 截成
    // 「wotrix@foxmai...」）；下一候选装不下就让它退回下一页/展开面板，绝不显示半截文字。
    let secondary_chip_cap = base_chips_budget;
    let mut chips_w = 0;
    let mut fitted = 0usize;
    for c in slice {
        // 第 1 条允许按需完整显示（最高至屏幕安全宽）；后续条用满总宽预算，完整优先于塞满条数
        let cap = if fitted == 0 {
            single_chip_cap
        } else {
            secondary_chip_cap
        };
        let (item_w, _, _) = measure_chip_width(dc, fonts, c, true, cap, dpi);
        let add_w = if fitted == 0 { item_w } else { chip_gap + item_w };
        if fitted > 0 && chips_w + add_w > base_chips_budget {
            break;
        }
        chips_w += add_w;
        fitted += 1;
    }
    DeleteDC(dc);

    let compact_bar_h = py_h + dp(22 + fonts.font_size, dpi);
    let raw_w = (pad_h * 2 + chips_w + chip_gap + action_cluster_w).max(py_w);
    let eff_max_win_w = if fitted <= 1 || py_w > base_max_win_w {
        screen_max_win_w
    } else {
        base_max_win_w
    };
    let w = raw_w.clamp(dp(200, dpi), eff_max_win_w);
    (w, compact_bar_h)
}

unsafe fn measure_translate_bar_size(
    fonts: &FontSet,
    snap_opt: Option<&SessionSnapshot>,
    tr: &crate::translate::TranslateDisplaySnapshot,
    work_w: i32,
    dpi: u32,
) -> (i32, i32) {
    let dc = CreateCompatibleDC(null_mut());
    let preedit = snap_opt
        .map(|s| s.preedit_display.as_str())
        .unwrap_or("");
    let eff_src = if preedit.is_empty() {
        tr.source_text.as_str()
    } else if tr.source_text.is_empty() {
        preedit
    } else {
        tr.source_text.as_str()
    };
    let pill_label = crate::translate::lang_pill_text(&tr.target_lang, &tr.resolved_lang_label, eff_src);
    let pill_w = measure_text_px(dc, fonts.band_label, &pill_label) + dp(16, dpi);
    let result_text = match &tr.status {
        crate::translate::TranslateStatus::Ready => tr.translated.as_str(),
        crate::translate::TranslateStatus::Translating => "…",
        crate::translate::TranslateStatus::NeedConfig => "配置 AI 接口 ›",
        crate::translate::TranslateStatus::Error(msg) => msg.as_str(),
        crate::translate::TranslateStatus::Idle => "",
    };
    let top_w = dp(12, dpi)
        + pill_w
        + dp(10, dpi)
        + measure_text_px(dc, fonts.word, result_text)
        + dp(44, dpi);
    let mid_src_w = measure_text_px(dc, fonts.pinyin, &tr.source_text)
        + if preedit.is_empty() {
            0
        } else {
            measure_text_px(dc, fonts.pinyin, preedit) + dp(8, dpi)
        }
        + dp(32, dpi);
    let max_w = (work_w - dp(48, dpi)).clamp(dp(420, dpi), dp(580, dpi));
    let mut cand_row_w = 0;
    let has_cands = snap_opt
        .is_some_and(|s| !s.preedit_display.is_empty() && !s.candidates.is_empty());
    if let Some(snap) = snap_opt.filter(|_| has_cands) {
        let pad_x = dp(10, dpi);
        let chip_gap = dp(4, dpi);
        let mut total = pad_x * 2;
        for (i, c) in snap.candidates.iter().take(6).enumerate() {
            let (cw, _, _) = measure_chip_width(dc, fonts, c, true, max_w - pad_x * 2, dpi);
            let add = if i == 0 { cw } else { chip_gap + cw };
            if i > 0 && total + add > max_w {
                break;
            }
            total += add;
        }
        cand_row_w = total;
    }
    DeleteDC(dc);

    let w = top_w.max(mid_src_w).max(cand_row_w).clamp(dp(380, dpi), max_w);
    let top_h = dp(42, dpi);
    let mid_h = dp(34, dpi);
    let cand_h = if has_cands {
        dp(22 + fonts.font_size, dpi)
    } else {
        0
    };
    (w, top_h + mid_h + cand_h)
}

pub(crate) unsafe fn reposition_and_show(hwnd: HWND, ctx: &mut WindowCtx) {
    let (
        visible,
        active_sid,
        snap_opt,
        show_converted_base,
        toast_opt,
        toast_seq,
        personal_hint_opt,
        personal_hint_seq,
        page_size,
        view,
        sel_idx,
        clip_cnt,
        snip_cnt,
        quick_items,
        translate_snap,
        caret,
        caret_confirmed,
    ) = {
        let d = ctx.core.display.lock().unwrap();
        (
            d.visible,
            d.active_session_id,
            d.snapshot.clone(),
            d.show_converted_base,
            d.mode_toast.clone(),
            d.toast_seq,
            d.personal_hint.clone(),
            d.personal_hint_seq,
            d.page_size,
            d.view,
            d.selected_index,
            d.clipboard_items.len(),
            d.snippet_items.len(),
            d.quick_menu_items.clone(),
            d.translate.clone(),
            d.caret,
            d.caret_confirmed,
        )
    };

    if active_sid != ctx.last_session_id {
        ctx.last_session_id = active_sid;
        ctx.last_valid_caret = None;
        ctx.session_anchor = None;
        ctx.session_anchor_confirmed = false;
        ctx.session_above = None;
    }

    if !visible && toast_opt.is_none() && personal_hint_opt.is_none() {
        KillTimer(hwnd, TIMER_MODE_TOAST_ID);
        KillTimer(hwnd, TIMER_PERSONAL_HINT_ID);
        KillTimer(hwnd, TIMER_ANIM_ID);
        ctx.anim.reset_hidden();
        ctx.session_anchor = None;
        ctx.session_anchor_confirmed = false;
        ctx.session_above = None;
        ShowWindow(hwnd, SW_HIDE);
        return;
    }

    // 1. 先解析稳健光标锚点：
    //    - 宿主若偶发上报 (0,0)，优先沿用同会话上一次有效光标，绝不在打字途中飞去追鼠标指针！
    //    - UpdateCaret（caret_confirmed=true）是 UpdatePreedit 后对预编辑起点的真实屏幕坐标：
    //      只要此前尚未确认，必须无条件采纳它覆盖首帧猜测坐标，彻底消除“偏左 20px 未对齐”！
    //    - 确认之后同一次连续组合内若仍在同一行，锁定在起打首字母列，彻底消除长串输入左右乱跳！
    let raw_valid = caret.x != 0 || caret.y != 0;
    let incoming_anchor = if raw_valid {
        ctx.last_valid_caret = Some(caret);
        caret
    } else if let Some(prev) = ctx.last_valid_caret {
        prev
    } else {
        // 无边框游戏或自定义引擎若不返回光标坐标，稳定停靠在前台窗口底部偏下居中处，
        // 绝不追着鼠标指针乱飞或遮挡屏幕中心准星！
        let fg = GetForegroundWindow();
        let mut fr: RECT = std::mem::zeroed();
        if !fg.is_null() && GetWindowRect(fg, &mut fr) != 0 && (fr.right - fr.left) >= 320 {
            let fw = fr.right - fr.left;
            let anchor_x = fr.left + ((fw - 420) / 2).max(24);
            let anchor_y = (fr.bottom - 132).max(fr.top + 48);
            CaretRect {
                x: anchor_x,
                y: anchor_y,
                h: 22,
                w: 0,
            }
        } else {
            let mut pt = POINT { x: 200, y: 200 };
            GetCursorPos(&mut pt);
            CaretRect {
                x: pt.x,
                y: pt.y,
                h: 22,
                w: 0,
            }
        }
    };

    // 2. 按光标矩形中心确定目标显示器与该屏真实 DPI（跨不同缩放比双屏边缘时不误判为上一块屏）
    let (center_x, center_y) = incoming_anchor.center_point();
    let mon = MonitorFromPoint(
        POINT {
            x: center_x,
            y: center_y,
        },
        MONITOR_DEFAULTTONEAREST,
    );
    let dpi = ctx.ensure_dpi_for_monitor(mon, hwnd);

    let anchor = if visible {
        match ctx.session_anchor {
            Some(base) => {
                let same_line = (incoming_anchor.y - base.y).abs() <= dp(14, dpi);
                if caret_confirmed && !ctx.session_anchor_confirmed {
                    // 首帧猜测坐标升级为 UpdateCaret 精确坐标，立即对齐预编辑首字母左边缘
                    ctx.session_anchor = Some(incoming_anchor);
                    ctx.session_anchor_confirmed = true;
                    ctx.session_above = None;
                    incoming_anchor
                } else if same_line
                    && incoming_anchor.x >= base.x - dp(6, dpi)
                    && incoming_anchor.x <= base.x + dp(420, dpi)
                {
                    base
                } else {
                    ctx.session_anchor = Some(incoming_anchor);
                    ctx.session_anchor_confirmed = caret_confirmed;
                    ctx.session_above = None;
                    incoming_anchor
                }
            }
            None => {
                ctx.session_anchor = Some(incoming_anchor);
                ctx.session_anchor_confirmed = caret_confirmed;
                ctx.session_above = None;
                incoming_anchor
            }
        }
    } else {
        ctx.session_anchor = None;
        ctx.session_anchor_confirmed = false;
        ctx.session_above = None;
        incoming_anchor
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
    let work_w = (work.right - work.left).max(dp(640, dpi));

    let (win_w, win_h, is_toast) = if visible {
        KillTimer(hwnd, TIMER_MODE_TOAST_ID);
        KillTimer(hwnd, TIMER_PERSONAL_HINT_ID);
        let prefs_for_size = ctx.core.snapshot_prefs();
        let vertical = prefs_for_size.vertical_candidates;
        let show_pinyin_row = prefs_for_size.show_pinyin_row || show_converted_base;
        let (w, h) = if view == PopupView::TranslateBar {
            measure_translate_bar_size(&ctx.fonts, snap_opt.as_ref(), &translate_snap, work_w, dpi)
        } else {
            measure_window_size(
                &ctx.fonts,
                snap_opt.as_ref(),
                page_size,
                view,
                sel_idx,
                clip_cnt,
                snip_cnt,
                &quick_items,
                work_w,
                dpi,
                vertical,
                show_pinyin_row,
            )
        };
        (w, h, false)
    } else if let Some(hint) = personal_hint_opt.as_ref() {
        KillTimer(hwnd, TIMER_MODE_TOAST_ID);
        if ctx.last_personal_hint_seq != personal_hint_seq {
            ctx.last_personal_hint_seq = personal_hint_seq;
            SetTimer(hwnd, TIMER_PERSONAL_HINT_ID, PERSONAL_HINT_DURATION_MS, None);
        }
        let hdc = CreateCompatibleDC(null_mut());
        let label_w = measure_text_px(hdc, ctx.fonts.band_label, &hint.label) + dp(14, dpi);
        let val_w = measure_text_px(hdc, ctx.fonts.pinyin, &hint.full_value);
        let tab_w = measure_text_px(hdc, ctx.fonts.band_label, "Tab 补全") + dp(14, dpi);
        DeleteDC(hdc);
        let total_w = (dp(10, dpi) + label_w + dp(8, dpi) + val_w + dp(10, dpi) + tab_w + dp(10, dpi))
            .clamp(dp(180, dpi), dp(460, dpi));
        (total_w, dp(38, dpi), true)
    } else {
        KillTimer(hwnd, TIMER_PERSONAL_HINT_ID);
        let toast = toast_opt.as_ref().unwrap();
        if ctx.last_toast_seq != toast_seq {
            ctx.last_toast_seq = toast_seq;
            SetTimer(hwnd, TIMER_MODE_TOAST_ID, MODE_TOAST_DURATION_MS, None);
        }
        let (w, h) = match toast {
            ModeToastKind::CapsLockOn => (dp(108, dpi), dp(46, dpi)),
            ModeToastKind::Chinese | ModeToastKind::English => (dp(58, dpi), dp(46, dpi)),
            ModeToastKind::DeferredHint(ref msg) => {
                let est_dp = (msg.chars().count() as i32 * 12 + 30).clamp(112, 232);
                (dp(est_dp, dpi), dp(36, dpi))
            }
        };
        (w, h, true)
    };

    // 贴合呼吸间距：候选窗距输入行底边 5dp（对齐微信输入法/微软拼音视觉贴合感）；
    // 若宿主（如微信 Qt / Electron 多行框）GetTextExt 返回异常高度（<12dp 或 >36dp，多为整块输入框高而非单行字高），
    // 自动回退到标准单行字高 22dp，防止候选窗整体下坠悬空！
    let gap = dp(if is_toast { 6 } else { 5 }, dpi);
    let margin = dp(8, dpi);
    let min_h = dp(12, dpi);
    let max_h = dp(36, dpi);
    let caret_h = if anchor.h >= min_h && anchor.h <= max_h {
        anchor.h
    } else {
        dp(22, dpi)
    };
    let below_y = anchor.y + caret_h + gap;
    let above_y = (anchor.y - win_h - gap).max(work.top + margin);
    let need_above = below_y + win_h > work.bottom - margin;

    // 紧凑栏锁定上下方向防抖；展开大面板（5×6/符号/工具）独立避障，收起时自动回正不卡在上方
    let prefer_above = if visible && view == PopupView::Compact {
        match ctx.session_above {
            Some(true) => true,
            Some(false) => {
                if need_above {
                    ctx.session_above = Some(true);
                    true
                } else {
                    false
                }
            }
            None => {
                ctx.session_above = Some(need_above);
                need_above
            }
        }
    } else {
        need_above
    };
    let y = if prefer_above {
        above_y
    } else {
        let min_y = work.top + margin;
        let max_y = (work.bottom - win_h - margin).max(min_y);
        below_y.clamp(min_y, max_y)
    };

    let max_x = (work.right - win_w - margin).max(work.left + margin);
    let x = anchor.x.clamp(work.left + margin, max_x);

    let prefs_snap = ctx.core.snapshot_prefs();
    let motion = prefs_snap.candidate_motion.as_str();
    ctx.anim.show(motion);

    // 窗口坐标与宽高永远直达目标值，绝不反复重排导致 DWM 阴影抽搐
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        x,
        y,
        win_w,
        win_h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    let light = resolve_light_theme(&prefs_snap.theme_mode);
    let theme = Theme::for_accent(prefs_snap.accent_theme, light);
    ctx.sync_dwm_border(hwnd, light, &theme, !ctx.dwm_backdrop_ready);
    ctx.ensure_anim_timer(hwnd, motion);
    InvalidateRect(hwnd, null(), 0);
}

/// BitBlt 直接复制 RGB。首帧用主题底色混合，保持浅色背景稳定和文字可读。
/// 静止帧和关闭动效时只补齐 GDI 文字的 Alpha。
pub(crate) unsafe fn finish_opaque_frame(
    bits: *mut u32,
    w: i32,
    h: i32,
    reveal: Option<(u32, f32)>,
) {
    if bits.is_null() || w <= 0 || h <= 0 {
        return;
    }
    let pixels = std::slice::from_raw_parts_mut(bits, w as usize * h as usize);
    let Some((surface, progress)) = reveal.filter(|&(_, p)| p < 0.995) else {
        for pixel in pixels {
            *pixel |= 0xFF00_0000;
        }
        return;
    };
    // 不透明底色固定，前景对比度由 60% 过渡至 100%。
    let bg_weight = ((1.0 - progress.clamp(0.0, 1.0)) * 102.0).round() as u32;
    let fg_weight = 255 - bg_weight;
    for pixel in pixels {
        let channel = |shift: u32| {
            let fg = (*pixel >> shift) & 255;
            let bg = (surface >> shift) & 255;
            ((fg * fg_weight + bg * bg_weight + 127) / 255) << shift
        };
        *pixel = 0xFF00_0000 | channel(16) | channel(8) | channel(0);
    }
}

pub(crate) unsafe fn paint_popup(hwnd: HWND, ctx: &mut WindowCtx) {
    let dpi = ctx.ensure_dpi(hwnd);
    let prefs_snap = ctx.core.snapshot_prefs();
    let light = resolve_light_theme(&prefs_snap.theme_mode);
    let accent = prefs_snap.accent_theme;
    let motion = prefs_snap.candidate_motion.as_str();
    let theme = Theme::for_accent(accent, light);
    ctx.sync_dwm_border(hwnd, light, &theme, ctx.dwm_backdrop_ready);

    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let (mem_dc, dib_bits) = ctx.ensure_backbuffer(hdc, w, h);

    let mut g: *mut GpGraphics = null_mut();
    GdipCreateFromHDC(mem_dc, &mut g);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);

    // 铺满不透明纯色底面（ClearType 字体在实底上 100% 锐利零毛边）
    let mut bg_brush: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(theme.surface, &mut bg_brush);
    let full_path = gdip_make_rrect_path(0.0, 0.0, w as f32, h as f32, 0.0);
    GdipFillPath(g, bg_brush as *mut GpBrush, full_path);
    GdipDeleteBrush(bg_brush as *mut GpBrush);
    GdipDeletePath(full_path);

    let mut solid_opaque_surface = false;

    let mut disp = {
        let g = ctx.core.display.lock().unwrap();
        g.clone()
    };
    disp.hit_boxes.clear();
    let hover_idx = disp.hover_idx;
    let mut emoji_draws: Vec<(String, RECT, COLORREF)> = Vec::new();

    if disp.visible {
        let view = disp.view;
        let page_size = disp.page_size.clamp(1, 9);
        let trad_mode = disp.traditional_mode;
        let auto_space = disp.auto_space;
        let sel_idx = disp.selected_index;
        let scroll_row = disp.scroll_row;
        let tool_sel = disp.tool_selected;
        let sym_cat = disp.symbol_cat;
        let sym_sel = disp.symbol_selected;
        let sym_scroll = disp.symbol_scroll_row;
        let list_sel = disp.list_selected;
        let list_scroll = disp.list_scroll_row;
        let row_divider = if light {
            argb(255, 240, 238, 246)
        } else {
            argb(255, 58, 56, 70)
        };
        let scroll_thumb = if light {
            argb(255, 212, 208, 224)
        } else {
            argb(255, 98, 94, 114)
        };

        match view {
            PopupView::QuickMenu => {
                // =============================================================
                // 图一/图二同款：紧凑竖向多格式二级菜单（行高 40dp，选亮胶囊 32dp，1..9 快捷直出）
                // =============================================================
                let items = disp.quick_menu_items.clone();
                let vis_rows = items.len().min(9);
                let pad_x = dp(5, dpi);
                let row_h = dp(40, dpi);
                let pill_h = dp(32, dpi);
                let pill_r = dpf(7.0, dpi);

                for vr in 1..vis_rows {
                    let ly = ((vr as i32) * row_h) as f32;
                    gdip_draw_line(
                        g,
                        dp(4, dpi) as f32,
                        ly,
                        (w - dp(4, dpi)) as f32,
                        ly,
                        row_divider,
                        1.0,
                    );
                }

                for (idx, text) in items.iter().take(vis_rows).enumerate() {
                    let ry = (idx as i32) * row_h;
                    let pill_rc = RECT {
                        left: pad_x,
                        top: ry + (row_h - pill_h) / 2,
                        right: w - pad_x,
                        bottom: ry + (row_h + pill_h) / 2,
                    };
                    let slot_i = disp.hit_boxes.len();
                    let is_hi = idx == list_sel;
                    let is_hover = hover_idx == Some(slot_i);
                    if is_hi {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.selected_bg,
                        );
                    } else if is_hover {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.hover_bg,
                        );
                    }
                    let n_txt = format!("{}", idx + 1);
                    draw_text_aligned(
                        mem_dc,
                        &n_txt,
                        RECT {
                            left: pill_rc.left + dp(9, dpi),
                            top: pill_rc.top + dp(1, dpi),
                            right: pill_rc.left + dp(23, dpi),
                            bottom: pill_rc.bottom,
                        },
                        if is_hi { theme.selected_num } else { theme.text_faint },
                        ctx.fonts.num,
                        DT_LEFT | DT_VCENTER,
                    );
                    draw_text_aligned(
                        mem_dc,
                        text,
                        RECT {
                            left: pill_rc.left + dp(24, dpi),
                            top: pill_rc.top,
                            right: pill_rc.right - dp(9, dpi),
                            bottom: pill_rc.bottom,
                        },
                        if is_hi { theme.selected_text } else { theme.text },
                        ctx.fonts.word,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                    disp.hit_boxes.push(HitBox {
                        rect: pill_rc,
                        target: HitTarget::QuickMenuItem(idx),
                    });
                }
            }
            PopupView::ToolsMenu => {
                // =============================================================
                // 7 项功能面板：上方 3×2 输入工具网格 + 第 4 行通栏「设置」（384×165）
                // =============================================================
                let pad_x = dp(5, dpi);
                let pad_y = 0;
                let row_h = dp(41, dpi);
                let col_w = (w - pad_x * 2) / 2;
                let pill_h = dp(31, dpi);
                let pill_r = dpf(7.0, dpi);

                let _ = (auto_space, trad_mode);
                let items: [(&str, bool); 7] = [
                    ("翻译", false),
                    ("语音输入", false),
                    ("剪贴板", false),
                    ("常用语", false),
                    ("符号", false),
                    ("计算", false),
                    ("设置", true),
                ];

                for r in 1..4i32 {
                    let ly = (pad_y + r * row_h) as f32;
                    gdip_draw_line(g, dp(4, dpi) as f32, ly, (w - dp(4, dpi)) as f32, ly, row_divider, 1.0);
                }

                for (idx, (label, show_dot)) in items.iter().enumerate() {
                    let is_full_row = idx == 6;
                    let (row, pill_rc) = if is_full_row {
                        let cy = pad_y + 3 * row_h;
                        (
                            3,
                            RECT {
                                left: pad_x + dp(1, dpi),
                                top: cy + (row_h - pill_h) / 2,
                                right: w - pad_x - dp(4, dpi),
                                bottom: cy + (row_h + pill_h) / 2,
                            },
                        )
                    } else {
                        let row = (idx / 2) as i32;
                        let col = (idx % 2) as i32;
                        let cx = pad_x + col * col_w;
                        let cy = pad_y + row * row_h;
                        (
                            row,
                            RECT {
                                left: cx + dp(1, dpi),
                                top: cy + (row_h - pill_h) / 2,
                                right: cx + col_w - dp(4, dpi),
                                bottom: cy + (row_h + pill_h) / 2,
                            },
                        )
                    };
                    let _ = row;
                    let hit_slot = disp.hit_boxes.len();
                    let is_hi = idx == tool_sel;
                    let is_hover = hover_idx == Some(hit_slot);

                    if is_hi {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.selected_bg,
                        );
                    } else if is_hover {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.hover_bg,
                        );
                    }

                    let icon_cx = (pill_rc.left + dp(20, dpi)) as f32;
                    let icon_cy = ((pill_rc.top + pill_rc.bottom) as f32) * 0.5;
                    let icon_col = if is_hi {
                        argb(255, 255, 255, 255)
                    } else if light {
                        argb(255, 58, 56, 68)
                    } else {
                        argb(255, 224, 220, 236)
                    };
                    draw_tool_icon(g, icon_cx, icon_cy, idx, icon_col, dpi);

                    let text_x = pill_rc.left + dp(36, dpi);
                    let tw = measure_text_px(mem_dc, ctx.fonts.word, label);
                    draw_text_aligned(
                        mem_dc,
                        label,
                        RECT {
                            left: text_x,
                            top: pill_rc.top,
                            right: pill_rc.right - dp(16, dpi),
                            bottom: pill_rc.bottom,
                        },
                        if is_hi { theme.selected_text } else { theme.text },
                        ctx.fonts.word,
                        DT_LEFT | DT_VCENTER,
                    );

                    if idx == 0 && is_hi {
                        let hint = "空格";
                        let right = pill_rc.right - dp(10, dpi);
                        let left = right - measure_text_px(mem_dc, ctx.fonts.band_label, hint) - dp(2, dpi);
                        if left >= text_x + tw + dp(8, dpi) {
                            draw_text_aligned(
                                mem_dc,
                                hint,
                                RECT { left, right, ..pill_rc },
                                theme.selected_num,
                                ctx.fonts.band_label,
                                DT_LEFT | DT_VCENTER,
                            );
                        }
                    }
                    if *show_dot {
                        let dot_x = (text_x + tw + dp(4, dpi)).min(pill_rc.right - dp(22, dpi)) as f32;
                        let dot_y = (pill_rc.top + dp(6, dpi)) as f32;
                        gdip_fill_circle(
                            g,
                            dot_x,
                            dot_y,
                            dpf(2.6, dpi),
                            if is_hi {
                                argb(235, 255, 255, 255)
                            } else {
                                theme.brand
                            },
                        );
                    }
                    if is_full_row {
                        let arrow_rc = RECT {
                            left: pill_rc.right - dp(22, dpi),
                            top: pill_rc.top,
                            right: pill_rc.right - dp(8, dpi),
                            bottom: pill_rc.bottom,
                        };
                        draw_text_aligned(
                            mem_dc,
                            "›",
                            arrow_rc,
                            if is_hi { theme.selected_num } else { theme.text_faint },
                            ctx.fonts.word,
                            DT_CENTER | DT_VCENTER,
                        );
                    }

                    disp.hit_boxes.push(HitBox {
                        rect: pill_rc,
                        target: HitTarget::ToolItem(idx),
                    });
                }
            }
            PopupView::TranslateBar => {
                // =============================================================
                // 输入法内「边打边译」三层紧凑条（顶栏语种+译文 / 中栏原文+拼音 / 按需底栏候选）
                // =============================================================
                let tr = disp.translate.clone();
                let top_h = dp(42, dpi);
                let mid_h = dp(34, dpi);
                let pad_x = dp(10, dpi);

                let preedit_txt = disp
                    .snapshot
                    .as_ref()
                    .map(|s| s.preedit_display.as_str())
                    .unwrap_or("");
                let eff_src = if !tr.source_text.is_empty() {
                    tr.source_text.as_str()
                } else {
                    preedit_txt
                };

                // 1. 顶栏左侧语种胶囊
                let pill_label = crate::translate::lang_pill_text(
                    &tr.target_lang,
                    &tr.resolved_lang_label,
                    eff_src,
                );
                let pill_tw = measure_text_px(mem_dc, ctx.fonts.band_label, &pill_label);
                let pill_w = pill_tw + dp(16, dpi);
                let pill_h = dp(24, dpi);
                let pill_rc = RECT {
                    left: pad_x,
                    top: (top_h - pill_h) / 2,
                    right: pad_x + pill_w,
                    bottom: (top_h + pill_h) / 2,
                };
                let lang_slot = disp.hit_boxes.len();
                let lang_bg = if hover_idx == Some(lang_slot) {
                    theme.hover_bg
                } else {
                    argb_with_alpha(theme.brand, if light { 22 } else { 38 })
                };
                gdip_fill_rrect(
                    g,
                    pill_rc.left as f32,
                    pill_rc.top as f32,
                    pill_w as f32,
                    pill_h as f32,
                    dpf(6.0, dpi),
                    lang_bg,
                );
                draw_text_aligned(
                    mem_dc,
                    &pill_label,
                    pill_rc,
                    argb_to_colorref(theme.brand_strong),
                    ctx.fonts.band_label,
                    DT_CENTER | DT_VCENTER,
                );
                disp.hit_boxes.push(HitBox {
                    rect: pill_rc,
                    target: HitTarget::TranslateSwitchLang,
                });

                // 顶栏右侧关闭按钮 `×`
                let close_sz = dp(24, dpi);
                let close_rc = RECT {
                    left: w - pad_x - close_sz,
                    top: (top_h - close_sz) / 2,
                    right: w - pad_x,
                    bottom: (top_h + close_sz) / 2,
                };
                let close_slot = disp.hit_boxes.len();
                if hover_idx == Some(close_slot) {
                    gdip_fill_rrect(
                        g,
                        close_rc.left as f32,
                        close_rc.top as f32,
                        close_sz as f32,
                        close_sz as f32,
                        dpf(6.0, dpi),
                        theme.hover_bg,
                    );
                }
                let x_cx = ((close_rc.left + close_rc.right) as f32) * 0.5;
                let x_cy = ((close_rc.top + close_rc.bottom) as f32) * 0.5;
                let x_r = dpf(3.6, dpi);
                let x_col = if hover_idx == Some(close_slot) {
                    theme.brand_strong
                } else {
                    theme.text_dim_argb
                };
                gdip_draw_line(g, x_cx - x_r, x_cy - x_r, x_cx + x_r, x_cy + x_r, x_col, dpf(1.3, dpi));
                gdip_draw_line(g, x_cx + x_r, x_cy - x_r, x_cx - x_r, x_cy + x_r, x_col, dpf(1.3, dpi));
                disp.hit_boxes.push(HitBox {
                    rect: close_rc,
                    target: HitTarget::TranslateClose,
                });

                // 顶栏中部译文正文区
                let res_rc = RECT {
                    left: pill_rc.right + dp(8, dpi),
                    top: dp(5, dpi),
                    right: close_rc.left - dp(6, dpi),
                    bottom: top_h - dp(5, dpi),
                };
                if res_rc.right > res_rc.left + dp(20, dpi) {
                    match &tr.status {
                        crate::translate::TranslateStatus::Ready if !tr.translated.is_empty() => {
                            let hit_slot = disp.hit_boxes.len();
                            if hover_idx == Some(hit_slot) {
                                gdip_fill_rrect(
                                    g,
                                    res_rc.left as f32,
                                    res_rc.top as f32,
                                    (res_rc.right - res_rc.left) as f32,
                                    (res_rc.bottom - res_rc.top) as f32,
                                    dpf(6.0, dpi),
                                    theme.hover_bg,
                                );
                            }
                            draw_text_aligned(
                                mem_dc,
                                &tr.translated,
                                RECT {
                                    left: res_rc.left + dp(4, dpi),
                                    right: res_rc.right - dp(4, dpi),
                                    ..res_rc
                                },
                                theme.text,
                                ctx.fonts.word,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            disp.hit_boxes.push(HitBox {
                                rect: res_rc,
                                target: HitTarget::TranslateCommit,
                            });
                        }
                        crate::translate::TranslateStatus::Translating => {
                            draw_text_aligned(
                                mem_dc,
                                "…",
                                RECT {
                                    left: res_rc.left + dp(4, dpi),
                                    ..res_rc
                                },
                                theme.text_faint,
                                ctx.fonts.word,
                                DT_LEFT | DT_VCENTER,
                            );
                        }
                        crate::translate::TranslateStatus::NeedConfig => {
                            let hit_slot = disp.hit_boxes.len();
                            if hover_idx == Some(hit_slot) {
                                gdip_fill_rrect(
                                    g,
                                    res_rc.left as f32,
                                    res_rc.top as f32,
                                    (res_rc.right - res_rc.left) as f32,
                                    (res_rc.bottom - res_rc.top) as f32,
                                    dpf(6.0, dpi),
                                    theme.hover_bg,
                                );
                            }
                            draw_text_aligned(
                                mem_dc,
                                "配置 AI 接口 ›",
                                RECT {
                                    left: res_rc.left + dp(4, dpi),
                                    right: res_rc.right - dp(4, dpi),
                                    ..res_rc
                                },
                                argb_to_colorref(theme.brand_strong),
                                ctx.fonts.pinyin,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            disp.hit_boxes.push(HitBox {
                                rect: res_rc,
                                target: HitTarget::TranslateOpenSettings,
                            });
                        }
                        crate::translate::TranslateStatus::Error(msg) => {
                            let hit_slot = disp.hit_boxes.len();
                            draw_text_aligned(
                                mem_dc,
                                msg,
                                RECT {
                                    left: res_rc.left + dp(4, dpi),
                                    right: res_rc.right - dp(4, dpi),
                                    ..res_rc
                                },
                                theme.text_dim,
                                ctx.fonts.pinyin,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            let _ = hit_slot;
                            disp.hit_boxes.push(HitBox {
                                rect: res_rc,
                                target: HitTarget::TranslateCommit,
                            });
                        }
                        _ => {}
                    }
                }

                // 顶栏/中栏细分割线
                gdip_draw_line(
                    g,
                    dp(8, dpi) as f32,
                    top_h as f32,
                    (w - dp(8, dpi)) as f32,
                    top_h as f32,
                    theme.hairline,
                    1.0,
                );

                // 2. 中栏：已确认原文 + 正在输入的拼音串 + 品牌色细光标
                let mid_top = top_h;
                let mid_bot = top_h + mid_h;
                let max_x = (w - pad_x).max(pad_x + dp(24, dpi));
                let mut cx = pad_x + dp(2, dpi);
                if tr.source_text.is_empty() && preedit_txt.is_empty() {
                    draw_text_aligned(
                        mem_dc,
                        "输入文字翻译",
                        RECT {
                            left: cx,
                            top: mid_top,
                            right: max_x,
                            bottom: mid_bot,
                        },
                        theme.text_faint,
                        ctx.fonts.pinyin,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                } else {
                    if !tr.source_text.is_empty() {
                        let tw = measure_text_px(mem_dc, ctx.fonts.pinyin, &tr.source_text);
                        let draw_w = tw.min(max_x - cx);
                        if draw_w > 0 {
                            draw_text_aligned(
                                mem_dc,
                                &tr.source_text,
                                RECT {
                                    left: cx,
                                    top: mid_top,
                                    right: cx + draw_w,
                                    bottom: mid_bot,
                                },
                                theme.text,
                                ctx.fonts.pinyin,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            cx += draw_w;
                        }
                    }
                    if !preedit_txt.is_empty() && cx + dp(8, dpi) < max_x {
                        let pw = measure_text_px(mem_dc, ctx.fonts.pinyin, preedit_txt);
                        let pad_p = dp(3, dpi);
                        let draw_w = (pw + pad_p * 2).min(max_x - cx);
                        if draw_w > pad_p * 2 {
                            let pill_top = mid_top + dp(5, dpi);
                            let pill_bot = mid_bot - dp(5, dpi);
                            gdip_fill_rrect(
                                g,
                                cx as f32,
                                pill_top as f32,
                                draw_w as f32,
                                (pill_bot - pill_top).max(dp(16, dpi)) as f32,
                                dpf(4.5, dpi),
                                argb_with_alpha(theme.brand, if light { 28 } else { 44 }),
                            );
                            draw_text_aligned(
                                mem_dc,
                                preedit_txt,
                                RECT {
                                    left: cx + pad_p,
                                    top: mid_top,
                                    right: cx + draw_w - pad_p,
                                    bottom: mid_bot,
                                },
                                argb_to_colorref(theme.brand_strong),
                                ctx.fonts.pinyin,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            cx += draw_w;
                        }
                    }
                    let caret_x = (cx + dp(2, dpi)).min(max_x) as f32;
                    gdip_draw_line(
                        g,
                        caret_x,
                        (mid_top + dp(7, dpi)) as f32,
                        caret_x,
                        (mid_bot - dp(7, dpi)) as f32,
                        theme.brand_strong,
                        dpf(1.5, dpi),
                    );
                }

                // 3. 底栏：按需展开紧凑单行拼音候选（仅在正在敲拼音时显示）
                if let Some(snap) = disp.snapshot.as_ref() {
                    if !snap.preedit_display.is_empty() && !snap.candidates.is_empty() {
                        gdip_draw_line(
                            g,
                            dp(8, dpi) as f32,
                            mid_bot as f32,
                            (w - dp(8, dpi)) as f32,
                            mid_bot as f32,
                            theme.hairline,
                            1.0,
                        );
                        let page_start = (sel_idx / page_size) * page_size;
                        let page_end = (page_start + page_size).min(snap.candidates.len());
                        let chip_y = mid_bot + dp(5, dpi);
                        let chip_h = (h - mid_bot - dp(10, dpi)).max(dp(24, dpi));
                        let chip_r = dpf(7.0, dpi);
                        let chip_gap = dp(4, dpi);
                        let mut x = pad_x;
                        let right_lim = w - pad_x;
                        let mut shown_cands = 0usize;
                        for (offset, cand) in snap.candidates[page_start..page_end].iter().enumerate() {
                            let abs_idx = page_start + offset;
                            let avail = right_lim - x;
                            if avail < dp(44, dpi) {
                                break;
                            }
                            let (item_w, _, _) = measure_chip_width(
                                mem_dc,
                                &ctx.fonts,
                                cand,
                                true,
                                avail,
                                dpi,
                            );
                            if offset > 0 && x + item_w > right_lim {
                                break;
                            }
                            let chip_rc = RECT {
                                left: x,
                                top: chip_y,
                                right: (x + item_w).min(right_lim),
                                bottom: chip_y + chip_h,
                            };
                            let hit_slot = disp.hit_boxes.len();
                            let is_sel = abs_idx == sel_idx;
                            let is_hov = hover_idx == Some(hit_slot);
                            if is_sel {
                                gdip_fill_rrect(
                                    g,
                                    chip_rc.left as f32,
                                    chip_rc.top as f32,
                                    (chip_rc.right - chip_rc.left) as f32,
                                    chip_h as f32,
                                    chip_r,
                                    theme.selected_bg,
                                );
                            } else if is_hov {
                                gdip_fill_rrect(
                                    g,
                                    chip_rc.left as f32,
                                    chip_rc.top as f32,
                                    (chip_rc.right - chip_rc.left) as f32,
                                    chip_h as f32,
                                    chip_r,
                                    theme.hover_bg,
                                );
                            }
                            let num_str = format!("{}", offset + 1);
                            let num_x = chip_rc.left + dp(8, dpi);
                            let num_w = dp(10, dpi);
                            draw_text_aligned(
                                mem_dc,
                                &num_str,
                                RECT {
                                    left: num_x,
                                    top: chip_rc.top + dp(1, dpi),
                                    right: num_x + num_w,
                                    bottom: chip_rc.bottom,
                                },
                                if is_sel { theme.selected_num } else { theme.text_faint },
                                ctx.fonts.num,
                                DT_LEFT | DT_VCENTER,
                            );
                            let word_rc = RECT {
                                left: num_x + num_w + dp(3, dpi),
                                top: chip_rc.top,
                                right: chip_rc.right - dp(9, dpi),
                                bottom: chip_rc.bottom,
                            };
                            let word_col = if is_sel { theme.selected_text } else { theme.text };
                            if contains_color_emoji(&cand.text) {
                                emoji_draws.push((cand.text.clone(), word_rc, word_col));
                            } else {
                                draw_text_aligned(
                                    mem_dc,
                                    &cand.text,
                                    word_rc,
                                    word_col,
                                    ctx.fonts.word,
                                    DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                );
                            }
                            disp.hit_boxes.push(HitBox {
                                rect: chip_rc,
                                target: HitTarget::Candidate {
                                    cand_index: abs_idx,
                                    word: cand.text.clone(),
                                    clean_pinyin: snap.raw_active_input.clone(),
                                },
                            });
                            shown_cands += 1;
                            x = chip_rc.right + chip_gap;
                        }
                        if shown_cands > 0 {
                            disp.compact_visible_count = shown_cands;
                        }
                    }
                }
            }
            PopupView::ClipboardPicker => {
                // =============================================================
                // 本地剪贴板历史（行高 41dp，选亮色块 31dp，1..5 快捷直出）
                // =============================================================
                let items = disp.clipboard_items.clone();
                let pad_x = dp(5, dpi);
                let pad_y = 0;
                let row_h = dp(41, dpi);
                let right_scroll_pad = dp(12, dpi);
                let pill_h = dp(31, dpi);
                let pill_r = dpf(7.0, dpi);

                if items.is_empty() {
                    let rc_empty = RECT {
                        left: pad_x + dp(10, dpi),
                        top: pad_y,
                        right: w - pad_x - dp(10, dpi),
                        bottom: pad_y + row_h,
                    };
                    draw_text_aligned(
                        mem_dc,
                        "剪贴板暂无文本（复制文字后自动记录）",
                        rc_empty,
                        theme.text_dim,
                        ctx.fonts.word,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                } else {
                    let total_rows = items.len();
                    let vis_rows = total_rows.min(EXPANDED_VISIBLE_ROWS);
                    for vr in 1..vis_rows {
                        let ly = (pad_y + (vr as i32) * row_h) as f32;
                        gdip_draw_line(
                            g,
                            dp(4, dpi) as f32,
                            ly,
                            (w - right_scroll_pad - dp(2, dpi)) as f32,
                            ly,
                            row_divider,
                            1.0,
                        );
                    }
                    for vr in 0..vis_rows {
                        let idx = list_scroll + vr;
                        let Some(raw_text) = items.get(idx) else {
                            continue;
                        };
                        let ry = pad_y + (vr as i32) * row_h;
                        let pill_rc = RECT {
                            left: pad_x,
                            top: ry + (row_h - pill_h) / 2,
                            right: w - right_scroll_pad - dp(2, dpi),
                            bottom: ry + (row_h + pill_h) / 2,
                        };
                        let slot_i = disp.hit_boxes.len();
                        let is_hi = idx == list_sel;
                        let is_hover = hover_idx == Some(slot_i);
                        if is_hi {
                            gdip_fill_selected_pill(
                                g,
                                pill_rc.left as f32,
                                pill_rc.top as f32,
                                (pill_rc.right - pill_rc.left) as f32,
                                pill_h as f32,
                                pill_r,
                                &theme,
                            );
                        } else if is_hover {
                            gdip_fill_rrect(
                                g,
                                pill_rc.left as f32,
                                pill_rc.top as f32,
                                (pill_rc.right - pill_rc.left) as f32,
                                pill_h as f32,
                                pill_r,
                                theme.hover_bg,
                            );
                        }
                        let n_txt = format!("{}", vr + 1);
                        draw_text_aligned(
                            mem_dc,
                            &n_txt,
                            RECT {
                                left: pill_rc.left + dp(10, dpi),
                                top: pill_rc.top + dp(1, dpi),
                                right: pill_rc.left + dp(25, dpi),
                                bottom: pill_rc.bottom,
                            },
                            if is_hi { theme.selected_num } else { theme.text_faint },
                            ctx.fonts.num,
                            DT_LEFT | DT_VCENTER,
                        );
                        let preview = single_line_preview(raw_text);
                        draw_text_aligned(
                            mem_dc,
                            &preview,
                            RECT {
                                left: pill_rc.left + dp(27, dpi),
                                top: pill_rc.top,
                                right: pill_rc.right - dp(10, dpi),
                                bottom: pill_rc.bottom,
                            },
                            if is_hi { theme.selected_text } else { theme.text },
                            ctx.fonts.word,
                            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                        );
                        disp.hit_boxes.push(HitBox {
                            rect: pill_rc,
                            target: HitTarget::ClipboardItem(idx),
                        });
                    }
                    draw_thin_scrollbar(g, w, h, list_scroll, total_rows, scroll_thumb, dpi);
                }
            }
            PopupView::SnippetPicker => {
                // =============================================================
                // 常用语快捷列表（行高 41dp，选亮色块 31dp，末行支持一键打开编辑）
                // =============================================================
                let items = disp.snippet_items.clone();
                let total_rows = items.len() + 1;
                let vis_rows = total_rows.min(EXPANDED_VISIBLE_ROWS);
                let pad_x = dp(5, dpi);
                let pad_y = 0;
                let row_h = dp(41, dpi);
                let right_scroll_pad = dp(12, dpi);
                let pill_h = dp(31, dpi);
                let pill_r = dpf(7.0, dpi);

                for vr in 1..vis_rows {
                    let ly = (pad_y + (vr as i32) * row_h) as f32;
                    gdip_draw_line(
                        g,
                        dp(4, dpi) as f32,
                        ly,
                        (w - right_scroll_pad - dp(2, dpi)) as f32,
                        ly,
                        row_divider,
                        1.0,
                    );
                }

                for vr in 0..vis_rows {
                    let idx = list_scroll + vr;
                    if idx >= total_rows {
                        continue;
                    }
                    let is_editor_row = idx == items.len();
                    let ry = pad_y + (vr as i32) * row_h;
                    let pill_rc = RECT {
                        left: pad_x,
                        top: ry + (row_h - pill_h) / 2,
                        right: w - right_scroll_pad - dp(2, dpi),
                        bottom: ry + (row_h + pill_h) / 2,
                    };
                    let slot_i = disp.hit_boxes.len();
                    let is_hi = idx == list_sel;
                    let is_hover = hover_idx == Some(slot_i);
                    if is_hi {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.selected_bg,
                        );
                    } else if is_hover {
                        gdip_fill_rrect(
                            g,
                            pill_rc.left as f32,
                            pill_rc.top as f32,
                            (pill_rc.right - pill_rc.left) as f32,
                            pill_h as f32,
                            pill_r,
                            theme.hover_bg,
                        );
                    }
                    let n_txt = format!("{}", vr + 1);
                    draw_text_aligned(
                        mem_dc,
                        &n_txt,
                        RECT {
                            left: pill_rc.left + dp(10, dpi),
                            top: pill_rc.top + dp(1, dpi),
                            right: pill_rc.left + dp(25, dpi),
                            bottom: pill_rc.bottom,
                        },
                        if is_hi { theme.selected_num } else { theme.text_faint },
                        ctx.fonts.num,
                        DT_LEFT | DT_VCENTER,
                    );
                    let label = if is_editor_row {
                        "✎ 编辑常用语 (snippets.txt)".to_string()
                    } else {
                        single_line_preview(&items[idx])
                    };
                    draw_text_aligned(
                        mem_dc,
                        &label,
                        RECT {
                            left: pill_rc.left + dp(27, dpi),
                            top: pill_rc.top,
                            right: pill_rc.right - dp(10, dpi),
                            bottom: pill_rc.bottom,
                        },
                        if is_hi {
                            theme.selected_text
                        } else if is_editor_row {
                            theme.text_dim
                        } else {
                            theme.text
                        },
                        ctx.fonts.word,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                    disp.hit_boxes.push(HitBox {
                        rect: pill_rc,
                        target: if is_editor_row {
                            HitTarget::SnippetOpenEditor
                        } else {
                            HitTarget::SnippetItem(idx)
                        },
                    });
                }
                draw_thin_scrollbar(g, w, h, list_scroll, total_rows, scroll_thumb, dpi);
            }
            PopupView::SymbolPicker => {
                // =============================================================
                // 8 分类全能符号 / Emoji / 颜文字面板（570×241dp）：
                // 顶部 36dp 8 分类胶囊 Tab（常用/Emoji/颜文字/标点/数学/序号/箭头/希腊）
                // 下方 5×41dp 网格（符号与全彩 Emoji 为 6 列，颜文字自动切换 3 列宽格）
                // =============================================================
                let tab_h = dp(SYMBOL_TAB_BAR_H, dpi);
                let tab_pad_x = dp(6, dpi);
                let tab_count = symbols::SYMBOL_CATEGORIES.len() as i32;
                let tab_w = (w - tab_pad_x * 2) / tab_count.max(1);
                let tab_pill_h = dp(24, dpi);
                let tab_pill_r = dpf(6.0, dpi);

                for (ci, cdef) in symbols::SYMBOL_CATEGORIES.iter().enumerate() {
                    let tx = tab_pad_x + (ci as i32) * tab_w;
                    let trc = RECT {
                        left: tx + dp(2, dpi),
                        top: (tab_h - tab_pill_h) / 2,
                        right: tx + tab_w - dp(2, dpi),
                        bottom: (tab_h + tab_pill_h) / 2,
                    };
                    let slot_i = disp.hit_boxes.len();
                    let is_active = ci == sym_cat;
                    let is_hover = hover_idx == Some(slot_i);
                    if is_active {
                        gdip_fill_rrect(
                            g,
                            trc.left as f32,
                            trc.top as f32,
                            (trc.right - trc.left) as f32,
                            tab_pill_h as f32,
                            tab_pill_r,
                            theme.selected_bg,
                        );
                    } else if is_hover {
                        gdip_fill_rrect(
                            g,
                            trc.left as f32,
                            trc.top as f32,
                            (trc.right - trc.left) as f32,
                            tab_pill_h as f32,
                            tab_pill_r,
                            theme.hover_bg,
                        );
                    }
                    draw_text_aligned(
                        mem_dc,
                        cdef.name,
                        trc,
                        if is_active { theme.selected_text } else { theme.text_dim },
                        ctx.fonts.band_label,
                        DT_CENTER | DT_VCENTER,
                    );
                    disp.hit_boxes.push(HitBox {
                        rect: trc,
                        target: HitTarget::SymbolTab(ci),
                    });
                }
                gdip_draw_line(
                    g,
                    dp(4, dpi) as f32,
                    tab_h as f32,
                    (w - dp(4, dpi)) as f32,
                    tab_h as f32,
                    row_divider,
                    1.0,
                );

                let cat = symbols::current_category(sym_cat);
                let cols = cat.cols.max(1);
                let is_wide_kaomoji = cols <= 3;
                let pad_x = dp(5, dpi);
                let pad_y = tab_h;
                let row_h = dp(41, dpi);
                let right_scroll_pad = dp(14, dpi);
                let col_w = (w - pad_x - right_scroll_pad) / (cols as i32);
                let pill_h = dp(31, dpi);
                let pill_r = dpf(7.0, dpi);
                let total_rows = cat.items.len().div_ceil(cols);
                let vis_rows = total_rows.min(EXPANDED_VISIBLE_ROWS);
                let active_row = sym_sel / cols;
                let active_row_band = if light { 0xFFF5F1FD } else { 0xFF333042 };

                for vr in 1..vis_rows {
                    let ly = (pad_y + (vr as i32) * row_h) as f32;
                    gdip_draw_line(
                        g,
                        dp(4, dpi) as f32,
                        ly,
                        (w - right_scroll_pad - dp(2, dpi)) as f32,
                        ly,
                        row_divider,
                        1.0,
                    );
                }

                for vr in 0..vis_rows {
                    let abs_row = sym_scroll + vr;
                    let show_nums = abs_row == active_row;
                    let ry = pad_y + (vr as i32) * row_h;
                    if show_nums {
                        gdip_fill_rrect(
                            g,
                            pad_x as f32,
                            (ry + (row_h - pill_h) / 2) as f32,
                            (w - pad_x - right_scroll_pad - dp(4, dpi)) as f32,
                            pill_h as f32,
                            pill_r,
                            active_row_band,
                        );
                    }
                    for c in 0..cols {
                        let idx = abs_row * cols + c;
                        let Some(&sym) = cat.items.get(idx) else {
                            continue;
                        };
                        let cx = pad_x + (c as i32) * col_w;
                        let pill_rc = RECT {
                            left: cx,
                            top: ry + (row_h - pill_h) / 2,
                            right: cx + col_w - dp(6, dpi),
                            bottom: ry + (row_h + pill_h) / 2,
                        };
                        let slot_i = disp.hit_boxes.len();
                        let is_hi = idx == sym_sel;
                        let is_hover = hover_idx == Some(slot_i);

                        if is_hi {
                            gdip_fill_selected_pill(
                                g,
                                pill_rc.left as f32,
                                pill_rc.top as f32,
                                (pill_rc.right - pill_rc.left) as f32,
                                pill_h as f32,
                                pill_r,
                                &theme,
                            );
                        } else if is_hover {
                            gdip_fill_rrect(
                                g,
                                pill_rc.left as f32,
                                pill_rc.top as f32,
                                (pill_rc.right - pill_rc.left) as f32,
                                pill_h as f32,
                                pill_r,
                                theme.hover_bg,
                            );
                        }

                        let sym_rc = RECT {
                            left: pill_rc.left + dp(22, dpi),
                            top: pill_rc.top,
                            right: pill_rc.right - dp(6, dpi),
                            bottom: pill_rc.bottom,
                        };
                        let sym_color = if is_hi { theme.selected_text } else { theme.text };
                        if show_nums {
                            let n_txt = format!("{}", c + 1);
                            draw_text_aligned(
                                mem_dc,
                                &n_txt,
                                RECT {
                                    left: pill_rc.left + dp(8, dpi),
                                    top: pill_rc.top + dp(1, dpi),
                                    right: pill_rc.left + dp(22, dpi),
                                    bottom: pill_rc.bottom,
                                },
                                if is_hi { theme.selected_num } else { theme.text_faint },
                                ctx.fonts.num,
                                DT_LEFT | DT_VCENTER,
                            );
                        }
                        if !is_wide_kaomoji && contains_color_emoji(sym) {
                            emoji_draws.push((sym.to_string(), sym_rc, sym_color));
                        } else {
                            let font = if is_wide_kaomoji {
                                ctx.fonts.band_label
                            } else {
                                ctx.fonts.word
                            };
                            draw_text_aligned(
                                mem_dc,
                                sym,
                                sym_rc,
                                sym_color,
                                font,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                        }

                        disp.hit_boxes.push(HitBox {
                            rect: pill_rc,
                            target: HitTarget::SymbolItem(idx),
                        });
                    }
                }
                draw_thin_scrollbar_range(
                    g,
                    w,
                    tab_h,
                    h - tab_h,
                    sym_scroll,
                    total_rows,
                    scroll_thumb,
                    dpi,
                );
            }
            PopupView::ExpandedList => {
                // =============================================================
                // 微信输入法图二 1:1 精确还原：570×205，行高 41dp，单格选亮色块 86×31dp
                // =============================================================
                if let Some(snap) = disp.snapshot.clone() {
                    let clean_py: String = snap
                        .raw_active_input
                        .bytes()
                        .filter(|b| b.is_ascii_lowercase())
                        .map(|b| b as char)
                        .collect();
                    let rows = build_expanded_rows(&snap.candidates);
                    let total_rows = rows.len().max(1);
                    let vis_rows = total_rows.min(EXPANDED_VISIBLE_ROWS);
                    let (active_row, _) = find_row_col_of_cand(&rows, sel_idx);

                    let py_h = if (prefs_snap.show_pinyin_row || disp.show_converted_base) && !snap.preedit_display.is_empty() {
                        let hh = pinyin_header_height(&ctx.fonts, dpi);
                        draw_pinyin_header_row(
                            mem_dc,
                            g,
                            &ctx.fonts,
                            &theme,
                            light,
                            &snap,
                            w,
                            hh,
                            dpi,
                        );
                        hh
                    } else {
                        0
                    };

                    if prefs_snap.vertical_candidates {
                        // =========================================================
                        // 竖版向右展开（4 列竖排，左列保持原序，当前激活列显示 1..N 数字）
                        // =========================================================
                        let v_rows = page_size.clamp(5, 9);
                        let page_cap = v_rows * VERT_EXPAND_COLS;
                        let total_cands = snap.candidates.len();
                        let total_blocks = total_cands.div_ceil(page_cap).max(1);
                        let cur_block = (sel_idx / page_cap).min(total_blocks - 1);
                        let block_start = cur_block * page_cap;
                        let rem = total_cands.saturating_sub(block_start);
                        let vis_cols = rem.div_ceil(v_rows).clamp(2, VERT_EXPAND_COLS);
                        let active_col = (sel_idx.saturating_sub(block_start)) / v_rows;

                        let pad_x = dp(5, dpi);
                        let pad_v = dp(5, dpi);
                        let row_h = dp(17 + ctx.fonts.font_size, dpi);
                        let footer_h = dp(32, dpi);
                        let col_w = ((w - pad_x * 2) / (vis_cols as i32)).max(dp(110, dpi));
                        let pill_h = (row_h - dp(4, dpi)).max(dp(26, dpi));
                        let pill_r = dpf(7.0, dpi);
                        let foot_top = h - footer_h;

                        // 列间柔和细竖线
                        for col in 1..vis_cols {
                            let lx = (pad_x + (col as i32) * col_w) as f32;
                            gdip_draw_line(
                                g,
                                lx,
                                (py_h + dp(8, dpi)) as f32,
                                lx,
                                (foot_top - dp(6, dpi)) as f32,
                                row_divider,
                                1.0,
                            );
                        }

                        for col in 0..vis_cols {
                            let cx = pad_x + (col as i32) * col_w;
                            let show_nums = col == active_col;
                            for r in 0..v_rows {
                                let cand_idx = block_start + col * v_rows + r;
                                let Some(cand) = snap.candidates.get(cand_idx) else {
                                    break;
                                };
                                let ry = py_h + pad_v + (r as i32) * row_h;
                                let pill_rc = RECT {
                                    left: cx + dp(3, dpi),
                                    top: ry + (row_h - pill_h) / 2,
                                    right: cx + col_w - dp(4, dpi),
                                    bottom: ry + (row_h + pill_h) / 2,
                                };
                                let slot_i = disp.hit_boxes.len();
                                let is_hi = cand_idx == sel_idx;
                                let is_hover = hover_idx == Some(slot_i);

                                if is_hi {
                                    gdip_fill_selected_pill(
                                        g,
                                        pill_rc.left as f32,
                                        pill_rc.top as f32,
                                        (pill_rc.right - pill_rc.left) as f32,
                                        pill_h as f32,
                                        pill_r,
                                        &theme,
                                    );
                                } else if is_hover {
                                    gdip_fill_rrect(
                                        g,
                                        pill_rc.left as f32,
                                        pill_rc.top as f32,
                                        (pill_rc.right - pill_rc.left) as f32,
                                        pill_h as f32,
                                        pill_r,
                                        theme.hover_bg,
                                    );
                                }

                                if show_nums {
                                    let n_txt = format!("{}", r + 1);
                                    draw_text_aligned(
                                        mem_dc,
                                        &n_txt,
                                        RECT {
                                            left: pill_rc.left + dp(7, dpi),
                                            top: pill_rc.top + dp(1, dpi),
                                            right: pill_rc.left + dp(19, dpi),
                                            bottom: pill_rc.bottom,
                                        },
                                        if is_hi { theme.selected_num } else { theme.text_faint },
                                        ctx.fonts.num,
                                        DT_LEFT | DT_VCENTER,
                                    );
                                }
                                let text_left = pill_rc.left + if show_nums { dp(21, dpi) } else { dp(10, dpi) };
                                let exp_text_rc = RECT {
                                    left: text_left,
                                    top: pill_rc.top,
                                    right: pill_rc.right - dp(6, dpi),
                                    bottom: pill_rc.bottom,
                                };
                                let exp_text_col = if is_hi { theme.selected_text } else { theme.text };
                                if contains_color_emoji(&cand.text) {
                                    emoji_draws.push((cand.text.clone(), exp_text_rc, exp_text_col));
                                } else {
                                    let cand_font = ctx.fonts.pick_word_font(mem_dc, &cand.text);
                                    draw_text_aligned(
                                        mem_dc,
                                        &cand.text,
                                        exp_text_rc,
                                        exp_text_col,
                                        cand_font,
                                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                    );
                                }

                                disp.hit_boxes.push(HitBox {
                                    rect: pill_rc,
                                    target: HitTarget::Candidate {
                                        cand_index: cand_idx,
                                        word: cand.text.clone(),
                                        clean_pinyin: candidate_clean_pinyin(&clean_py, cand),
                                    },
                                });
                            }
                        }

                        // 竖版向右展开底部工具栏：左侧翻页 ‹ 1/2 › + 右侧 [‹ 收起] | [⋯ 工具]
                        gdip_draw_line(
                            g,
                            dp(8, dpi) as f32,
                            foot_top as f32,
                            (w - dp(8, dpi)) as f32,
                            foot_top as f32,
                            theme.hairline,
                            1.0,
                        );
                        let v_btn_sz = dp(24, dpi);
                        let v_btn_top = foot_top + (footer_h - v_btn_sz) / 2;
                        let v_btn_r = dpf(6.0, dpi);

                        // 左侧翻页控件
                        let prev_rc = RECT {
                            left: dp(8, dpi),
                            top: v_btn_top,
                            right: dp(8, dpi) + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let prev_slot = disp.hit_boxes.len();
                        let can_prev = cur_block > 0;
                        if can_prev && hover_idx == Some(prev_slot) {
                            gdip_fill_rrect(g, prev_rc.left as f32, prev_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_chevron_left_icon(
                            g,
                            prev_rc,
                            if !can_prev {
                                argb_with_alpha(theme.text_dim_argb, 95)
                            } else if hover_idx == Some(prev_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        if can_prev {
                            disp.hit_boxes.push(HitBox { rect: prev_rc, target: HitTarget::ActionPagePrev });
                        }

                        let page_txt = format!("{} / {}", cur_block + 1, total_blocks);
                        let page_rc = RECT {
                            left: prev_rc.right + dp(2, dpi),
                            top: foot_top,
                            right: prev_rc.right + dp(40, dpi),
                            bottom: h,
                        };
                        draw_text_aligned(mem_dc, &page_txt, page_rc, theme.text_faint, ctx.fonts.band_label, DT_CENTER | DT_VCENTER);

                        let next_rc = RECT {
                            left: page_rc.right + dp(2, dpi),
                            top: v_btn_top,
                            right: page_rc.right + dp(2, dpi) + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let next_slot = disp.hit_boxes.len();
                        let can_next = cur_block + 1 < total_blocks;
                        if can_next && hover_idx == Some(next_slot) {
                            gdip_fill_rrect(g, next_rc.left as f32, next_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_chevron_right_icon(
                            g,
                            next_rc,
                            if !can_next {
                                argb_with_alpha(theme.text_dim_argb, 95)
                            } else if hover_idx == Some(next_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        if can_next {
                            disp.hit_boxes.push(HitBox { rect: next_rc, target: HitTarget::ActionPageNext });
                        }

                        // 右侧：[‹ 向左收起] | [⋯ 功能工具]
                        let v_more_x = w - dp(8, dpi) - v_btn_sz;
                        let v_div_x = (v_more_x - dp(5, dpi)) as f32;
                        let v_collapse_x = v_more_x - dp(11, dpi) - v_btn_sz;
                        gdip_draw_line(
                            g,
                            v_div_x,
                            (foot_top + dp(7, dpi)) as f32,
                            v_div_x,
                            (h - dp(7, dpi)) as f32,
                            theme.hairline,
                            1.0,
                        );
                        let collapse_rc = RECT {
                            left: v_collapse_x,
                            top: v_btn_top,
                            right: v_collapse_x + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let collapse_slot = disp.hit_boxes.len();
                        if hover_idx == Some(collapse_slot) {
                            gdip_fill_rrect(g, collapse_rc.left as f32, collapse_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_chevron_left_icon(
                            g,
                            collapse_rc,
                            if hover_idx == Some(collapse_slot) { theme.brand_strong } else { theme.text_dim_argb },
                            dpi,
                        );
                        disp.hit_boxes.push(HitBox { rect: collapse_rc, target: HitTarget::ActionToggleExpand });

                        let more_rc = RECT {
                            left: v_more_x,
                            top: v_btn_top,
                            right: v_more_x + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let more_slot = disp.hit_boxes.len();
                        if hover_idx == Some(more_slot) {
                            gdip_fill_rrect(g, more_rc.left as f32, more_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_more_dots_icon(
                            g,
                            more_rc,
                            if hover_idx == Some(more_slot) { theme.brand_strong } else { theme.text_dim_argb },
                            dpi,
                        );
                        disp.hit_boxes.push(HitBox { rect: more_rc, target: HitTarget::ActionOpenTools });
                    } else {
                    let pad_x = dp(5, dpi);
                    let pad_y = py_h;
                    let row_h = dp(41, dpi);
                    let right_scroll_pad = dp(14, dpi);
                    let unit_w = (w - pad_x - right_scroll_pad) / (EXPANDED_GRID_COLS as i32);
                    let pill_h = dp(31, dpi);
                    let pill_r = dpf(7.0, dpi);

                    for vr in 1..vis_rows {
                        let ly = (pad_y + (vr as i32) * row_h) as f32;
                        gdip_draw_line(
                            g,
                            dp(4, dpi) as f32,
                            ly,
                            (w - right_scroll_pad - dp(2, dpi)) as f32,
                            ly,
                            row_divider,
                            1.0,
                        );
                    }

                    for vr in 0..vis_rows {
                        let abs_row = scroll_row + vr;
                        let Some(row_items) = rows.get(abs_row) else {
                            continue;
                        };
                        let show_nums = abs_row == active_row;
                        let ry = pad_y + (vr as i32) * row_h;
                        for (pos_in_row, &(cand_idx, col_start, col_span)) in
                            row_items.iter().enumerate()
                        {
                            let Some(cand) = snap.candidates.get(cand_idx) else {
                                continue;
                            };
                            let cx = pad_x + (col_start as i32) * unit_w;
                            let cw = (col_span as i32) * unit_w;
                            let pill_rc = RECT {
                                left: cx,
                                top: ry + (row_h - pill_h) / 2,
                                right: cx + cw - dp(8, dpi),
                                bottom: ry + (row_h + pill_h) / 2,
                            };
                            let slot_i = disp.hit_boxes.len();
                            let is_hi = cand_idx == sel_idx;
                            let is_hover = hover_idx == Some(slot_i);

                            if is_hi {
                                gdip_fill_selected_pill(
                                    g,
                                    pill_rc.left as f32,
                                    pill_rc.top as f32,
                                    (pill_rc.right - pill_rc.left) as f32,
                                    pill_h as f32,
                                    pill_r,
                                    &theme,
                                );
                            } else if is_hover {
                                gdip_fill_rrect(
                                    g,
                                    pill_rc.left as f32,
                                    pill_rc.top as f32,
                                    (pill_rc.right - pill_rc.left) as f32,
                                    pill_h as f32,
                                    pill_r,
                                    theme.hover_bg,
                                );
                            }

                            let exp_text_rc = RECT {
                                left: pill_rc.left + dp(20, dpi),
                                top: pill_rc.top,
                                right: pill_rc.right - dp(6, dpi),
                                bottom: pill_rc.bottom,
                            };
                            let exp_text_col = if is_hi { theme.selected_text } else { theme.text };
                            if show_nums && pos_in_row < 6 {
                                let n_txt = format!("{}", pos_in_row + 1);
                                draw_text_aligned(
                                    mem_dc,
                                    &n_txt,
                                    RECT {
                                        left: pill_rc.left + dp(7, dpi),
                                        top: pill_rc.top + dp(1, dpi),
                                        right: pill_rc.left + dp(19, dpi),
                                        bottom: pill_rc.bottom,
                                    },
                                    if is_hi { theme.selected_num } else { theme.text_faint },
                                    ctx.fonts.num,
                                    DT_LEFT | DT_VCENTER,
                                );
                            }
                            if contains_color_emoji(&cand.text) {
                                emoji_draws.push((cand.text.clone(), exp_text_rc, exp_text_col));
                            } else {
                                let cand_font = ctx.fonts.pick_word_font(mem_dc, &cand.text);
                                draw_text_aligned(
                                    mem_dc,
                                    &cand.text,
                                    exp_text_rc,
                                    exp_text_col,
                                    cand_font,
                                    DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                );
                            }

                            disp.hit_boxes.push(HitBox {
                                rect: pill_rc,
                                target: HitTarget::Candidate {
                                    cand_index: cand_idx,
                                    word: cand.text.clone(),
                                    clean_pinyin: candidate_clean_pinyin(&clean_py, cand),
                                },
                            });
                        }
                    }

                    draw_thin_scrollbar_range(
                        g,
                        w,
                        py_h,
                        h - py_h,
                        scroll_row,
                        total_rows,
                        scroll_thumb,
                        dpi,
                    );
                    }
                }
            }
            PopupView::Compact => {
                // =============================================================
                // 默认紧凑单行（严格对齐微信输入法第一行：栏高 41dp，色块 86+×31dp）
                // =============================================================
                if let Some(snap) = disp.snapshot.clone() {
                    let clean_py: String = snap
                        .raw_active_input
                        .bytes()
                        .filter(|b| b.is_ascii_lowercase())
                        .map(|b| b as char)
                        .collect();

                    let py_h = if (prefs_snap.show_pinyin_row || disp.show_converted_base) && !snap.preedit_display.is_empty() {
                        let hh = pinyin_header_height(&ctx.fonts, dpi);
                        draw_pinyin_header_row(
                            mem_dc,
                            g,
                            &ctx.fonts,
                            &theme,
                            light,
                            &snap,
                            w,
                            hh,
                            dpi,
                        );
                        hh
                    } else {
                        0
                    };

                    let bar_h = dp(22 + ctx.fonts.font_size, dpi);
                    let pad_h = dp(5, dpi);
                    let chip_h = (bar_h - dp(10, dpi)).max(dp(26, dpi));
                    let chip_top = py_h + (bar_h - chip_h) / 2;
                    let chip_pad_l = dp(8, dpi);
                    let chip_num_w = dp(10, dpi);
                    let chip_num_gap = dp(3, dpi);
                    let chip_gap = dp(4, dpi);
                    let chip_r = dpf(7.0, dpi);

                    let btn_sz = dp(26, dpi);
                    let btn_gap = dp(2, dpi);
                    let div_pad_l = dp(6, dpi);
                    let div_pad_r = dp(6, dpi);
                    let total_cands = snap.candidates.len();
                    let total_pages = total_cands.div_ceil(page_size).max(1);
                    let cur_page = (sel_idx / page_size).min(total_pages - 1);
                    let page_start = cur_page * page_size;
                    let page_end = (page_start + page_size).min(total_cands);

                    let pager_badge_w = if !prefs_snap.vertical_candidates && total_pages > 1 && cur_page > 0 {
                        dp(34, dpi)
                    } else {
                        0
                    };
                    let action_cluster_w = div_pad_l + 1 + div_pad_r + btn_sz * 2 + btn_gap + pager_badge_w;
                    let chips_right_limit = w - pad_h - chip_gap - action_cluster_w;

                    if prefs_snap.vertical_candidates {
                        // =========================================================
                        // 竖向排列紧凑候选卡片（每行一个候选 + 底部页码/展开/功能栏）
                        // =========================================================
                        let row_h = dp(17 + ctx.fonts.font_size, dpi);
                        let pad_v = dp(5, dpi);
                        let footer_h = dp(32, dpi);
                        let row_pad_x = dp(5, dpi);
                        let pill_h = (row_h - dp(4, dpi)).max(dp(26, dpi));
                        let mut y = py_h + pad_v;

                        let max_vert_chip_w = (w - row_pad_x * 2).max(dp(160, dpi));
                        let mut vert_items: Vec<(usize, usize, RECT, i32, i32)> =
                            Vec::with_capacity(page_end - page_start);
                        let mut hi_pill_rc: Option<RECT> = None;
                        for (local_i, cand_idx) in (page_start..page_end).enumerate() {
                            let c = &snap.candidates[cand_idx];
                            let (_, tw, comment_w) =
                                measure_chip_width(mem_dc, &ctx.fonts, c, true, max_vert_chip_w, dpi);
                            let pill_top = y + (row_h - pill_h) / 2;
                            let item_rc = RECT {
                                left: row_pad_x,
                                top: pill_top,
                                right: w - row_pad_x,
                                bottom: pill_top + pill_h,
                            };
                            if cand_idx == sel_idx {
                                hi_pill_rc = Some(item_rc);
                            }
                            vert_items.push((local_i, cand_idx, item_rc, tw, comment_w));
                            y += row_h;
                        }

                        // 先绘制悬停底色，再在上方绘制丝滑贴轨滑行的选中胶囊
                        let base_hit_slot = disp.hit_boxes.len();
                        for (idx_in_page, &(_, cand_idx, item_rc, _, _)) in vert_items.iter().enumerate() {
                            if cand_idx != sel_idx && hover_idx == Some(base_hit_slot + idx_in_page) {
                                gdip_fill_rrect(
                                    g,
                                    item_rc.left as f32,
                                    item_rc.top as f32,
                                    (item_rc.right - item_rc.left) as f32,
                                    pill_h as f32,
                                    chip_r,
                                    theme.hover_bg,
                                );
                            }
                        }
                        if let Some(hrc) = hi_pill_rc {
                            let (px, py, pw, ph) = ctx.anim.sync_pill(hrc, true, cur_page, motion);
                            gdip_fill_selected_pill(g, px, py, pw, ph, chip_r, &theme);
                        }

                        for &(local_i, cand_idx, item_rc, tw, comment_w) in &vert_items {
                            let c = &snap.candidates[cand_idx];
                            let pill_top = item_rc.top;
                            let is_hi = cand_idx == sel_idx;
                            let num_str = format!("{}", local_i + 1);
                            draw_text_aligned(
                                mem_dc,
                                &num_str,
                                RECT {
                                    left: item_rc.left + chip_pad_l,
                                    top: pill_top + dp(1, dpi),
                                    right: item_rc.left + chip_pad_l + chip_num_w,
                                    bottom: pill_top + pill_h,
                                },
                                if is_hi { theme.selected_num } else { theme.text_faint },
                                ctx.fonts.num,
                                DT_LEFT | DT_VCENTER,
                            );
                            let action_icon = tj_filter::vmode::parse_action_tag(c.comment.as_deref());
                            let text_col = if is_hi { theme.selected_text } else { theme.text };
                            let mut text_x = item_rc.left + chip_pad_l + chip_num_w + chip_num_gap;
                            if let Some(act) = action_icon {
                                draw_action_chip_icon(
                                    g,
                                    (text_x + dp(7, dpi)) as f32,
                                    (pill_top + pill_h / 2) as f32,
                                    act,
                                    colorref_to_argb(text_col),
                                    dpi,
                                );
                                text_x += dp(18, dpi);
                            }
                            let text_rc = RECT {
                                left: text_x,
                                top: pill_top,
                                right: (text_x + tw + dp(2, dpi)).min(item_rc.right - dp(8, dpi)),
                                bottom: pill_top + pill_h,
                            };
                            if contains_color_emoji(&c.text) {
                                emoji_draws.push((c.text.clone(), text_rc, text_col));
                            } else {
                                let cand_font = ctx.fonts.pick_word_font(mem_dc, &c.text);
                                draw_text_aligned(
                                    mem_dc,
                                    &c.text,
                                    text_rc,
                                    text_col,
                                    cand_font,
                                    DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                );
                            }
                            if comment_w > 0 {
                                if let Some(tag) = &c.comment {
                                    let c_left = text_x + tw + dp(6, dpi);
                                    let c_right = item_rc.right - dp(8, dpi);
                                    if c_right > c_left + dp(16, dpi) {
                                        draw_text_aligned(
                                            mem_dc,
                                            tag,
                                            RECT {
                                                left: c_left,
                                                top: pill_top + dp(1, dpi),
                                                right: c_right,
                                                bottom: pill_top + pill_h,
                                            },
                                            if is_hi { theme.selected_num } else { theme.text_faint },
                                            ctx.fonts.band_label,
                                            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                        );
                                    }
                                }
                            }
                            disp.hit_boxes.push(HitBox {
                                rect: item_rc,
                                target: HitTarget::Candidate {
                                    cand_index: cand_idx,
                                    word: c.text.clone(),
                                    clean_pinyin: candidate_clean_pinyin(&clean_py, c),
                                },
                            });
                        }

                        // 底部极简栏：左侧可点翻页 [‹ 1 / 2 ›] + 右侧竖分隔线 + [› 向右展开] [⋯ 功能]
                        let foot_top = h - footer_h;
                        gdip_draw_line(
                            g,
                            dp(8, dpi) as f32,
                            foot_top as f32,
                            (w - dp(8, dpi)) as f32,
                            foot_top as f32,
                            theme.hairline,
                            1.0,
                        );
                        let v_btn_sz = dp(24, dpi);
                        let v_btn_top = foot_top + (footer_h - v_btn_sz) / 2;
                        let v_btn_r = dpf(6.0, dpi);

                        // 左侧翻页按钮 ‹ 1/2 ›
                        let prev_rc = RECT {
                            left: dp(6, dpi),
                            top: v_btn_top,
                            right: dp(6, dpi) + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let prev_slot = disp.hit_boxes.len();
                        let can_prev = cur_page > 0;
                        if can_prev && hover_idx == Some(prev_slot) {
                            gdip_fill_rrect(g, prev_rc.left as f32, prev_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_chevron_left_icon(
                            g,
                            prev_rc,
                            if !can_prev {
                                argb_with_alpha(theme.text_dim_argb, 95)
                            } else if hover_idx == Some(prev_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        if can_prev {
                            disp.hit_boxes.push(HitBox { rect: prev_rc, target: HitTarget::ActionPagePrev });
                        }

                        let page_txt = format!("{} / {}", cur_page + 1, total_pages);
                        let page_rc = RECT {
                            left: prev_rc.right + dp(1, dpi),
                            top: foot_top,
                            right: prev_rc.right + dp(38, dpi),
                            bottom: h,
                        };
                        draw_text_aligned(
                            mem_dc,
                            &page_txt,
                            page_rc,
                            theme.text_faint,
                            ctx.fonts.band_label,
                            DT_CENTER | DT_VCENTER,
                        );

                        let next_rc = RECT {
                            left: page_rc.right + dp(1, dpi),
                            top: v_btn_top,
                            right: page_rc.right + dp(1, dpi) + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let next_slot = disp.hit_boxes.len();
                        let can_next = cur_page + 1 < total_pages;
                        if can_next && hover_idx == Some(next_slot) {
                            gdip_fill_rrect(g, next_rc.left as f32, next_rc.top as f32, v_btn_sz as f32, v_btn_sz as f32, v_btn_r, theme.hover_bg);
                        }
                        draw_chevron_right_icon(
                            g,
                            next_rc,
                            if !can_next {
                                argb_with_alpha(theme.text_dim_argb, 95)
                            } else if hover_idx == Some(next_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        if can_next {
                            disp.hit_boxes.push(HitBox { rect: next_rc, target: HitTarget::ActionPageNext });
                        }

                        // 右侧：竖分隔线 + [› 向右展开] + [⋯ 工具]
                        let v_more_x = w - dp(8, dpi) - v_btn_sz;
                        let v_div_x = (v_more_x - dp(5, dpi)) as f32;
                        let v_expand_x = v_more_x - dp(11, dpi) - v_btn_sz;
                        gdip_draw_line(
                            g,
                            v_div_x,
                            (foot_top + dp(7, dpi)) as f32,
                            v_div_x,
                            (h - dp(7, dpi)) as f32,
                            theme.hairline,
                            1.0,
                        );

                        let expand_rc = RECT {
                            left: v_expand_x,
                            top: v_btn_top,
                            right: v_expand_x + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let expand_slot = disp.hit_boxes.len();
                        if hover_idx == Some(expand_slot) {
                            gdip_fill_rrect(
                                g,
                                expand_rc.left as f32,
                                expand_rc.top as f32,
                                v_btn_sz as f32,
                                v_btn_sz as f32,
                                v_btn_r,
                                theme.hover_bg,
                            );
                        }
                        draw_chevron_right_icon(
                            g,
                            expand_rc,
                            if hover_idx == Some(expand_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        disp.hit_boxes.push(HitBox {
                            rect: expand_rc,
                            target: HitTarget::ActionToggleExpand,
                        });

                        let more_rc = RECT {
                            left: v_more_x,
                            top: v_btn_top,
                            right: v_more_x + v_btn_sz,
                            bottom: v_btn_top + v_btn_sz,
                        };
                        let more_slot = disp.hit_boxes.len();
                        if hover_idx == Some(more_slot) {
                            gdip_fill_rrect(
                                g,
                                more_rc.left as f32,
                                more_rc.top as f32,
                                v_btn_sz as f32,
                                v_btn_sz as f32,
                                v_btn_r,
                                theme.hover_bg,
                            );
                        }
                        draw_more_dots_icon(
                            g,
                            more_rc,
                            if hover_idx == Some(more_slot) {
                                theme.brand_strong
                            } else {
                                theme.text_dim_argb
                            },
                            dpi,
                        );
                        disp.hit_boxes.push(HitBox {
                            rect: more_rc,
                            target: HitTarget::ActionOpenTools,
                        });
                    } else {
                    let mut x = pad_h;
                    let max_horiz_chip_w = (chips_right_limit - pad_h).max(dp(160, dpi));
                    // 与 measure_window_size 对齐：后续候选同样用满整条可用宽度，预算内完整显示邮箱/网址等长候选
                    let secondary_horiz_chip_cap = max_horiz_chip_w;
                    let mut horiz_items: Vec<(usize, usize, RECT, i32, i32)> =
                        Vec::with_capacity(page_end - page_start);
                    let mut hi_pill_rc: Option<RECT> = None;
                    for (local_i, cand_idx) in (page_start..page_end).enumerate() {
                        let c = &snap.candidates[cand_idx];
                        let chip_cap = if local_i == 0 {
                            max_horiz_chip_w
                        } else {
                            secondary_horiz_chip_cap
                        };
                        let (mut item_w, tw, comment_w) =
                            measure_chip_width(mem_dc, &ctx.fonts, c, true, chip_cap, dpi);

                        if x + item_w > chips_right_limit {
                            if local_i > 0 {
                                break;
                            }
                            item_w = (chips_right_limit - x).max(dp(60, dpi));
                        }

                        let item_rc = RECT {
                            left: x,
                            top: chip_top,
                            right: x + item_w,
                            bottom: chip_top + chip_h,
                        };
                        if cand_idx == sel_idx {
                            hi_pill_rc = Some(item_rc);
                        }
                        horiz_items.push((local_i, cand_idx, item_rc, tw, comment_w));
                        x += item_w + chip_gap;
                    }
                    disp.compact_visible_count = horiz_items.len().max(1);

                    // 先绘悬停背景，再绘丝滑滑行的选中胶囊
                    let base_hit_slot = disp.hit_boxes.len();
                    for (idx_in_page, &(_, cand_idx, item_rc, _, _)) in horiz_items.iter().enumerate() {
                        if cand_idx != sel_idx && hover_idx == Some(base_hit_slot + idx_in_page) {
                            gdip_fill_rrect(
                                g,
                                item_rc.left as f32,
                                item_rc.top as f32,
                                (item_rc.right - item_rc.left) as f32,
                                chip_h as f32,
                                chip_r,
                                theme.hover_bg,
                            );
                        }
                    }
                    if let Some(hrc) = hi_pill_rc {
                        let (px, py, pw, ph) = ctx.anim.sync_pill(hrc, false, cur_page, motion);
                        gdip_fill_selected_pill(g, px, py, pw, ph, chip_r, &theme);
                    }

                    for &(local_i, cand_idx, item_rc, tw, comment_w) in &horiz_items {
                        let c = &snap.candidates[cand_idx];
                        let ix = item_rc.left;
                        let is_hi = cand_idx == sel_idx;

                        let num_str = format!("{}", local_i + 1);
                        draw_text_aligned(
                            mem_dc,
                            &num_str,
                            RECT {
                                left: ix + chip_pad_l,
                                top: chip_top + dp(1, dpi),
                                right: ix + chip_pad_l + chip_num_w,
                                bottom: chip_top + chip_h,
                            },
                            if is_hi { theme.selected_num } else { theme.text_faint },
                            ctx.fonts.num,
                            DT_LEFT | DT_VCENTER,
                        );

                        let action_icon = tj_filter::vmode::parse_action_tag(c.comment.as_deref());
                        let text_col = if is_hi { theme.selected_text } else { theme.text };
                        let mut text_x = ix + chip_pad_l + chip_num_w + chip_num_gap;
                        if let Some(act) = action_icon {
                            draw_action_chip_icon(
                                g,
                                (text_x + dp(7, dpi)) as f32,
                                (chip_top + chip_h / 2) as f32,
                                act,
                                colorref_to_argb(text_col),
                                dpi,
                            );
                            text_x += dp(18, dpi);
                        }
                        let text_rc = RECT {
                            left: text_x,
                            top: chip_top,
                            right: (text_x + tw + dp(2, dpi)).min(item_rc.right - dp(6, dpi)),
                            bottom: chip_top + chip_h,
                        };
                        if contains_color_emoji(&c.text) {
                            emoji_draws.push((c.text.clone(), text_rc, text_col));
                        } else {
                            let cand_font = ctx.fonts.pick_word_font(mem_dc, &c.text);
                            draw_text_aligned(
                                mem_dc,
                                &c.text,
                                text_rc,
                                text_col,
                                cand_font,
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                        }

                        if comment_w > 0 {
                            if let Some(tag) = &c.comment {
                                let c_left = text_x + tw + dp(5, dpi);
                                let c_right =
                                    (text_x + tw + comment_w + dp(2, dpi)).min(item_rc.right - dp(5, dpi));
                                if c_right > c_left + dp(12, dpi) {
                                    draw_text_aligned(
                                        mem_dc,
                                        tag,
                                        RECT {
                                            left: c_left,
                                            top: chip_top + dp(1, dpi),
                                            right: c_right,
                                            bottom: chip_top + chip_h,
                                        },
                                        if is_hi { theme.selected_num } else { theme.text_faint },
                                        ctx.fonts.band_label,
                                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                                    );
                                }
                            }
                        }

                        disp.hit_boxes.push(HitBox {
                            rect: item_rc,
                            target: HitTarget::Candidate {
                                cand_index: cand_idx,
                                word: c.text.clone(),
                                clean_pinyin: candidate_clean_pinyin(&clean_py, c),
                            },
                        });
                    }

                    // 右侧按钮严格按图一排列：[极简页码(仅翻页后)] + [∨ 下拉展开] + 竖分隔线 + [⋯ 功能面板]
                    let more_x = w - pad_h - btn_sz;
                    let div_x = (more_x - div_pad_r) as f32;
                    let expand_x = more_x - div_pad_r - 1 - div_pad_l - btn_sz;
                    if pager_badge_w > 0 {
                        let page_txt = format!("{}/{}", cur_page + 1, total_pages);
                        draw_text_aligned(
                            mem_dc,
                            &page_txt,
                            RECT {
                                left: expand_x - pager_badge_w,
                                top: py_h + dp(1, dpi),
                                right: expand_x - dp(2, dpi),
                                bottom: py_h + bar_h,
                            },
                            theme.text_faint,
                            ctx.fonts.band_label,
                            DT_CENTER | DT_VCENTER,
                        );
                    }
                    let div_top = (py_h + (bar_h - dp(19, dpi)) / 2) as f32;
                    let div_bot = div_top + dpf(19.0, dpi);
                    gdip_draw_line(g, div_x, div_top, div_x, div_bot, theme.hairline, 1.0);

                    let btn_top = py_h + (bar_h - btn_sz) / 2;
                    let btn_r = dpf(6.0, dpi);

                    // 按钮 1：∨ 下拉展开（位于竖分隔线左侧，与微信输入法图一一致）
                    let expand_rc = RECT {
                        left: expand_x,
                        top: btn_top,
                        right: expand_x + btn_sz,
                        bottom: btn_top + btn_sz,
                    };
                    let expand_slot = disp.hit_boxes.len();
                    if hover_idx == Some(expand_slot) {
                        gdip_fill_rrect(
                            g,
                            expand_rc.left as f32,
                            expand_rc.top as f32,
                            btn_sz as f32,
                            btn_sz as f32,
                            btn_r,
                            theme.hover_bg,
                        );
                    }
                    draw_chevron_down_icon(
                        g,
                        expand_rc,
                        if hover_idx == Some(expand_slot) {
                            theme.brand_strong
                        } else {
                            theme.text_dim_argb
                        },
                        dpi,
                    );
                    disp.hit_boxes.push(HitBox {
                        rect: expand_rc,
                        target: HitTarget::ActionToggleExpand,
                    });

                    // 按钮 2：⋯ 打开 2×4 功能面板（位于竖分隔线右侧）
                    let more_rc = RECT {
                        left: more_x,
                        top: btn_top,
                        right: more_x + btn_sz,
                        bottom: btn_top + btn_sz,
                    };
                    let more_slot = disp.hit_boxes.len();
                    if hover_idx == Some(more_slot) {
                        gdip_fill_rrect(
                            g,
                            more_rc.left as f32,
                            more_rc.top as f32,
                            btn_sz as f32,
                            btn_sz as f32,
                            btn_r,
                            theme.hover_bg,
                        );
                    }
                    draw_more_dots_icon(
                        g,
                        more_rc,
                        if hover_idx == Some(more_slot) {
                            theme.brand_strong
                        } else {
                            theme.text_dim_argb
                        },
                        dpi,
                    );
                    disp.hit_boxes.push(HitBox {
                        rect: more_rc,
                        target: HitTarget::ActionOpenTools,
                    });
                    }
                }
            }
        }
    } else if let Some(hint) = disp.personal_hint.clone() {
        let hovered = hover_idx == Some(0);
        let bg = if hovered { theme.hover_bg } else { theme.toast_bg };
        gdip_fill_rrect(g, 0.0, 0.0, w as f32, h as f32, 0.0, bg);

        let pad_x = dp(10, dpi);
        let badge_h = dp(22, dpi);
        let badge_y = (h - badge_h) / 2;
        let label_tw = measure_text_px(mem_dc, ctx.fonts.band_label, &hint.label);
        let label_w = label_tw + dp(12, dpi);
        gdip_fill_rrect(
            g,
            pad_x as f32,
            badge_y as f32,
            label_w as f32,
            badge_h as f32,
            dp(6, dpi) as f32,
            theme.selected_bg,
        );
        let label_rc = RECT {
            left: pad_x,
            top: badge_y,
            right: pad_x + label_w,
            bottom: badge_y + badge_h,
        };
        draw_text_aligned(
            mem_dc,
            &hint.label,
            label_rc,
            theme.selected_text,
            ctx.fonts.band_label,
            DT_CENTER | DT_VCENTER,
        );

        let tab_label = "Tab 补全";
        let tab_tw = measure_text_px(mem_dc, ctx.fonts.band_label, tab_label);
        let tab_w = tab_tw + dp(12, dpi);
        let tab_x = (w - pad_x - tab_w).max(pad_x + label_w + dp(12, dpi));
        gdip_fill_rrect(
            g,
            tab_x as f32,
            badge_y as f32,
            tab_w as f32,
            badge_h as f32,
            dp(6, dpi) as f32,
            theme.cell_bg,
        );
        let tab_rc = RECT {
            left: tab_x,
            top: badge_y,
            right: tab_x + tab_w,
            bottom: badge_y + badge_h,
        };
        draw_text_aligned(
            mem_dc,
            tab_label,
            tab_rc,
            theme.text_dim,
            ctx.fonts.band_label,
            DT_CENTER | DT_VCENTER,
        );

        let val_left = pad_x + label_w + dp(8, dpi);
        let val_right = (tab_x - dp(8, dpi)).max(val_left + dp(20, dpi));
        let prefix_w = measure_text_px(mem_dc, ctx.fonts.pinyin, &hint.typed_prefix)
            .min(val_right - val_left);
        if prefix_w > 0 {
            let pref_rc = RECT {
                left: val_left,
                top: 0,
                right: (val_left + prefix_w).min(val_right),
                bottom: h,
            };
            draw_text_aligned(
                mem_dc,
                &hint.typed_prefix,
                pref_rc,
                theme.text_dim,
                ctx.fonts.pinyin,
                DT_LEFT | DT_VCENTER,
            );
        }
        let suf_left = (val_left + prefix_w).min(val_right);
        if suf_left < val_right {
            let suf_rc = RECT {
                left: suf_left,
                top: 0,
                right: val_right,
                bottom: h,
            };
            draw_text_aligned(
                mem_dc,
                &hint.suffix,
                suf_rc,
                theme.text,
                ctx.fonts.pinyin,
                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
            );
        }

        disp.hit_boxes.push(HitBox {
            rect: rc,
            target: HitTarget::ActionAcceptPersonalHint,
        });
    } else if let Some(toast) = disp.mode_toast.clone() {
        let (label, solid_brand, use_small_font): (String, bool, bool) = match toast {
            ModeToastKind::CapsLockOn => ("大写 A".to_string(), true, false),
            ModeToastKind::Chinese => ("中".to_string(), true, false),
            ModeToastKind::English => ("英".to_string(), false, false),
            ModeToastKind::DeferredHint(msg) => (msg, false, true),
        };
        let fill = if solid_brand {
            solid_opaque_surface = true;
            theme.brand
        } else {
            theme.toast_bg
        };
        let mut tb: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(fill, &mut tb);
        let p = gdip_make_rrect_path(0.0, 0.0, w as f32, h as f32, 0.0);
        GdipFillPath(g, tb as *mut GpBrush, p);
        GdipDeleteBrush(tb as *mut GpBrush);
        GdipDeletePath(p);
        draw_text_aligned(
            mem_dc,
            &label,
            rc,
            if solid_brand {
                theme.selected_text
            } else {
                theme.text
            },
            if use_small_font {
                ctx.fonts.band_label
            } else {
                ctx.fonts.toast
            },
            DT_CENTER | DT_VCENTER,
        );
    }
    {
        let mut g = ctx.core.display.lock().unwrap();
        if g.active_session_id == disp.active_session_id
            && g.page_size == disp.page_size
            && g.view == disp.view
            && g.snapshot.as_ref().map(|s| &s.raw_active_input) == disp.snapshot.as_ref().map(|s| &s.raw_active_input)
        {
            g.hit_boxes = disp.hit_boxes;
            g.compact_visible_count = disp.compact_visible_count;
        }
    }

    // 纯色内缘细描边（跟随当前主题色，无黑边）
    if !solid_opaque_surface && w > 8 && h > 8 {
        let rim_col = colorref_to_argb(theme.dwm_border);
        let mut rim_pen: *mut GpPen = null_mut();
        GdipCreatePen1(rim_col, 1.0, UnitPixel, &mut rim_pen);
        let rim_path = gdip_make_rrect_path(0.5, 0.5, (w - 1) as f32, (h - 1) as f32, dpf(7.5, dpi));
        GdipDrawPath(g, rim_pen, rim_path);
        GdipDeletePen(rim_pen);
        GdipDeletePath(rim_path);
    }

    GdipDeleteGraphics(g);
    GdiFlush();
    if !dib_bits.is_null() {
        finish_opaque_frame(
            dib_bits as *mut u32,
            w,
            h,
            (!solid_opaque_surface && PopupAnimState::enabled(motion))
                .then_some((theme.surface, ctx.anim.reveal_t)),
        );
    }
    ctx.ensure_anim_timer(hwnd, motion);
    if !emoji_draws.is_empty() {
        if ctx.emoji_renderer.is_none() {
            ctx.emoji_renderer = ColorEmojiRenderer::create(dpi);
        }
        if let Some(ref mut er) = ctx.emoji_renderer {
            er.draw_batch(mem_dc, rc, dpi, &emoji_draws);
        } else {
            for (text, trc, col) in &emoji_draws {
                draw_text_aligned(mem_dc, text, *trc, *col, ctx.fonts.word, DT_LEFT | DT_VCENTER);
            }
        }
    }
    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    EndPaint(hwnd, &ps);
}

/// 精准计算单个候选对应的干净拼音片段（避免长句里右键置顶/屏蔽某个前缀短词时错误绑定到整串拼音）
pub(crate) fn candidate_clean_pinyin(full_clean_py: &str, cand: &tj_core::Candidate) -> String {
    let start = cand.start as usize;
    let end = cand.end as usize;
    if start < end && end <= full_clean_py.len() && full_clean_py.is_char_boundary(start) && full_clean_py.is_char_boundary(end) {
        full_clean_py[start..end].to_string()
    } else {
        full_clean_py.to_string()
    }
}

pub(crate) unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowCtx;
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                let has_hover = ctx.core.display.lock().unwrap().hover_idx.is_some();
                SetCursor(LoadCursorW(
                    null_mut(),
                    if has_hover { IDC_HAND } else { IDC_ARROW },
                ));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_APP_REFRESH => {
            if !ptr.is_null() {
                reposition_and_show(hwnd, &mut *ptr);
            }
            0
        }
        WM_APP_SHUTDOWN => {
            PostQuitMessage(0);
            0
        }
        WM_APP_SYNC_HOTKEYS => {
            if lparam != 0 {
                let req = &mut *(lparam as *mut HotkeySyncRequest);
                req.result = sync_global_hotkeys_on_ui_thread(hwnd, &req.panel_spec, &req.clip_spec);
            }
            0
        }
        voice::hook::WM_APP_VOICE_DOWN => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_key_down(&(*ptr).core);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_UP => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_key_up(&(*ptr).core, false);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_AUTO_STOP => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_auto_stop(&(*ptr).core, wparam);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_CANCEL => {
            if let Some(vc) = VOICE_CTRL.get() {
                vc.on_cancel();
            }
            0
        }
        voice::hook::WM_APP_VOICE_CONFLICT => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_conflict(&(*ptr).core);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_TRANSLATE => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_translate_combo(&(*ptr).core);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_LOOKUP => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_lookup_combo(&(*ptr).core);
                }
            }
            0
        }
        voice::hook::WM_APP_VOICE_REPASTE => {
            if !ptr.is_null() {
                if let Some(vc) = VOICE_CTRL.get() {
                    vc.on_repaste_combo(&(*ptr).core);
                }
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_ANIM_ID && !ptr.is_null() {
                let ctx = &mut *ptr;
                let motion = ctx.core.snapshot_prefs().candidate_motion;
                if ctx.anim.step(&motion) {
                    InvalidateRect(hwnd, null(), 0);
                }
                ctx.ensure_anim_timer(hwnd, &motion);
            } else if wparam == TIMER_MODE_TOAST_ID && !ptr.is_null() {
                KillTimer(hwnd, TIMER_MODE_TOAST_ID);
                let ctx = &mut *ptr;
                let mut d = ctx.core.display.lock().unwrap();
                d.mode_toast = None;
                let still_visible = d.visible || d.personal_hint.is_some();
                drop(d);
                if !still_visible {
                    ShowWindow(hwnd, SW_HIDE);
                }
            } else if wparam == TIMER_PERSONAL_HINT_ID && !ptr.is_null() {
                KillTimer(hwnd, TIMER_PERSONAL_HINT_ID);
                let ctx = &mut *ptr;
                let mut d = ctx.core.display.lock().unwrap();
                d.personal_hint = None;
                let still_visible = d.visible || d.mode_toast.is_some();
                drop(d);
                if !still_visible {
                    ShowWindow(hwnd, SW_HIDE);
                }
            } else if wparam == TIMER_FG_TRACK_ID && !ptr.is_null() {
                let ctx = &*ptr;
                if let Ok(mut tr) = ctx.core.fg_tracker.lock() {
                    tr.poll_foreground();
                }
                ctx.core.sync_toolbar_ui();
            }
            0
        }
        WM_PAINT => {
            if !ptr.is_null() {
                paint_popup(hwnd, &mut *ptr);
            }
            0
        }
        WM_MOUSEWHEEL => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                ctx.core.on_ui_wheel(delta);
            }
            0
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                if !ctx.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    ctx.tracking_mouse = true;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let changed = {
                    let mut disp = ctx.core.display.lock().unwrap();
                    let found = disp.hit_boxes.iter().position(|h| {
                        x >= h.rect.left
                            && x <= h.rect.right
                            && y >= h.rect.top
                            && y <= h.rect.bottom
                    });
                    if disp.hover_idx != found {
                        disp.hover_idx = found;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                ctx.tracking_mouse = false;
                let changed = {
                    let mut disp = ctx.core.display.lock().unwrap();
                    if disp.hover_idx.is_some() {
                        disp.hover_idx = None;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let target = {
                    let disp = ctx.core.display.lock().unwrap();
                    disp.hit_boxes
                        .iter()
                        .find(|h| {
                            x >= h.rect.left
                                && x <= h.rect.right
                                && y >= h.rect.top
                                && y <= h.rect.bottom
                        })
                        .map(|h| h.target.clone())
                };
                if let Some(t) = target {
                    ctx.core.on_ui_click_target(t);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let hit_info = {
                    let disp = ctx.core.display.lock().unwrap();
                    disp.hit_boxes
                        .iter()
                        .find(|h| {
                            x >= h.rect.left
                                && x <= h.rect.right
                                && y >= h.rect.top
                                && y <= h.rect.bottom
                        })
                        .and_then(|h| match &h.target {
                            HitTarget::Candidate {
                                cand_index,
                                word,
                                clean_pinyin,
                            } => {
                                let is_action = disp
                                    .snapshot
                                    .as_ref()
                                    .and_then(|s| s.candidates.get(*cand_index))
                                    .and_then(|c| c.comment.as_deref())
                                    .is_some_and(|cm| cm.starts_with("\x01ACTION:"));
                                if is_action || word.is_empty() || clean_pinyin.is_empty() {
                                    None
                                } else {
                                    Some((word.clone(), clean_pinyin.clone()))
                                }
                            }
                            _ => None,
                        })
                };
                if let Some((word, clean_pinyin)) = hit_info {
                    let mut pt: POINT = std::mem::zeroed();
                    GetCursorPos(&mut pt);
                    let (is_pinned, is_user_word) = {
                        let udb = ctx.core.userdb.read().unwrap();
                        (
                            udb.pin_slot(&clean_pinyin, &word).is_some(),
                            udb.has_user_word(&word),
                        )
                    };
                    let prefs = ctx.core.snapshot_prefs();
                    let light = resolve_light_theme(&prefs.theme_mode);
                    let accent = prefs.accent_theme;

                    let mut entries = Vec::with_capacity(4);
                    if is_pinned {
                        entries.push(popup_menu::MenuEntry::Item {
                            id: MENU_UNPIN_TOP,
                            label: "取消固定首位".to_string(),
                            shortcut: String::new(),
                            icon: popup_menu::MenuIcon::Unpin,
                            danger: false,
                            checked: true,
                            toggle: None,
                        });
                    } else {
                        entries.push(popup_menu::MenuEntry::Item {
                            id: MENU_PIN_TOP,
                            label: "固定到首位".to_string(),
                            shortcut: String::new(),
                            icon: popup_menu::MenuIcon::Pin,
                            danger: false,
                            checked: false,
                            toggle: None,
                        });
                    }
                    if is_user_word {
                        entries.push(popup_menu::MenuEntry::Item {
                            id: MENU_FORGET_USER_WORD,
                            label: "忘记此学习词".to_string(),
                            shortcut: String::new(),
                            icon: popup_menu::MenuIcon::Forget,
                            danger: false,
                            checked: false,
                            toggle: None,
                        });
                    }
                    entries.push(popup_menu::MenuEntry::Separator);
                    entries.push(popup_menu::MenuEntry::Item {
                        id: MENU_BLOCK_WORD,
                        label: "屏蔽该词".to_string(),
                        shortcut: String::new(),
                        icon: popup_menu::MenuIcon::Block,
                        danger: true,
                        checked: false,
                        toggle: None,
                    });

                    let core_cb = Arc::clone(&ctx.core);
                    popup_menu::show_popup_menu(popup_menu::MenuRequest {
                        x: pt.x,
                        y: pt.y,
                        prefer_above: false,
                        accent,
                        light,
                        entries,
                        on_pick: Arc::new(move |cmd| {
                            core_cb.on_ui_candidate_action(&clean_pinyin, &word, cmd);
                        }),
                    });
                }
            }
            0
        }
        WM_HOTKEY => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                match wparam as i32 {
                    HOTKEY_INPUT_PANEL_ID => {
                        settings_ui::toggle_input_panel(Arc::clone(&ctx.core), None);
                    }
                    HOTKEY_CLIPBOARD_PANEL_ID => {
                        settings_ui::toggle_clipboard_panel(Arc::clone(&ctx.core), None);
                    }
                    _ => {}
                }
            }
            0
        }
        WM_CLIPBOARDUPDATE => {
            if !ptr.is_null() {
                let ctx = &*ptr;
                if !ctx.core.clipboard_capture_enabled() {
                    return 0;
                }
                if let Some(tx) = ctx.core.clip_tx.get() {
                    let _ = tx.try_send(());
                } else {
                    ctx.core.capture_clipboard();
                }
            }
            0
        }
        WM_QUERYENDSESSION => {
            // Windows 关机/注销前抢先静默落盘个人词库与设置，绝不丢新学词、不阻断关机
            if !ptr.is_null() {
                let ctx = &*ptr;
                let _ = ctx.core.userdb.read().unwrap().save();
                ctx.core.persist_prefs();
            }
            1
        }
        WM_ENDSESSION => {
            if wparam != 0 && !ptr.is_null() {
                let ctx = &*ptr;
                let _ = ctx.core.userdb.read().unwrap().save();
                ctx.core.persist_prefs();
                PostQuitMessage(0);
            }
            0
        }
        WM_DPICHANGED => {
            if !ptr.is_null() {
                let new_dpi = ((wparam as usize) & 0xFFFF) as u32;
                if new_dpi >= 96 {
                    (*ptr).active_dpi = new_dpi;
                    (*ptr).ensure_dpi(hwnd);
                    reposition_and_show(hwnd, &mut *ptr);
                }
            }
            0
        }
        WM_DESTROY => {
            let _ = UnregisterHotKey(hwnd, HOTKEY_INPUT_PANEL_ID);
            let _ = UnregisterHotKey(hwnd, HOTKEY_CLIPBOARD_PANEL_ID);
            settings_ui::shutdown_input_panel();
            settings_ui::shutdown_clipboard_panel();
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                ctx.destroy_backbuffer();
                let _ = ctx.core.userdb.read().unwrap().save();
                ctx.core.typing_stats.flush();
            }
            RemoveClipboardFormatListener(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

