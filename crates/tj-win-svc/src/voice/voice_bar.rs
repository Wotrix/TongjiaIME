use super::*;

/// 桐家语音灵动浮岛（精简小巧版，参考 Typeless 克制比例）各状态逻辑尺寸（dp）
pub(super) const IDLE_W_DP: f32 = 50.0;
pub(super) const IDLE_H_DP: f32 = 20.0;
pub(super) const IDLE_HOVER_W_DP: f32 = 68.0;
pub(super) const IDLE_HOVER_H_DP: f32 = 25.0;
/// 长按录音态：极简纯粹居中声波胶囊，无任何左右按钮、无外圈涟漪
pub(super) const HOLD_W_DP: f32 = 96.0;
pub(super) const HOLD_H_DP: f32 = 34.0;
/// 点按口述免提态：同高 34dp，左 × + 居中同款声波 + 右 ✓
pub(super) const TAP_W_DP: f32 = 146.0;
pub(super) const TAP_H_DP: f32 = 34.0;
pub(super) const REC_THINK_W_DP: f32 = 78.0;
pub(super) const REC_THINK_H_DP: f32 = 32.0;

/// 柔和接触影外延安全边距（dp）
pub(super) const PAD_X_DP: f32 = 14.0;
pub(super) const PAD_TOP_DP: f32 = 10.0;
pub(super) const PAD_BOTTOM_DP: f32 = 14.0;

#[derive(Clone, Copy)]
pub(super) enum VoiceBarMode<'a> {
    Idle {
        hovered: bool,
        pressed: bool,
    },
    Listening {
        hold_mode: bool,
        controls_alpha: f32,
        badge: Option<&'a str>,
        badge_clickable: bool,
    },
    Recognizing {
        badge: Option<&'a str>,
    },
}

/// 计算主胶囊目标逻辑尺寸（dp）
pub(super) unsafe fn target_pill_dp(mode: VoiceBarMode<'_>, dpi: u32) -> (f32, f32) {
    match mode {
        VoiceBarMode::Idle { hovered, pressed } => {
            let (w, h) = if hovered {
                (IDLE_HOVER_W_DP, IDLE_HOVER_H_DP)
            } else {
                (IDLE_W_DP, IDLE_H_DP)
            };
            if pressed {
                (w - 2.0, h - 1.2)
            } else {
                (w, h)
            }
        }
        VoiceBarMode::Listening { hold_mode, .. } => {
            if hold_mode {
                (HOLD_W_DP, HOLD_H_DP)
            } else {
                (TAP_W_DP, TAP_H_DP)
            }
        }
        VoiceBarMode::Recognizing { badge } => {
            if let Some(label) = badge.filter(|s| !s.trim().is_empty()) {
                let text_px =
                    measure_text_px(label, dpf(11.5, dpi), DWRITE_FONT_WEIGHT_MEDIUM) as f32;
                let text_dp = text_px * 96.0 / (dpi.max(96) as f32);
                ((text_dp + 44.0).clamp(92.0, 196.0), REC_THINK_H_DP)
            } else {
                (REC_THINK_W_DP, REC_THINK_H_DP)
            }
        }
    }
}

/// 计算整体 Layered Window 像素尺寸（上方紧凑气泡向上延展，底部主胶囊绝对稳固）
pub(super) unsafe fn measure_window(
    pill_w_dp: f32,
    pill_h_dp: f32,
    mode: VoiceBarMode<'_>,
    preview: &str,
    dpi: u32,
) -> (i32, i32) {
    let d = |v: f32| dpf(v, dpi);
    let mut content_w = d(pill_w_dp);
    let mut extra_top = 0.0f32;

    if let VoiceBarMode::Listening {
        badge: Some(label), ..
    } = mode
    {
        if !label.trim().is_empty() {
            let bw =
                measure_text_px(label, d(11.0), DWRITE_FONT_WEIGHT_MEDIUM) as f32 + d(20.0);
            content_w = content_w.max(bw.clamp(d(76.0), d(220.0)));
            extra_top += d(28.0);
        }
    }

    if !preview.trim().is_empty()
        && matches!(
            mode,
            VoiceBarMode::Listening { .. } | VoiceBarMode::Recognizing { .. }
        )
    {
        let pw = measure_text_px(preview.trim(), d(11.5), DWRITE_FONT_WEIGHT_NORMAL) as f32
            + d(28.0);
        content_w = content_w.max(pw.clamp(d(106.0), d(310.0)));
        extra_top += d(34.0);
    }

    let win_w = (content_w + d(PAD_X_DP * 2.0)).ceil() as i32;
    let win_h = (d(pill_h_dp) + extra_top + d(PAD_TOP_DP + PAD_BOTTOM_DP)).ceil() as i32;
    (win_w.max(dp(36, dpi)), win_h.max(dp(30, dpi)))
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn paint_voice_bar(
    dc: HDC,
    bits: *mut u8,
    w: i32,
    h: i32,
    dpi: u32,
    accent: u8,
    pill_w_dp: f32,
    pill_h_dp: f32,
    mode: VoiceBarMode<'_>,
    preview_text: &str,
    bars: &[f32; BAR_COUNT],
    _voice_amp: f32,
    _wave_phase: f32,
    tick: u32,
    hover: Option<BtnId>,
) -> Vec<(BtnId, RECT)> {
    let theme = Theme::for_accent(accent, true);
    let brand_rgb = argb_rgb(theme.brand);
    let strong_rgb = argb_rgb(theme.brand_strong);
    let soft_rgb = mix_rgb(brand_rgb, (255, 255, 255), 0.34);
    let hairline_rgb = argb_rgb(theme.hairline);
    let hover_rgb = argb_rgb(theme.hover_bg);

    let d = |v: f32| dpf(v, dpi);
    let mk_rect = |left: f32, top: f32, right: f32, bottom: f32| RECT {
        left: left.round() as i32,
        top: top.round() as i32,
        right: right.round() as i32,
        bottom: bottom.round() as i32,
    };

    let mut buttons = Vec::with_capacity(4);
    if bits.is_null() || w <= 0 || h <= 0 {
        return buttons;
    }

    let pill_w = d(pill_w_dp).min((w as f32 - d(PAD_X_DP * 2.0)).max(d(32.0)));
    let pill_h = d(pill_h_dp).max(d(16.0));
    let px = (w as f32 - pill_w) * 0.5;
    let py = (h as f32 - d(PAD_BOTTOM_DP) - pill_h).max(d(4.0));
    let radius = pill_h * 0.5;
    let cy = py + pill_h * 0.5;

    let mut text_items: Vec<DWriteItem<'_>> = Vec::with_capacity(3);
    let mut fitted_preview: Option<String> = None;
    let mut preview_box: Option<(f32, f32, f32, f32)> = None;

    with_pargb_graphics(bits, w, h, |g| {
        // 1. 上方模式微浮标与纤薄实时文字气泡（统一缩小收轻，不喧宾夺主）
        let mut stack_bottom = py - d(6.0);
        if let VoiceBarMode::Listening {
            badge: Some(label),
            badge_clickable,
            ..
        } = mode
        {
            if !label.trim().is_empty() {
                let bh = d(21.0);
                let text_w = measure_text_px(label, d(11.0), DWRITE_FONT_WEIGHT_MEDIUM) as f32;
                let bw = (text_w + d(18.0)).clamp(d(72.0), (w as f32 - d(16.0)).max(d(72.0)));
                let bx = (w as f32 - bw) * 0.5;
                let by = (stack_bottom - bh).max(d(4.0));
                let br = bh * 0.5;

                let sh = bh + d(1.4);
                fill_round_rect(
                    g,
                    bx - d(0.8),
                    by + d(1.4),
                    bw + d(1.6),
                    sh,
                    sh * 0.5,
                    argb(12, 18, 16, 36),
                );
                let mist = mix_rgb((255, 255, 255), hover_rgb, 0.30);
                let bg = if badge_clickable && hover == Some(BtnId::Badge) {
                    argb(248, hover_rgb.0, hover_rgb.1, hover_rgb.2)
                } else {
                    argb(244, mist.0, mist.1, mist.2)
                };
                fill_round_rect(g, bx, by, bw, bh, br, bg);
                stroke_round_rect(
                    g,
                    bx + 0.5,
                    by + 0.5,
                    bw - 1.0,
                    bh - 1.0,
                    (bh - 1.0) * 0.5,
                    argb(135, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2),
                    1.0,
                );
                let brc = mk_rect(bx, by, bx + bw, by + bh);
                if badge_clickable {
                    buttons.push((BtnId::Badge, brc));
                }
                text_items.push(DWriteItem {
                    text: label,
                    rc: brc,
                    size_px: d(11.0),
                    weight: DWRITE_FONT_WEIGHT_MEDIUM,
                    color: rgb(62, 58, 82),
                    center: true,
                });
                stack_bottom = by - d(6.0);
            }
        }

        let preview_trimmed = preview_text.trim();
        if !preview_trimmed.is_empty()
            && matches!(
                mode,
                VoiceBarMode::Listening { .. } | VoiceBarMode::Recognizing { .. }
            )
        {
            let is_listening = matches!(mode, VoiceBarMode::Listening { .. });
            let max_inner = ((w as f32 - d(PAD_X_DP * 2.0 + 28.0)).max(d(84.0))) as i32;
            let (fitted, fitted_w) = fit_preview_tail(preview_trimmed, d(11.5), max_inner);
            let bh = d(26.0);
            let left_pad = d(12.0);
            let right_pad = if is_listening { d(14.0) } else { d(12.0) };
            let bw = (fitted_w as f32 + left_pad + right_pad)
                .clamp(d(92.0), (w as f32 - d(PAD_X_DP * 1.2)).max(d(92.0)));
            let bx = (w as f32 - bw) * 0.5;
            let by = (stack_bottom - bh).max(d(4.0));
            let br = bh * 0.5;

            for &(spread, dy, alpha) in &[(2.0f32, 2.0f32, 9u8), (0.8, 1.0, 13)] {
                let e = d(spread);
                let sh = bh + e * 1.05;
                fill_round_rect(
                    g,
                    bx - e,
                    by - e * 0.2 + d(dy),
                    bw + e * 2.0,
                    sh,
                    sh * 0.5,
                    argb(alpha, 18, 16, 36),
                );
            }
            let mist = mix_rgb((255, 255, 255), hover_rgb, 0.28);
            fill_round_rect(g, bx, by, bw, bh, br, argb(246, mist.0, mist.1, mist.2));
            stroke_round_rect(
                g,
                bx + 0.5,
                by + 0.5,
                bw - 1.0,
                bh - 1.0,
                (bh - 1.0) * 0.5,
                argb(132, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2),
                1.0,
            );
            if is_listening {
                let blink = 0.35 + 0.65 * (0.5 + 0.5 * (tick as f32 * 0.22).sin());
                let cur_x = (bx + left_pad + fitted_w as f32 + d(2.0)).min(bx + bw - d(8.0));
                let cur_h = d(11.0);
                fill_round_rect(
                    g,
                    cur_x,
                    by + (bh - cur_h) * 0.5,
                    d(1.5),
                    cur_h,
                    d(0.75),
                    argb(
                        (200.0 * blink).round() as u8,
                        brand_rgb.0,
                        brand_rgb.1,
                        brand_rgb.2,
                    ),
                );
            }
            fitted_preview = Some(fitted);
            preview_box = Some((
                bx + left_pad,
                by,
                (bw - left_pad - right_pad + d(4.0)).max(d(32.0)),
                bh,
            ));
        }

        // 2. 主胶囊柔和暗调接触阴影（无任何外圈涟漪或厚光环，极致干净通透）
        let is_rec = matches!(mode, VoiceBarMode::Listening { .. });
        let is_idle_hover = matches!(mode, VoiceBarMode::Idle { hovered: true, .. });

        let shadow_layers: &[(f32, f32, u8)] = if is_rec {
            &[(3.6, 3.8, 11), (1.8, 2.2, 16), (0.7, 1.0, 20)]
        } else if is_idle_hover {
            &[(2.8, 3.0, 10), (1.4, 1.6, 14), (0.5, 0.8, 18)]
        } else {
            &[(2.2, 2.4, 9), (1.0, 1.3, 13), (0.4, 0.6, 17)]
        };
        for &(spread, dy, alpha) in shadow_layers {
            let e = d(spread);
            let sh = pill_h + e * 1.1;
            fill_round_rect(
                g,
                px - e,
                py - e * 0.25 + d(dy),
                pill_w + e * 2.0,
                sh,
                sh * 0.5,
                argb(alpha, 16, 14, 34),
            );
        }

        // 瓷白本体底面 + 1dp 轻克制描边
        fill_round_rect(g, px, py, pill_w, pill_h, radius, argb(255, 253, 253, 255));
        let border_col = if is_rec {
            argb(145, brand_rgb.0, brand_rgb.1, brand_rgb.2)
        } else if is_idle_hover || matches!(mode, VoiceBarMode::Recognizing { .. }) {
            argb(200, soft_rgb.0, soft_rgb.1, soft_rgb.2)
        } else {
            argb(205, hairline_rgb.0, hairline_rgb.1, hairline_rgb.2)
        };
        stroke_round_rect(
            g,
            px + 0.5,
            py + 0.5,
            pill_w - 1.0,
            pill_h - 1.0,
            (pill_h - 1.0) * 0.5,
            border_col,
            1.0,
        );

        // 3. 按状态绘制内部核心元素
        let body_rect =
            mk_rect(px - d(2.0), py - d(2.0), px + pill_w + d(2.0), py + pill_h + d(2.0));
        match mode {
            VoiceBarMode::Idle { hovered, .. } => {
                let show_5 = hovered || pill_w_dp > 58.0;
                let count = if show_5 { 5 } else { 3 };
                let dot_r = d(if hovered { 1.9 } else { 1.65 });
                let step = d(if hovered { 7.4 } else { 6.6 });
                let start_x = px + pill_w * 0.5 - step * ((count - 1) as f32 * 0.5);
                for i in 0..count {
                    let dist = (i as f32 - (count - 1) as f32 * 0.5).abs();
                    let (rgb_col, alpha) = if dist < 0.1 {
                        (strong_rgb, if hovered { 255 } else { 235 })
                    } else if dist < 1.2 {
                        (brand_rgb, if hovered { 230 } else { 195 })
                    } else {
                        (soft_rgb, 185)
                    };
                    fill_circle(
                        g,
                        start_x + step * i as f32,
                        cy,
                        if dist < 0.1 && hovered { dot_r * 1.12 } else { dot_r },
                        argb(alpha, rgb_col.0, rgb_col.1, rgb_col.2),
                    );
                }
                buttons.push((BtnId::BarBody, body_rect));
            }
            VoiceBarMode::Listening {
                hold_mode,
                controls_alpha,
                ..
            } => {
                // 口述免提态：左右配备小巧 × 与 ✓（按胶囊实际宽度做门控，未撑开到位绝不重叠）；长按态纯居中声波
                let w_gate = if hold_mode {
                    0.0
                } else {
                    ((pill_w_dp - 110.0) / 24.0).clamp(0.0, 1.0)
                };
                if !hold_mode {
                    let ca = controls_alpha.clamp(0.0, 1.0) * w_gate;
                    let side_pad = d(6.0);
                    let btn_r = d(10.5);
                    let cancel_cx = px + side_pad + btn_r;
                    let confirm_cx = px + pill_w - side_pad - btn_r;

                    let cancel_rc = mk_rect(
                        cancel_cx - btn_r - d(3.0),
                        cy - btn_r - d(3.0),
                        cancel_cx + btn_r + d(3.0),
                        cy + btn_r + d(3.0),
                    );
                    let confirm_rc = mk_rect(
                        confirm_cx - btn_r - d(3.0),
                        cy - btn_r - d(3.0),
                        confirm_cx + btn_r + d(3.0),
                        cy + btn_r + d(3.0),
                    );

                    if ca > 0.02 {
                        let c_hover = hover == Some(BtnId::Cancel);
                        if c_hover {
                            fill_circle(
                                g,
                                cancel_cx,
                                cy,
                                btn_r,
                                argb((255.0 * ca).round() as u8, hover_rgb.0, hover_rgb.1, hover_rgb.2),
                            );
                        }
                        let x_rgb = if c_hover { (44, 42, 56) } else { (120, 116, 140) };
                        draw_close_icon(
                            g,
                            cancel_cx,
                            cy,
                            d(3.3),
                            argb((220.0 * ca).round() as u8, x_rgb.0, x_rgb.1, x_rgb.2),
                            d(1.5),
                        );

                        let ok_hover = hover == Some(BtnId::Confirm);
                        let body_hover = hover == Some(BtnId::BarBody);
                        let bg_rgb = if ok_hover {
                            strong_rgb
                        } else if body_hover {
                            mix_rgb(brand_rgb, strong_rgb, 0.30)
                        } else {
                            brand_rgb
                        };
                        let bg_a = (255.0 * ca).round() as u8;
                        let r_draw = (btn_r + if ok_hover { d(0.6) } else { 0.0 })
                            * (0.84 + 0.16 * ca);
                        fill_circle(
                            g,
                            confirm_cx,
                            cy,
                            r_draw,
                            argb(bg_a, bg_rgb.0, bg_rgb.1, bg_rgb.2),
                        );
                        draw_check_icon(
                            g,
                            confirm_cx,
                            cy,
                            d(4.1) * (0.86 + 0.14 * ca),
                            argb(bg_a, 255, 255, 255),
                            d(1.75),
                        );
                    }

                    if w_gate > 0.5 {
                        buttons.push((BtnId::Cancel, cancel_rc));
                        buttons.push((BtnId::Confirm, confirm_rc));
                    }
                    buttons.push((BtnId::BarBody, body_rect));
                }

                // 中央 9 根同款活态微音条：根据当前胶囊真实内宽自适应间距与高度，过渡期绝不溢出边框
                let palette = brand_bar_palette(&theme);
                let side_reserve = d(9.0) + d(24.0) * w_gate;
                let avail_w = (pill_w - side_reserve * 2.0).max(d(16.0));
                let bar_w = d(2.8);
                let max_gap = d(3.9);
                let fit_gap = ((avail_w - bar_w * BAR_COUNT as f32) / (BAR_COUNT - 1) as f32)
                    .clamp(d(1.1), max_gap);
                let total_w = bar_w * BAR_COUNT as f32 + fit_gap * (BAR_COUNT - 1) as f32;
                let start_x = px + (pill_w - total_w) * 0.5;
                let safe_left = px + d(5.0);
                let safe_right = px + pill_w - d(5.0);
                let min_h = d(3.6).min((pill_h - d(6.0)).max(d(2.5)));
                let max_h = d(21.0).min((pill_h - d(7.0)).max(min_h));

                for (i, &val) in bars.iter().enumerate() {
                    let bx = start_x + i as f32 * (bar_w + fit_gap);
                    if bx < safe_left || bx + bar_w > safe_right {
                        continue;
                    }
                    let v = val.clamp(0.0, 1.0);
                    let bh = min_h + (max_h - min_h) * v;
                    let (r, gc, b) = palette[i];
                    fill_round_rect(
                        g,
                        bx,
                        cy - bh * 0.5,
                        bar_w,
                        bh,
                        bar_w * 0.5,
                        argb(246, r, gc, b),
                    );
                }
            }
            VoiceBarMode::Recognizing { badge } => {
                let label = badge.filter(|s| !s.trim().is_empty());
                if let Some(txt) = label {
                    let text_w = measure_text_px(txt, d(11.5), DWRITE_FONT_WEIGHT_MEDIUM) as f32;
                    let group_w = d(22.0) + d(7.0) + text_w;
                    let start_x = px + ((pill_w - group_w) * 0.5).max(d(10.0));
                    for i in 0..3 {
                        let wave = (tick as f32 * 0.28 - i as f32 * 0.95).sin();
                        let alpha = (145.0 + 110.0 * (0.5 + 0.5 * wave)).round() as u8;
                        fill_circle(
                            g,
                            start_x + d(2.4 + i as f32 * 7.0),
                            cy - d(1.8) * wave,
                            d(2.1 + 0.3 * (0.5 + 0.5 * wave)),
                            argb(alpha, strong_rgb.0, strong_rgb.1, strong_rgb.2),
                        );
                    }
                    text_items.push(DWriteItem {
                        text: txt,
                        rc: mk_rect(
                            start_x + d(24.0),
                            py,
                            px + pill_w - d(8.0),
                            py + pill_h,
                        ),
                        size_px: d(11.5),
                        weight: DWRITE_FONT_WEIGHT_MEDIUM,
                        color: theme.text,
                        center: false,
                    });
                } else {
                    let step = d(9.2);
                    let start_x = px + pill_w * 0.5 - step;
                    for i in 0..3 {
                        let wave = (tick as f32 * 0.30 - i as f32 * 0.95).sin();
                        let norm = 0.5 + 0.5 * wave;
                        let alpha = (130.0 + 125.0 * norm).round() as u8;
                        fill_circle(
                            g,
                            start_x + step * i as f32,
                            cy - d(2.2) * wave,
                            d(2.2 + 0.45 * norm),
                            argb(alpha, strong_rgb.0, strong_rgb.1, strong_rgb.2),
                        );
                    }
                }
            }
        }
    });

    if let (Some(ref txt), Some((tx, ty, tw, th))) = (&fitted_preview, preview_box) {
        text_items.push(DWriteItem {
            text: txt.as_str(),
            rc: mk_rect(tx, ty, tx + tw, ty + th),
            size_px: d(11.5),
            weight: DWRITE_FONT_WEIGHT_NORMAL,
            color: rgb(50, 48, 68),
            center: false,
        });
    }

    GdiFlush();
    if !text_items.is_empty() {
        draw_dwrite_batch(dc, w, h, &text_items);
    }
    buttons
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
    };

    /// 验证精简小巧版全状态（待机/悬停/长按待声运行/长按说话/口述免提/翻译/预览/识别）与 4 档 DPI 及 PARGB 预乘。
    #[test]
    fn voice_bar_dpi_and_hit_regions() {
        // GDI+ 的启动和关闭是进程级操作。同进程紧接着初始化语音运行时会卡住。
        // 子进程仍执行全部像素和命中检查，失败与超时均反馈给父测试。
        const CHILD: &str = "TJ_VOICE_BAR_RENDER_TEST";
        if std::env::var_os(CHILD).is_none() {
            use std::os::windows::process::CommandExt;
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "voice::overlay::voice_bar::tests::voice_bar_dpi_and_hit_regions"])
                .env(CHILD, "1")
                .creation_flags(0x08000000)
                .spawn().unwrap();
            let start = std::time::Instant::now();
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success(), "voice bar rendering failed: {status}");
                    return;
                }
                if start.elapsed() > std::time::Duration::from_secs(30) {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("voice bar rendering timed out");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        unsafe {
            let mut token = 0;
            let init = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: 0,
                SuppressBackgroundThread: 0,
                SuppressExternalCodecs: 0,
            };
            assert_eq!(GdiplusStartup(&mut token, &init, null_mut()), 0);
            for dpi in [96, 120, 144, 192] {
                let cases: [(&str, VoiceBarMode<'_>, &str, usize, bool); 8] = [
                    (
                        "idle",
                        VoiceBarMode::Idle {
                            hovered: false,
                            pressed: false,
                        },
                        "",
                        1,
                        false,
                    ),
                    (
                        "idle_hover",
                        VoiceBarMode::Idle {
                            hovered: true,
                            pressed: false,
                        },
                        "",
                        1,
                        false,
                    ),
                    (
                        "listen_hold_running",
                        VoiceBarMode::Listening {
                            hold_mode: true,
                            controls_alpha: 0.0,
                            badge: None,
                            badge_clickable: false,
                        },
                        "",
                        0,
                        false,
                    ),
                    (
                        "listen_hold_speaking",
                        VoiceBarMode::Listening {
                            hold_mode: true,
                            controls_alpha: 0.0,
                            badge: None,
                            badge_clickable: false,
                        },
                        "",
                        0,
                        true,
                    ),
                    (
                        "listen_toggle",
                        VoiceBarMode::Listening {
                            hold_mode: false,
                            controls_alpha: 1.0,
                            badge: None,
                            badge_clickable: false,
                        },
                        "",
                        3,
                        true,
                    ),
                    (
                        "listen_translate",
                        VoiceBarMode::Listening {
                            hold_mode: false,
                            controls_alpha: 1.0,
                            badge: Some("语音翻译 · 英语 ▾"),
                            badge_clickable: true,
                        },
                        "",
                        4,
                        true,
                    ),
                    (
                        "listen_preview",
                        VoiceBarMode::Listening {
                            hold_mode: false,
                            controls_alpha: 1.0,
                            badge: None,
                            badge_clickable: false,
                        },
                        "明天下午三点，我们在图书馆门口见。",
                        3,
                        true,
                    ),
                    ("recognizing", VoiceBarMode::Recognizing { badge: None }, "", 0, false),
                ];

                let running_bars = [0.14, 0.22, 0.28, 0.24, 0.16, 0.24, 0.28, 0.22, 0.14];
                let speaking_bars = [0.34, 0.62, 0.84, 0.96, 1.0, 0.92, 0.78, 0.56, 0.30];

                for (name, mode, preview, expected_btns, speaking) in cases {
                    let (pw, ph) = target_pill_dp(mode, dpi);
                    let (w, h) = measure_window(pw, ph, mode, preview, dpi);
                    let dc = CreateCompatibleDC(null_mut());
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    bmi.bmiHeader.biWidth = w;
                    bmi.bmiHeader.biHeight = -h;
                    bmi.bmiHeader.biPlanes = 1;
                    bmi.bmiHeader.biBitCount = 32;
                    let mut bits = null_mut();
                    let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                    assert!(!bits.is_null());
                    let old = SelectObject(dc, dib);
                    std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);

                    let buttons = paint_voice_bar(
                        dc,
                        bits as *mut u8,
                        w,
                        h,
                        dpi,
                        0,
                        pw,
                        ph,
                        mode,
                        preview,
                        if speaking { &speaking_bars } else { &running_bars },
                        if speaking { 0.82 } else { 0.0 },
                        1.2,
                        9,
                        None,
                    );
                    GdiFlush();
                    assert_eq!(buttons.len(), expected_btns, "case={name} dpi={dpi}");
                    // 严格断言长按纯声波态没有任何左右按钮
                    if matches!(mode, VoiceBarMode::Listening { hold_mode: true, badge: None, .. }) {
                        assert!(buttons.is_empty(), "hold mode must have no buttons: {name}");
                    }
                    for (_, r) in &buttons {
                        assert!(r.left >= 0 && r.right <= w && r.top >= 0 && r.bottom <= h);
                    }
                    let pixels =
                        std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    assert!(pixels.chunks_exact(4).any(|p| p[3] > 240));
                    for p in pixels.chunks_exact(4) {
                        assert!(
                            p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3],
                            "non-premultiplied pixel detected in {name}: BGRA={p:?}"
                        );
                    }
                    if dpi == 144 {
                        if let Some(dir) = std::env::var_os("TJ_DUMP_VOICE_BAR_DIR") {
                            let _ = std::fs::create_dir_all(&dir);
                            let out = std::path::PathBuf::from(&dir)
                                .join(format!("{name}-{w}x{h}.bgra"));
                            let _ = std::fs::write(out, pixels);
                        }
                    }
                    SelectObject(dc, old);
                    DeleteObject(dib);
                    DeleteDC(dc);
                }

                // 窄胶囊过渡帧回归验证：即使刚从 50x20dp 起跳切入口述态且 controls_alpha=1.0，也绝不绘制/暴露 × 与 ✓ 且像素无越界
                {
                    let narrow_mode = VoiceBarMode::Listening {
                        hold_mode: false,
                        controls_alpha: 1.0,
                        badge: None,
                        badge_clickable: false,
                    };
                    let (w, h) = measure_window(IDLE_W_DP, IDLE_H_DP, narrow_mode, "", dpi);
                    let dc = CreateCompatibleDC(null_mut());
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    bmi.bmiHeader.biWidth = w;
                    bmi.bmiHeader.biHeight = -h;
                    bmi.bmiHeader.biPlanes = 1;
                    bmi.bmiHeader.biBitCount = 32;
                    let mut bits = null_mut();
                    let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                    assert!(!bits.is_null());
                    let old = SelectObject(dc, dib);
                    std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);
                    let btns = paint_voice_bar(
                        dc,
                        bits as *mut u8,
                        w,
                        h,
                        dpi,
                        0,
                        IDLE_W_DP,
                        IDLE_H_DP,
                        narrow_mode,
                        "",
                        &speaking_bars,
                        0.82,
                        1.2,
                        14,
                        None,
                    );
                    GdiFlush();
                    assert!(
                        !btns.iter().any(|(id, _)| matches!(id, BtnId::Cancel | BtnId::Confirm)),
                        "narrow transition pill must not expose cancel/confirm buttons"
                    );
                    let pixels =
                        std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    for p in pixels.chunks_exact(4) {
                        assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
                    }
                    SelectObject(dc, old);
                    DeleteObject(dib);
                    DeleteDC(dc);
                }

                // 同步验收灵动微提示胶囊
                let notice_kind = OverlayKind::Notice {
                    text: "未听到清晰声音".into(),
                    sub: None,
                    tone: NoticeTone::Info,
                    auto_hide_ms: 1100,
                };
                let (nw, nh) = measure_window_px(&notice_kind, 0.0, 0.0, false, false, "", dpi);
                let ndc = CreateCompatibleDC(null_mut());
                let mut nbmi: BITMAPINFO = std::mem::zeroed();
                nbmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                nbmi.bmiHeader.biWidth = nw;
                nbmi.bmiHeader.biHeight = -nh;
                nbmi.bmiHeader.biPlanes = 1;
                nbmi.bmiHeader.biBitCount = 32;
                let mut nbits = null_mut();
                let ndib = CreateDIBSection(ndc, &nbmi, DIB_RGB_COLORS, &mut nbits, null_mut(), 0);
                assert!(!nbits.is_null());
                let nold = SelectObject(ndc, ndib);
                let npixels =
                    std::slice::from_raw_parts(nbits as *const u8, (nw * nh * 4) as usize);
                for fade_val in [0.0f32, 0.5, 1.0] {
                    std::ptr::write_bytes(nbits as *mut u8, 0, (nw * nh * 4) as usize);
                    paint_notice_card(
                        ndc,
                        nbits as *mut u8,
                        nw,
                        nh,
                        dpi,
                        0,
                        true,
                        0.0,
                        0.0,
                        fade_val,
                        "未听到清晰声音",
                        None,
                        NoticeTone::Info,
                    );
                    GdiFlush();
                    for p in npixels.chunks_exact(4) {
                        assert!(
                            p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3],
                            "non-premultiplied notice pixel (fade={fade_val}): BGRA={p:?}"
                        );
                    }
                }
                if dpi == 144 {
                    if let Some(dir) = std::env::var_os("TJ_DUMP_VOICE_BAR_DIR") {
                        let _ = std::fs::create_dir_all(&dir);
                        let out = std::path::PathBuf::from(&dir)
                            .join(format!("notice_quiet-{nw}x{nh}.bgra"));
                        let _ = std::fs::write(out, npixels);
                    }
                }
                SelectObject(ndc, nold);
                DeleteObject(ndib);
                DeleteDC(ndc);
            }
            GdiplusShutdown(token);
        }
    }
}
