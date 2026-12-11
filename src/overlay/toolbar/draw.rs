// SPDX-License-Identifier: GPL-3.0-only
//! 工具栏绘制：把工具栏渲染到覆盖层像素图。
//! 按钮图标统一由 `crate::render::icon` 绘制（资源见 `assets/icons/ui/`），
//! 这里只负责背景、选中态与文字类控件。

use tiny_skia::{FillRule, GradientStop, Paint, Pixmap, RadialGradient, SpreadMode, Stroke, Transform};

use crate::editor::{Gradient, Tool};
use crate::overlay::SelRect;
use crate::overlay::shape::rounded_rect;
use crate::overlay::toolbar::{Action, State, Toolbar};
use crate::overlay::ui::Ui;
use crate::render::icon::{self, Icon};
use crate::render::text::FontSpec;
use crate::theme::Palette;

use super::label::{LABEL_SIZE_BASE, centered_text, divider, fit_name, left_text};

/// 选中色块光晕的层数（由内向外每层扩 1 个基准像素）。
const GLOW_LAYERS: usize = 7;
/// 由内到外每层的不透明度（索引即扩展像素数）：越靠内越亮，叠出向外的长衰减。
const GLOW_ALPHAS: [u8; GLOW_LAYERS + 1] = [0, 150, 95, 70, 52, 40, 30, 22];

/// 绘制工具栏到像素图。
pub fn render(pixmap: &mut Pixmap, bar: &Toolbar, state: &State, p: &Palette) {
    let ui = bar.ui;
    let gap = bar.gap;
    let first_h = bar.first.h;
    rounded_rect(pixmap, bar.rect, ui.f(7.0), p.bg, Some(p.border));

    // 组分隔线（EDT-16）：位置由布局按**可见元素**算出（整组隐藏时该线也不画），
    // 不再用写死的动作锚点查位置——那种写法在用户隐藏元素后要么锚点消失、要么位置错位。
    for x in &bar.dividers {
        divider(
            pixmap,
            x - gap / 2 - 1,
            bar.first.y + ui.px(7.0),
            first_h - ui.px(14.0),
            p,
        );
    }
    // 第二行分隔线（EDT-4 文本行 / EDT-23 水印行）：按当前行型的锚点找位置
    if let Some(second) = bar.second {
        for action in super::draw_water::divider_actions(state.second) {
            if let Some((r, _)) = bar.hits.iter().find(|(_, a)| a == action) {
                divider(
                    pixmap,
                    r.x - gap / 2 - 1,
                    second.y + ui.px(7.0),
                    second.h - ui.px(14.0),
                    p,
                );
            }
        }
    }

    for (r, action) in &bar.hits {
        // 悬停底色（EDT-10）：气泡出现前先给反馈；激活态自己画 accent_soft，会盖住这层
        if state.hover == Some(*action) {
            rounded_rect(pixmap, *r, ui.f(5.0), p.row_hover, None);
        }
        match *action {
            Action::Tool(tool) => {
                let active = state.tool == Some(tool);
                // 徽标形态下拉展开时格子保持高亮，让用户看出下拉是从这里开的（EDT-20）
                let open = tool == Tool::Number && state.badge_open;
                if active || open {
                    rounded_rect(pixmap, *r, 5.0, p.accent_soft, None);
                }
                // EDT-20：序号格子不画固定图标，改画**当前形态**的徽标缩略图 +
                // 右下角下拉三角（与线型格子同一套「格子里能直接看出当前值」的思路）
                if tool == Tool::Number {
                    let body = if active || open { p.accent } else { p.icon };
                    let radius = ui.f(8.0);
                    let cx = r.x as f32 + r.w as f32 * 0.5 - ui.f(1.0);
                    let cy = r.y as f32 + r.h as f32 * 0.5 - ui.f(1.0);
                    crate::render::badge_preview(
                        pixmap,
                        crate::editor::Point::new(cx, cy),
                        radius,
                        state.badge_mark.sample(),
                        body,
                        crate::render::contrast_ink(body),
                    );
                    super::line::draw_corner_chevron(pixmap, crate::overlay::toolbar::badge_corner(*r, ui), body, ui);
                    continue;
                }
                let color = if tool == Tool::Highlight {
                    // 荧光笔图标：颜色跟主题（浅色主题用暗金，否则看不清楚），激活时更浓
                    let c = p.highlight_ink;
                    [c[0], c[1], c[2], if active { 255 } else { c[3] }]
                } else if active {
                    p.icon
                } else {
                    p.icon_dim
                };
                draw_icon(pixmap, super::tool_icon(tool), *r, color);
            }
            // ADR 0036：移动（指针）按钮：移动态高亮，绘制态置灰
            Action::Move => {
                let active = state.tool.is_none();
                if active {
                    rounded_rect(pixmap, *r, 5.0, p.accent_soft, None);
                }
                draw_icon(pixmap, Icon::Move, *r, if active { p.icon } else { p.icon_dim });
            }
            Action::Color(i) => {
                let inset = ui.px(2.0);
                let swatch = SelRect {
                    x: r.x + inset,
                    y: r.y + inset,
                    w: r.w - inset * 2,
                    h: r.h - inset * 2,
                };
                // EDT-19：第 3 格是渐变色块（2 个纯色 + 1 个渐变）
                if i >= crate::editor::GRADIENT_SWATCH {
                    let g = state.gradient;
                    // 选中时同样用自身颜色发光（渐变的代表色）
                    if i == state.color {
                        draw_glow(pixmap, swatch, ui.f(4.0), g.representative(), ui);
                    }
                    // 不可用（文本 / 荧光笔 / 效果类）时整条色带转灰，一眼看出点不了
                    let g = if state.gradient_enabled {
                        g
                    } else {
                        Gradient {
                            stops: [p.icon_dim; crate::editor::GRADIENT_STOPS],
                        }
                    };
                    draw_gradient_swatch(pixmap, swatch, ui.f(4.0), &g, p.swatch_border);
                    continue;
                }
                let color = state.colors[i];
                // 正在使用的颜色：色块以自身颜色发光，替代早期的蓝色描边（EDT-7 后续）
                if i == state.color {
                    draw_glow(pixmap, swatch, ui.f(4.0), color, ui);
                }
                rounded_rect(pixmap, swatch, ui.f(4.0), color, Some(p.swatch_border));
            }
            // 填充开关：仅当前工具或选中对象是矩形 / 椭圆时可用，否则置灰禁用
            Action::ToggleFill => {
                let enabled = state.fill_enabled;
                if enabled && state.filled {
                    rounded_rect(pixmap, *r, ui.f(5.0), p.accent_soft, None);
                }
                draw_icon(pixmap, Icon::Fill, *r, toggle_color(enabled, state.filled, p));
            }
            // 线型（EDT-18）：格子里画当前线型的真实样本 + 右侧下拉箭头；无描边对象时置灰
            Action::LineMenu => {
                let enabled = state.line_enabled;
                let on = !state.line_style.is_solid();
                if enabled && on {
                    rounded_rect(pixmap, *r, ui.f(5.0), p.accent_soft, None);
                }
                let color = toggle_color(enabled, on, p);
                // 样本让出右侧的箭头区（挤在一起会把线尾读成一个小点）
                let sample = SelRect {
                    w: r.w - ui.px(9.0),
                    ..*r
                };
                super::line::draw_sample(pixmap, sample, state.line_style, color, ui);
                super::line::draw_chevron(pixmap, *r, color, ui);
            }
            // 下拉选定的线型只经过 `apply_action` 落地，不会出现在工具栏命中区里
            Action::LineStyle(_) => {}
            // EDT-20：形态下拉同理（命中区由 `Toolbar::hit` 从序号格子的右下角折出）
            Action::BadgeMenu | Action::BadgeMark(_) => {}
            Action::Undo => draw_icon(pixmap, Icon::Undo, *r, if state.can_undo { p.icon } else { p.icon_dim }),
            Action::Redo => draw_icon(pixmap, Icon::Redo, *r, if state.can_redo { p.icon } else { p.icon_dim }),
            Action::Pin => draw_icon(pixmap, Icon::Pin, *r, p.icon),
            Action::Longshot => draw_icon(pixmap, Icon::Longshot, *r, p.icon),
            Action::Studio => draw_icon(pixmap, Icon::Studio, *r, p.icon),
            Action::Ocr => draw_ocr_icon(pixmap, *r, p.icon, ui),
            Action::Copy => draw_icon(pixmap, Icon::Copy, *r, p.icon),
            Action::Save => draw_icon(pixmap, Icon::Save, *r, p.icon),
            // OUT-2 / ADR 0041：快速保存（箭头落入托盘，与磁盘图标区分）
            Action::QuickSave => draw_icon(pixmap, Icon::QuickSave, *r, p.icon),
            // EDT-4：字体族按钮（展开/收起字体列表），名字过长截断加省略号
            Action::FontPick => {
                if state.font_open {
                    rounded_rect(pixmap, *r, ui.f(5.0), p.accent_soft, None);
                }
                let spec = FontSpec::new(ui.f(LABEL_SIZE_BASE));
                let color = if state.font_open { p.accent } else { p.text };
                let name = fit_name(&state.font_family, (r.w - ui.px(12.0)) as f32, &spec);
                left_text(pixmap, *r, ui.px(6.0), &name, &spec, color);
            }
            Action::ToggleBold => toggle_icon(pixmap, Icon::Bold, *r, state.bold, p, ui),
            Action::ToggleItalic => toggle_icon(pixmap, Icon::Italic, *r, state.italic, p, ui),
            Action::FontSmaller => draw_icon(pixmap, Icon::Minus, *r, p.icon),
            Action::FontLarger => draw_icon(pixmap, Icon::Plus, *r, p.icon),
            Action::FontSize => {
                let spec = FontSpec::new(ui.f(LABEL_SIZE_BASE));
                let text = format!("{}", state.font_size.round() as i32);
                centered_text(pixmap, *r, &text, &spec, p.text);
            }
            // EDT-23 水印第二行：分段按钮 + 透明度 / 间距滑杆（见 `draw_water`）
            Action::WaterKind(_)
            | Action::WaterTile(_)
            | Action::WaterPickImage
            | Action::WaterAlpha
            | Action::WaterGap => {
                super::draw_water::action(pixmap, *r, *action, state, p, ui);
            }
        }
    }
}

/// 渐变色块的色带：三色标水平渐变填满圆角矩形（与真实渲染同一套 stop 颜色）+ 细边框。
fn draw_gradient_swatch(pixmap: &mut Pixmap, r: SelRect, radius: f32, g: &Gradient, border: [u8; 4]) {
    let Some(path) = crate::overlay::shape::rounded_path(r, radius) else {
        return;
    };
    // 用户口径：色块用**径向渐变，中心白、边缘彩色**（22px 宽里线性色带看不出色标变化）
    let edge = g.edge();
    let stops = vec![
        GradientStop::new(0.0, tiny_skia::Color::from_rgba8(255, 255, 255, 255)),
        GradientStop::new(1.0, tiny_skia::Color::from_rgba8(edge[0], edge[1], edge[2], edge[3])),
    ];
    let center = tiny_skia::Point {
        x: r.x as f32 + r.w as f32 / 2.0,
        y: r.y as f32 + r.h as f32 / 2.0,
    };
    let rad = ((r.w * r.w + r.h * r.h) as f32).sqrt() / 2.0;
    if let Some(shader) = RadialGradient::new(center, 0.0, center, rad, stops, SpreadMode::Pad, Transform::identity()) {
        let paint = Paint {
            shader,
            ..Default::default()
        };
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    let stroke = Stroke {
        width: 1.0,
        ..Default::default()
    };
    pixmap.stroke_path(
        &path,
        &crate::overlay::shape::paint_of(border),
        &stroke,
        Transform::identity(),
        None,
    );
}

/// 选中色块的光晕：用色块自身的颜色叠几层低透明度圆角矩形，
/// 由外到内逐层加亮，纯 CPU 近似柔和发光（不引 GPU / 高斯模糊，符合无独显目标）。
fn draw_glow(pixmap: &mut Pixmap, swatch: SelRect, radius: f32, color: [u8; 4], ui: Ui) {
    for k in (1..=GLOW_LAYERS).rev() {
        let e = ui.px(k as f32);
        let layer = SelRect {
            x: swatch.x - e,
            y: swatch.y - e,
            w: swatch.w + e * 2,
            h: swatch.h + e * 2,
        };
        rounded_rect(
            pixmap,
            layer,
            radius + e as f32,
            [color[0], color[1], color[2], GLOW_ALPHAS[k]],
            None,
        );
    }
}

/// 在矩形中心按边长绘制图标（活动区由 `render::icon` 统一归一化）。
fn draw_icon(pixmap: &mut Pixmap, icon: Icon, r: SelRect, color: [u8; 4]) {
    let cx = r.x as f32 + r.w as f32 / 2.0;
    let cy = r.y as f32 + r.h as f32 / 2.0;
    icon::draw(pixmap, icon, cx, cy, r.w.min(r.h) as f32, color);
}

/// 开关类按钮的图标颜色：禁用置灰、开启用强调色、关闭用主色。
fn toggle_color(enabled: bool, on: bool, p: &Palette) -> [u8; 4] {
    if !enabled {
        p.icon_dim
    } else if on {
        p.accent
    } else {
        p.icon
    }
}

/// B / I 开关按钮：开启时强调底色 + 强调色图标。
fn toggle_icon(pixmap: &mut Pixmap, icon: Icon, r: SelRect, on: bool, p: &Palette, ui: Ui) {
    if on {
        rounded_rect(pixmap, r, ui.f(5.0), p.accent_soft, None);
    }
    draw_icon(pixmap, icon, r, if on { p.accent } else { p.icon });
}

/// OCR 扫描框矢量图标（与图形编辑器工具栏同款）。
fn draw_ocr_icon(pixmap: &mut Pixmap, r: SelRect, col: [u8; 4], ui: Ui) {
    let (cx, cy) = (r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5);
    let (hw, hh, arm) = (ui.f(7.5), ui.f(6.5), ui.f(3.2));
    let mut pb = tiny_skia::PathBuilder::new();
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
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(col[0], col[1], col[2], col[3]);
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke {
            width: ui.f(1.4).max(1.1),
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, tiny_skia::Transform::identity(), None);
    }
    let spec = FontSpec::new(ui.f(7.5));
    let (tw, th) = crate::render::text::measure("OCR", &spec);
    crate::render::text::draw(
        pixmap,
        crate::editor::Point::new(cx - tw * 0.5, cy - th * 0.5),
        "OCR",
        &spec,
        col,
        tiny_skia::Transform::identity(),
    );
}
