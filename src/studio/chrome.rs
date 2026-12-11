// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器外壳 UI 渲染（STUDIO-5）：
//! 1:1 对齐 AirSnip 覆盖层工具栏观感 + 成组步进器胶囊 + 上下文第二行 + 状态栏右侧缩放。

use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Rect, Stroke, StrokeDash, Transform};

use crate::editor::{ArrowHead, ArrowTail, LineStyle, Mode, Tool};
use crate::i18n::{Lang, OverlayKey as O, StudioKey as K};
use crate::overlay::geometry::SelRect;
use crate::overlay::shape::rounded_rect;
use crate::render::icon::{self, Icon};
use crate::render::text::{self, FontSpec};
use crate::theme::Palette;

use super::layout::{Cmd, Hit, Layout};
use super::state::{ExtraTool, Studio, SubPanel};

/// 按脏区绘制编辑器外壳 UI。
pub fn render_chrome(dst: &mut Pixmap, lay: &Layout, studio: &Studio, dirty: SelRect) {
    let p = studio.opts.palette;
    let s = studio.scale;
    let dark = p.bg[0] < 128;
    let bar_bg = [p.bg[0], p.bg[1], p.bg[2], 255];
    let row2_bg = if dark { [38, 38, 42, 255] } else { [242, 244, 247, 255] };

    if rects_intersect(dirty, lay.tab_bar) {
        super::tabs_ui::render_chrome_tabs(dst, lay, studio, bar_bg, p, s);
    }
    let tools_h = lay.row1.h + lay.row2.map_or(0, |r| r.h);
    let tools_band = SelRect {
        x: 0,
        y: lay.row1.y,
        w: lay.row1.w,
        h: tools_h,
    };
    if rects_intersect(dirty, tools_band) {
        fill_rect(dst, lay.row1, bar_bg);
        if let Some(r2) = lay.row2 {
            fill_rect(dst, r2, row2_bg);
            hline(dst, r2.y, r2.w, p.divider);
        }
        hline(dst, lay.viewport.y - 1, lay.viewport.w, p.border);
        if let Some(sb) = lay.seg_box {
            rounded_rect(dst, sb, 5.0 * s, p.row_hover, Some(p.border));
        }
        if let Some(sb2) = lay.seg_box2 {
            rounded_rect(dst, sb2, 5.0 * s, p.row_hover, Some(p.border));
        }
        render_items(dst, lay, studio, p, s, true);
        render_stepper_chrome(dst, lay, studio, p, s);
    }
    if rects_intersect(dirty, lay.status_bar) {
        fill_rect(dst, lay.status_bar, bar_bg);
        hline(dst, lay.status_bar.y, lay.status_bar.w, p.border);
        render_status_bar(dst, lay, studio, p, s);
        render_items(dst, lay, studio, p, s, false);
    }
    let tip_band = SelRect {
        x: 0,
        y: 0,
        w: lay.row1.w,
        h: lay.viewport.y + (38.0 * s) as i32,
    };
    if rects_intersect(dirty, tip_band) {
        super::tooltip::draw_tooltip(dst, lay, studio.hover, p, s);
    }
}

fn render_items(dst: &mut Pixmap, lay: &Layout, studio: &Studio, p: &Palette, s: f32, top_only: bool) {
    if top_only {
        for &(dx, dy, dh) in &lay.dividers {
            fill_rect(
                dst,
                SelRect {
                    x: dx,
                    y: dy,
                    w: 1,
                    h: dh,
                },
                p.divider,
            );
        }
    }
    let font = ui_font(11.5 * s);
    let can_undo = studio.active_tab().is_some_and(|t| t.history.can_undo());
    let can_redo = studio.active_tab().is_some_and(|t| t.history.can_redo());
    let has_sel = studio.active_tab().is_some_and(|t| t.selected.is_some());

    for &(r, cmd) in &lay.items {
        let is_status = r.y >= lay.status_bar.y;
        if top_only == is_status {
            continue;
        }
        let hovered = studio.hover == Some(Hit::Cmd(cmd));
        let active = is_cmd_active(studio, cmd);
        let enabled = match cmd {
            Cmd::Undo => can_undo,
            Cmd::Redo => can_redo,
            Cmd::DeleteObj => has_sel,
            _ => true,
        };
        if active {
            rounded_rect(dst, r, 5.0 * s, p.accent_soft, Some(p.accent));
        } else if hovered && enabled {
            rounded_rect(dst, r, 5.0 * s, p.row_hover, None);
        }

        match cmd {
            Cmd::ToggleImageBar => draw_image_icon(dst, r, if active { p.accent } else { p.icon }, s),
            Cmd::ToggleEffectsBar => draw_effects_icon(dst, r, if active { p.accent } else { p.icon }, s),
            Cmd::QuickCapture => draw_quick_shot_icon(dst, r, p.icon, s),
            Cmd::Ocr => draw_ocr_icon(dst, r, p.icon, s),
            Cmd::MenuFont => {
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.border));
                draw_centered_text(dst, r, &format!("{} ▾", studio.font_family), &font, p.text);
            }
            Cmd::SetWaterImage(is_img) => {
                let txt = if is_img {
                    O::WaterImage.text()
                } else {
                    O::WaterText.text()
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetWaterTile(tile) => {
                let txt = if tile {
                    O::WaterTile.text()
                } else {
                    O::WaterSingle.text()
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetBadgeMark(m) => {
                let body = if active { p.accent } else { p.icon };
                crate::render::badge_preview(
                    dst,
                    crate::editor::Point::new(r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5),
                    8.0 * s,
                    m.sample(),
                    body,
                    [255, 255, 255, 255],
                );
            }
            Cmd::ToggleBadgeInvert => {
                rounded_rect(
                    dst,
                    r,
                    4.0 * s,
                    if active { p.accent_soft } else { [0, 0, 0, 0] },
                    Some(if active { p.accent } else { p.border }),
                );
                draw_centered_text(
                    dst,
                    r,
                    K::BtnInvert.text(),
                    &font,
                    if active { p.accent } else { p.text },
                );
            }
            Cmd::SetBlurMosaic(m) => {
                let txt = if m {
                    K::BlurMosaic.text()
                } else {
                    K::BlurGaussian.text()
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetRectRounded(rounded) => {
                let txt = if rounded {
                    K::RectRounded.text()
                } else {
                    K::RectSharp.text()
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetArrowHead(h) => {
                let txt = match h {
                    ArrowHead::Solid => K::ArrowStandard.text(),
                    ArrowHead::Concave => K::ArrowConcave.text(),
                    ArrowHead::Open => K::ArrowOpen.text(),
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetArrowTail(tl) => {
                let txt = match tl {
                    ArrowTail::None => K::TailNone.text(),
                    ArrowTail::Arrow => K::ArrowDouble.text(),
                    ArrowTail::Dot => K::ArrowDot.text(),
                };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::SetGlowEllipse(el) => {
                let txt = if el { K::GlowCircle.text() } else { K::GlowRect.text() };
                draw_centered_text(dst, r, txt, &font, if active { p.accent } else { p.text });
            }
            Cmd::EditWaterText => {
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.border));
                draw_centered_text(dst, r, K::BtnEditWaterText.text(), &font, p.text);
            }
            Cmd::PickWaterImage => {
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.border));
                draw_centered_text(dst, r, O::WaterPickImage.text(), &font, p.text);
            }
            Cmd::PickColor => {
                draw_palette_icon(dst, r, p);
                if !studio.use_gradient && studio.custom_color.is_some() {
                    draw_swatch_active_ring(dst, r, p.accent, p.bg, s);
                }
            }
            Cmd::SetLineStyle(ls) => draw_line_sample(dst, r, ls, if active { p.accent } else { p.icon }, s, false),
            Cmd::Crop => draw_centered_text(dst, r, K::BtnCrop.text(), &font, p.text),
            Cmd::RotateCcw => draw_centered_text(dst, r, "↶ 90°", &font, p.text),
            Cmd::RotateCw => draw_centered_text(dst, r, "↷ 90°", &font, p.text),
            Cmd::FlipH => draw_centered_text(dst, r, "⇄", &font, p.text),
            Cmd::FlipV => draw_centered_text(dst, r, "⇅", &font, p.text),
            Cmd::ResizeApply => draw_centered_text(
                dst,
                r,
                K::BtnResize.text().trim_end_matches(&['…', '.'][..]),
                &font,
                p.text,
            ),
            Cmd::ExpandApply => draw_centered_text(
                dst,
                r,
                K::BtnExpand.text().trim_end_matches(&['…', '.'][..]),
                &font,
                p.text,
            ),
            Cmd::ToggleCanvasTransparent => {
                rounded_rect(
                    dst,
                    r,
                    4.0 * s,
                    if active { p.accent_soft } else { [0, 0, 0, 0] },
                    Some(if active { p.accent } else { p.border }),
                );
                draw_centered_text(dst, r, "透明底", &font, if active { p.accent } else { p.text });
            }
            Cmd::Beautify => draw_centered_text(dst, r, K::BtnBeautify.text(), &font, p.text),
            Cmd::SetBeautifyBg(bi) => {
                let (c0, c1) = super::effects::BEAUTIFY_PRESETS[bi % super::effects::BEAUTIFY_PRESETS.len()];
                let half = (r.w / 2).max(1);
                fill_rect(
                    dst,
                    SelRect {
                        x: r.x + 1,
                        y: r.y + 1,
                        w: half,
                        h: (r.h - 2).max(1),
                    },
                    [c0[0], c0[1], c0[2], 255],
                );
                fill_rect(
                    dst,
                    SelRect {
                        x: r.x + 1 + half,
                        y: r.y + 1,
                        w: (r.w - 2 - half).max(1),
                        h: (r.h - 2).max(1),
                    },
                    [c1[0], c1[1], c1[2], 255],
                );
                rounded_rect(dst, r, 3.0 * s, [0, 0, 0, 0], Some(p.swatch_border));
                if studio.beautify_bg == bi {
                    draw_swatch_active_ring(dst, r, p.accent, p.bg, s);
                }
            }
            Cmd::Grayscale => draw_centered_text(dst, r, K::BtnGray.text(), &font, p.text),
            Cmd::Invert => draw_centered_text(dst, r, K::BtnInvert.text(), &font, p.text),
            Cmd::Sharpen => draw_centered_text(dst, r, K::BtnSharpen.text(), &font, p.text),
            Cmd::Brighten => draw_centered_text(dst, r, K::BtnBright.text(), &font, p.text),
            Cmd::RoundCorners => draw_centered_text(dst, r, K::BtnRoundCorners.text(), &font, p.text),
            Cmd::ToggleVertical => draw_centered_text(
                dst,
                r,
                K::BtnTextVertical.text(),
                &font,
                if active { p.accent } else { p.text },
            ),
            Cmd::CropApply => {
                rounded_rect(dst, r, 4.0 * s, p.accent, None);
                draw_centered_text(dst, r, K::CropApply.text(), &font, [255, 255, 255, 255]);
            }
            Cmd::CropCancel => {
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.border));
                draw_centered_text(dst, r, K::CropCancel.text(), &font, p.text);
            }
            Cmd::Swatch(i) => {
                let c = studio.swatch_color(i);
                rounded_rect(dst, r, 4.0 * s, c, Some(p.swatch_border));
                if !studio.use_gradient && studio.custom_color.is_none() && studio.color_idx == i {
                    draw_swatch_active_ring(dst, r, p.accent, p.bg, s);
                }
            }
            Cmd::Gradient => {
                let st = studio.gradient.stops;
                let w3 = ((r.w - 2) / 3).max(1);
                let inner_h = (r.h - 2).max(1);
                fill_rect(
                    dst,
                    SelRect {
                        x: r.x + 1,
                        y: r.y + 1,
                        w: w3,
                        h: inner_h,
                    },
                    st[0],
                );
                fill_rect(
                    dst,
                    SelRect {
                        x: r.x + 1 + w3,
                        y: r.y + 1,
                        w: w3,
                        h: inner_h,
                    },
                    st[2],
                );
                fill_rect(
                    dst,
                    SelRect {
                        x: r.x + 1 + w3 * 2,
                        y: r.y + 1,
                        w: (r.w - 2 - w3 * 2).max(1),
                        h: inner_h,
                    },
                    st[4],
                );
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.swatch_border));
                if studio.use_gradient {
                    draw_swatch_active_ring(dst, r, p.accent, p.bg, s);
                }
            }
            Cmd::Tool(Tool::Number) => {
                let body = if active { p.accent } else { p.icon };
                crate::render::badge_preview(
                    dst,
                    crate::editor::Point::new(r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5),
                    7.5 * s,
                    studio.badge_mark.sample(),
                    body,
                    crate::render::contrast_ink(body),
                );
            }
            Cmd::ToggleLineBar => draw_line_sample(
                dst,
                r,
                studio.line_style,
                if active { p.accent } else { p.icon },
                s,
                true,
            ),
            Cmd::ZoomReset => {
                let pct = studio.active_tab().map_or(100, |t| (t.zoom * 100.0).round() as i32);
                draw_centered_text(dst, r, &format!("{pct}%"), &font, p.text);
            }
            Cmd::ZoomFit => draw_centered_text(dst, r, K::BtnFit.text(), &font, p.text),
            Cmd::ParamDec | Cmd::ResizeDec | Cmd::ExpandDec => draw_centered_text(dst, r, "−", &font, p.text),
            Cmd::ParamInc | Cmd::ResizeInc | Cmd::ExpandInc => draw_centered_text(dst, r, "+", &font, p.text),
            _ => {
                if let Some(ic) = cmd_icon(cmd) {
                    let col = if !enabled {
                        p.icon_dim
                    } else if active {
                        p.accent
                    } else {
                        p.icon
                    };
                    draw_icon_in(dst, ic, r, 0.78, col);
                }
            }
        }
    }
}

/// 绘制成组步进器胶囊（标签 + 整体圆角边框 + 数值，`-` 与 `+` 明确归属同一控件）。
fn render_stepper_chrome(dst: &mut Pixmap, lay: &Layout, studio: &Studio, p: &Palette, s: f32) {
    let (Some(sb), Some(sv)) = (lay.stepper_box, lay.stepper_val) else {
        return;
    };
    let font = ui_font(11.5 * s);
    let (label, val) = studio.context_param_display();
    if !label.is_empty() {
        let (_, th) = text::measure(label, &font);
        let ly = sb.y as f32 + (sb.h as f32 - th) * 0.5;
        text::draw(
            dst,
            crate::editor::Point::new(lay.stepper_label_x as f32, ly),
            label,
            &font,
            p.text_dim,
            Transform::identity(),
        );
    }
    rounded_rect(dst, sb, 4.0 * s, [0, 0, 0, 0], Some(p.border));
    draw_centered_text(dst, sv, &val, &font, p.text);
    if let (Some(sb2), Some(sv2)) = (lay.stepper2_box, lay.stepper2_val) {
        rounded_rect(dst, sb2, 4.0 * s, [0, 0, 0, 0], Some(p.border));
        draw_centered_text(dst, sv2, &format!("{}px", studio.expand_pad), &font, p.text);
    }
}

fn render_status_bar(dst: &mut Pixmap, lay: &Layout, studio: &Studio, p: &Palette, s: f32) {
    let font = ui_font(11.5 * s);
    let r = lay.status_bar;
    let mut parts: Vec<String> = Vec::new();
    if let Some(tab) = studio.active_tab() {
        parts.push(format!("{} × {} px", tab.width(), tab.height()));
        if let Some((cx, cy)) = studio.cursor_canvas {
            parts.push(format!("X: {cx}, Y: {cy}"));
        }
        let n = tab.objects().len();
        if n > 0 {
            parts.push(crate::i18n::fill(K::StatusObjects.text(), &[("n", &n.to_string())]));
        }
    }
    if let Some((msg, _)) = &studio.toast {
        parts.push(msg.clone());
    }
    let left = parts.join("   |   ");
    let (_, th) = text::measure(&left, &font);
    let ty = r.y as f32 + (r.h as f32 - th) * 0.5;
    text::draw(
        dst,
        crate::editor::Point::new(r.x as f32 + 10.0 * s, ty),
        &left,
        &font,
        p.text_dim,
        Transform::identity(),
    );
}

fn is_cmd_active(studio: &Studio, cmd: Cmd) -> bool {
    match cmd {
        Cmd::Move => studio.extra_tool == ExtraTool::None && studio.mode == Mode::Move,
        Cmd::Tool(t) => studio.extra_tool == ExtraTool::None && studio.mode == Mode::Draw(t),
        Cmd::Eyedropper => studio.extra_tool == ExtraTool::Eyedropper,
        Cmd::ToggleImageBar => studio.sub_panel == SubPanel::Image,
        Cmd::ToggleEffectsBar => studio.sub_panel == SubPanel::Effects,
        Cmd::ToggleLineBar => studio.sub_panel == SubPanel::LineStyle,
        Cmd::SetLineStyle(ls) => studio.line_style == ls,
        Cmd::SetBadgeMark(m) => studio.badge_mark == m,
        Cmd::ToggleBadgeInvert => studio.badge_invert,
        Cmd::ToggleCanvasTransparent => studio.canvas_transparent,
        Cmd::SetRectRounded(r) => studio.rect_rounded == r,
        Cmd::SetArrowHead(h) => studio.arrow_head == h,
        Cmd::SetArrowTail(tl) => studio.arrow_tail == tl,
        Cmd::SetGlowEllipse(el) => studio.glow_ellipse == el,
        Cmd::SetBlurMosaic(m) => studio.is_mosaic_active() == m,
        Cmd::SetWaterImage(is_img) => studio.water_is_image == is_img,
        Cmd::SetWaterTile(t) => studio.water_tile == t,
        Cmd::ToggleFill => studio.filled,
        Cmd::ToggleBold => studio.bold,
        Cmd::ToggleItalic => studio.italic,
        Cmd::ToggleVertical => studio.text_vertical,
        _ => false,
    }
}

fn cmd_icon(cmd: Cmd) -> Option<Icon> {
    Some(match cmd {
        Cmd::Save => Icon::Save,
        Cmd::Copy => Icon::Copy,
        Cmd::Pin => Icon::Pin,
        Cmd::Undo => Icon::Undo,
        Cmd::Redo => Icon::Redo,
        Cmd::DeleteObj => Icon::Delete,
        Cmd::Move => Icon::Move,
        Cmd::Tool(Tool::Rect) => Icon::Rect,
        Cmd::Tool(Tool::Arrow) => Icon::Arrow,
        Cmd::Tool(Tool::Text) => Icon::Text,
        Cmd::Tool(Tool::Highlight) => Icon::Highlight,
        Cmd::Tool(Tool::Blur) => Icon::Blur,
        Cmd::Tool(Tool::Glow) => Icon::Glow,
        Cmd::Tool(Tool::Line) => Icon::Line,
        Cmd::Tool(Tool::Ellipse) => Icon::Ellipse,
        Cmd::Tool(Tool::Freehand) => Icon::Freehand,
        Cmd::Tool(Tool::Watermark) => Icon::Watermark,
        Cmd::Eyedropper => Icon::Eyedropper,
        Cmd::InsertImage => Icon::Sticker,
        Cmd::ToggleFill => Icon::Fill,
        Cmd::ToggleBold => Icon::Bold,
        Cmd::ToggleItalic => Icon::Italic,
        Cmd::ZoomOut => Icon::Minus,
        Cmd::ZoomIn => Icon::Plus,
        _ => return None,
    })
}

fn draw_palette_icon(dst: &mut Pixmap, r: SelRect, p: &Palette) {
    let (cx, cy) = (r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5);
    let rad = (r.w.min(r.h) as f32 * 0.45).max(6.0);
    // 固定柔和调色板底盘（不随自选色变色、不画黑圈边框）
    let body = if p.bg[0] < 128 {
        [82, 86, 96, 255]
    } else {
        [226, 230, 238, 255]
    };
    if let Some(circle) = PathBuilder::from_circle(cx, cy, rad) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(body[0], body[1], body[2], 255);
        paint.anti_alias = true;
        dst.fill_path(
            &circle,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    // 四颗颜料点（红/黄/绿/蓝）+ 右下角拇指孔
    let dots = [
        (-0.42, -0.22, [239, 68, 68, 255]),
        (-0.08, -0.46, [245, 158, 11, 255]),
        (0.36, -0.26, [34, 197, 94, 255]),
        (-0.34, 0.24, [59, 130, 246, 255]),
    ];
    let dr = (rad * 0.23).max(1.6);
    for (dx, dy, c) in dots {
        if let Some(dot) = PathBuilder::from_circle(cx + dx * rad, cy + dy * rad, dr) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(c[0], c[1], c[2], 255);
            paint.anti_alias = true;
            dst.fill_path(&dot, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
    }
    if let Some(hole) = PathBuilder::from_circle(cx + 0.30 * rad, cy + 0.30 * rad, (rad * 0.20).max(1.5)) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(p.bg[0], p.bg[1], p.bg[2], 255);
        paint.anti_alias = true;
        dst.fill_path(&hole, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_swatch_active_ring(dst: &mut Pixmap, r: SelRect, accent: [u8; 4], bg: [u8; 4], s: f32) {
    let mut stroke_box = |pad: f32, width: f32, col: [u8; 4]| {
        if let Some(rc) = Rect::from_xywh(
            r.x as f32 - pad,
            r.y as f32 - pad,
            r.w as f32 + pad * 2.0,
            r.h as f32 + pad * 2.0,
        ) {
            let mut pb = PathBuilder::new();
            pb.push_rect(rc);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color_rgba8(col[0], col[1], col[2], 255);
                paint.anti_alias = true;
                let st = Stroke {
                    width,
                    ..Default::default()
                };
                dst.stroke_path(&path, &paint, &st, Transform::identity(), None);
            }
        }
    };
    stroke_box(0.5 * s, 1.4 * s, bg);
    stroke_box(2.2 * s, 2.0 * s, accent);
}

fn draw_ocr_icon(dst: &mut Pixmap, r: SelRect, col: [u8; 4], s: f32) {
    let (cx, cy) = (r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5);
    let (hw, hh, arm) = (7.5 * s, 6.5 * s, 3.2 * s);
    let mut pb = PathBuilder::new();
    // 四角扫描框
    pb.move_to(cx - hw, cy - hh + arm);
    pb.line_to(cx - hw, cy - hh);
    pb.line_to(cx - hw + arm, cy - hh);
    pb.move_to(cx + hw - arm, cy - hh);
    pb.line_to(cx + hw, cy - hh);
    pb.line_to(cx + hw, cy - hh + arm);
    pb.move_to(cx - hw, cy + hh - arm);
    pb.line_to(cx - hw, cy + hh);
    pb.line_to(cx - hw + arm, cy + hh);
    pb.move_to(cx + hw - arm, cy + hh);
    pb.line_to(cx + hw, cy + hh);
    pb.line_to(cx + hw, cy + hh - arm);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(col[0], col[1], col[2], col[3]);
        paint.anti_alias = true;
        dst.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: (1.4 * s).max(1.1),
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
    let f = ui_font(7.5 * s);
    draw_centered_text(dst, r, "OCR", &f, col);
}

fn draw_image_icon(dst: &mut Pixmap, r: SelRect, col: [u8; 4], s: f32) {
    let (cx, cy) = (r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5);
    let mut paint = Paint::default();
    paint.set_color_rgba8(col[0], col[1], col[2], col[3]);
    paint.anti_alias = true;
    let st = Stroke {
        width: (1.5 * s).max(1.2),
        ..Default::default()
    };
    let mut pb = PathBuilder::new();
    if let Some(rc) = Rect::from_xywh(cx - 7.0 * s, cy - 6.0 * s, 14.0 * s, 12.0 * s) {
        pb.push_rect(rc);
    }
    pb.move_to(cx - 6.0 * s, cy + 4.5 * s);
    pb.line_to(cx - 1.5 * s, cy - 0.5 * s);
    pb.line_to(cx + 1.5 * s, cy + 2.5 * s);
    pb.line_to(cx + 4.0 * s, cy + 0.5 * s);
    pb.line_to(cx + 6.5 * s, cy + 4.5 * s);
    if let Some(path) = pb.finish() {
        dst.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
    if let Some(dot) = PathBuilder::from_circle(cx + 3.2 * s, cy - 2.6 * s, 1.4 * s) {
        dst.fill_path(&dot, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_effects_icon(dst: &mut Pixmap, r: SelRect, col: [u8; 4], s: f32) {
    let (cx, cy) = (r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5);
    let mut paint = Paint::default();
    paint.set_color_rgba8(col[0], col[1], col[2], col[3]);
    paint.anti_alias = true;
    let mut star = |x: f32, y: f32, rr: f32| {
        let mut pb = PathBuilder::new();
        let inner = rr * 0.28;
        pb.move_to(x, y - rr);
        pb.line_to(x + inner, y - inner);
        pb.line_to(x + rr, y);
        pb.line_to(x + inner, y + inner);
        pb.line_to(x, y + rr);
        pb.line_to(x - inner, y + inner);
        pb.line_to(x - rr, y);
        pb.line_to(x - inner, y - inner);
        pb.close();
        if let Some(path) = pb.finish() {
            dst.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
    };
    star(cx - 1.5 * s, cy + 1.0 * s, 6.5 * s);
    star(cx + 5.2 * s, cy - 4.8 * s, 3.2 * s);
}

/// 快捷截图编辑图标：虚线框选 + 右下角小闪电，与快捷编辑中的「编辑器」入口形成对称。
fn draw_quick_shot_icon(dst: &mut Pixmap, r: SelRect, color: [u8; 4], s: f32) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let cx = r.x as f32 + r.w as f32 * 0.5;
    let cy = r.y as f32 + r.h as f32 * 0.5;
    let half = 6.5 * s;
    let (x0, y0, x1, y1) = (cx - half, cy - half, cx + half, cy + half);
    let corner = 3.2 * s;
    let mut pb = PathBuilder::new();
    // 四角取景框
    pb.move_to(x0, y0 + corner);
    pb.line_to(x0, y0);
    pb.line_to(x0 + corner, y0);
    pb.move_to(x1 - corner, y0);
    pb.line_to(x1, y0);
    pb.line_to(x1, y0 + corner);
    pb.move_to(x0, y1 - corner);
    pb.line_to(x0, y1);
    pb.line_to(x0 + corner, y1);
    pb.move_to(x1 - corner, y1);
    pb.line_to(x1, y1);
    pb.line_to(x1, y1 - corner);
    if let Some(path) = pb.finish() {
        let st = Stroke {
            width: (1.5 * s).max(1.2),
            line_cap: tiny_skia::LineCap::Round,
            ..Default::default()
        };
        dst.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
    // 中心小闪电（代表「快捷」编辑）
    let mut bolt = PathBuilder::new();
    bolt.move_to(cx + 0.8 * s, cy - 3.6 * s);
    bolt.line_to(cx - 2.4 * s, cy + 0.4 * s);
    bolt.line_to(cx + 0.1 * s, cy + 0.4 * s);
    bolt.line_to(cx - 0.8 * s, cy + 3.6 * s);
    bolt.line_to(cx + 2.4 * s, cy - 0.4 * s);
    bolt.line_to(cx - 0.1 * s, cy - 0.4 * s);
    bolt.close();
    if let Some(path) = bolt.finish() {
        dst.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_line_sample(dst: &mut Pixmap, r: SelRect, style: LineStyle, color: [u8; 4], s: f32, compact: bool) {
    let mut pb = PathBuilder::new();
    let cx = r.x as f32 + r.w as f32 * 0.5;
    let y = r.y as f32 + r.h as f32 * 0.5;
    let half = if compact {
        7.0 * s
    } else {
        (r.w as f32 * 0.5 - 8.0 * s).max(6.0 * s)
    };
    pb.move_to(cx - half, y);
    pb.line_to(cx + half, y);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        let dash = match (style, compact) {
            (LineStyle::Solid, _) => None,
            (LineStyle::Dashed, true) => StrokeDash::new(vec![4.2 * s, 2.4 * s], 0.0),
            (LineStyle::Dashed, false) => StrokeDash::new(vec![6.0 * s, 3.0 * s], 0.0),
            (LineStyle::DashDot, true) => StrokeDash::new(vec![4.2 * s, 2.0 * s, 1.5 * s, 2.0 * s], 0.0),
            (LineStyle::DashDot, false) => StrokeDash::new(vec![6.0 * s, 2.5 * s, 1.8 * s, 2.5 * s], 0.0),
        };
        dst.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: if compact { 1.8 * s } else { 2.0 * s },
                dash,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn ui_font(size: f32) -> FontSpec {
    let fam: std::sync::Arc<str> = std::sync::Arc::from(Lang::ui_family(crate::i18n::current()));
    FontSpec::from_parts(&fam, size, false, false)
}

fn draw_centered_text(dst: &mut Pixmap, r: SelRect, s: &str, font: &FontSpec, color: [u8; 4]) {
    let (tw, th) = text::measure(s, font);
    text::draw(
        dst,
        crate::editor::Point::new(
            r.x as f32 + (r.w as f32 - tw) * 0.5,
            r.y as f32 + (r.h as f32 - th) * 0.5,
        ),
        s,
        font,
        color,
        Transform::identity(),
    );
}

fn draw_icon_in(dst: &mut Pixmap, ic: Icon, r: SelRect, ratio: f32, color: [u8; 4]) {
    icon::draw(
        dst,
        ic,
        r.x as f32 + r.w as f32 * 0.5,
        r.y as f32 + r.h as f32 * 0.5,
        r.h as f32 * ratio,
        color,
    );
}

fn rects_intersect(a: SelRect, b: SelRect) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
}

fn fill_rect(dst: &mut Pixmap, r: SelRect, c: [u8; 4]) {
    if let Some(rect) = Rect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], c[3]));
        dst.fill_rect(rect, &paint, Transform::identity(), None);
    }
}
fn hline(dst: &mut Pixmap, y: i32, w: i32, c: [u8; 4]) {
    fill_rect(dst, SelRect { x: 0, y, w, h: 1 }, c);
}
