// SPDX-License-Identifier: GPL-3.0-only
//! Chrome 浏览器风格多标签栏渲染（STUDIO-4）：
//! - 激活标签：顶部圆角 + 底部外展凹弧肩角，与下方工具栏无缝融合（无底部分割线）；
//! - 非激活标签：透明底色 + 悬停圆角胶囊底 + 相邻非激活标签间的 1px 竖线分隔；
//! - 圆形悬停关闭按钮（×）与紧跟末标签的圆形新建按钮（+）。

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

use crate::i18n::Lang;
use crate::overlay::geometry::SelRect;
use crate::render::icon::{self, Icon};
use crate::render::text::{self, FontSpec};
use crate::theme::Palette;

use super::layout::{Hit, Layout};
use super::state::Studio;

/// 绘制 Chrome 风格标签栏（含底色、非激活分隔线、悬停胶囊、激活标签无缝凹弧与 `+` 按钮）。
pub(super) fn render_chrome_tabs(
    dst: &mut Pixmap,
    lay: &Layout,
    studio: &Studio,
    bar_bg: [u8; 4],
    p: &Palette,
    s: f32,
) {
    let dark = p.bg[0] < 128;
    let strip_bg = if dark { [32, 33, 36, 255] } else { [222, 225, 230, 255] };
    let hover_bg = if dark { [45, 47, 52, 255] } else { [234, 237, 241, 255] };
    let sep_col = if dark { [255, 255, 255, 38] } else { [0, 0, 0, 38] };
    let close_hover_bg = if dark { [255, 255, 255, 28] } else { [0, 0, 0, 22] };

    fill_rect(dst, lay.tab_bar, strip_bg);
    // 底部分割线先铺满整行，随后激活标签底部外展弧会覆盖掉自己的那一段实现无缝衔接
    fill_rect(
        dst,
        SelRect {
            x: 0,
            y: lay.tab_bar.y + lay.tab_bar.h - 1,
            w: lay.tab_bar.w,
            h: 1,
        },
        p.divider,
    );

    let font = ui_font(12.0 * s);
    let r = (8.0 * s).round();

    for (i, (tr, cr)) in lay.tabs.iter().enumerate() {
        let active = i == studio.active;
        let hovered = studio.hover == Some(Hit::Tab(i)) || studio.hover == Some(Hit::TabClose(i));
        let prev_active_or_hover = i > 0
            && (i - 1 == studio.active
                || studio.hover == Some(Hit::Tab(i - 1))
                || studio.hover == Some(Hit::TabClose(i - 1)));

        // 非激活标签间的竖线分隔符（邻接激活或悬停标签时隐藏，还原 Chrome 细节）
        if i > 0 && !active && !hovered && !prev_active_or_hover {
            let sh = (16.0 * s).round() as i32;
            let sy = tr.y + (tr.h - sh) / 2;
            fill_rect(
                dst,
                SelRect {
                    x: tr.x - 1,
                    y: sy,
                    w: 1,
                    h: sh,
                },
                sep_col,
            );
        }

        if active {
            draw_active_tab_shape(dst, *tr, r, bar_bg);
        } else if hovered {
            let pill = SelRect {
                x: tr.x + (2.0 * s) as i32,
                y: tr.y + (2.0 * s) as i32,
                w: (tr.w - (4.0 * s) as i32).max(4),
                h: (tr.h - (6.0 * s) as i32).max(4),
            };
            crate::overlay::shape::rounded_rect(dst, pill, 7.0 * s, hover_bg, None);
        }

        if let Some(tab) = studio.tabs.get(i) {
            let label = if tab.is_dirty() {
                format!("● {}", tab.title)
            } else {
                tab.title.clone()
            };
            let max_w = (tr.w - cr.w - (20.0 * s) as i32).max(16) as f32;
            let clipped = ellipsize(&label, &font, max_w);
            let (_, th) = text::measure(&clipped, &font);
            let tx = tr.x as f32 + 12.0 * s;
            let ty = tr.y as f32 + (tr.h as f32 - th) * 0.5;
            let col = if active { p.text } else { p.text_dim };
            text::draw(
                dst,
                crate::editor::Point::new(tx, ty),
                &clipped,
                &font,
                col,
                Transform::identity(),
            );
        }

        // 圆形关闭按钮
        let close_hover = studio.hover == Some(Hit::TabClose(i));
        if close_hover {
            draw_circle(
                dst,
                cr.x as f32 + cr.w as f32 * 0.5,
                cr.y as f32 + cr.h as f32 * 0.5,
                cr.h as f32 * 0.5,
                close_hover_bg,
            );
        }
        let cc = if close_hover {
            p.text
        } else if active {
            p.icon
        } else {
            p.icon_dim
        };
        icon::draw(
            dst,
            Icon::Cross,
            cr.x as f32 + cr.w as f32 * 0.5,
            cr.y as f32 + cr.h as f32 * 0.5,
            cr.h as f32 * 0.62,
            cc,
        );
    }

    // 最左侧汉堡文件菜单按钮 '☰'
    draw_hamburger_btn(
        dst,
        lay.win_menu,
        studio.hover == Some(Hit::WinMenu),
        p,
        close_hover_bg,
        s,
    );

    // 圆形新建标签按钮 '+'
    let nx = lay.tab_new.x as f32 + lay.tab_new.w as f32 * 0.5;
    let ny = lay.tab_new.y as f32 + lay.tab_new.h as f32 * 0.5;
    if studio.hover == Some(Hit::TabNew) {
        draw_circle(dst, nx, ny, lay.tab_new.h as f32 * 0.5, close_hover_bg);
    }
    icon::draw(dst, Icon::Plus, nx, ny, lay.tab_new.h as f32 * 0.65, p.icon);

    // 右上角窗口控制按钮（最小化 / 最大化 / 关闭，Chrome 无原生标题栏样式）
    draw_win_caption_btns(dst, lay, studio.hover, p, close_hover_bg, s);
}

fn draw_hamburger_btn(dst: &mut Pixmap, r: SelRect, hovered: bool, p: &Palette, hover_bg: [u8; 4], s: f32) {
    if hovered {
        fill_rect(dst, r, hover_bg);
    }
    let lw = (14.0 * s).round() as i32;
    let lh = (1.6 * s).round().max(1.0) as i32;
    let lx = r.x + (r.w - lw) / 2;
    let cy = r.y + r.h / 2;
    let gap = (4.5 * s).round() as i32;
    for dy in [-gap, 0, gap] {
        fill_rect(
            dst,
            SelRect {
                x: lx,
                y: cy + dy - lh / 2,
                w: lw,
                h: lh,
            },
            p.icon,
        );
    }
}

fn draw_win_caption_btns(dst: &mut Pixmap, lay: &Layout, hover: Option<Hit>, p: &Palette, hover_bg: [u8; 4], s: f32) {
    // 最小化 '─'
    if hover == Some(Hit::WinMin) {
        fill_rect(dst, lay.win_min, hover_bg);
    }
    let mw = (10.0 * s).round() as i32;
    fill_rect(
        dst,
        SelRect {
            x: lay.win_min.x + (lay.win_min.w - mw) / 2,
            y: lay.win_min.y + lay.win_min.h / 2,
            w: mw,
            h: (1.5 * s).round().max(1.0) as i32,
        },
        p.icon,
    );

    // 最大化/还原 '□'
    if hover == Some(Hit::WinMax) {
        fill_rect(dst, lay.win_max, hover_bg);
    }
    let bw = (9.5 * s).round();
    let bx = lay.win_max.x as f32 + (lay.win_max.w as f32 - bw) * 0.5;
    let by = lay.win_max.y as f32 + (lay.win_max.h as f32 - bw) * 0.5;
    if let Some(rect) = Rect::from_xywh(bx, by, bw, bw) {
        let mut pb = PathBuilder::new();
        pb.push_rect(rect);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(p.icon[0], p.icon[1], p.icon[2], p.icon[3]);
            let stroke = tiny_skia::Stroke {
                width: (1.4 * s).max(1.0),
                ..Default::default()
            };
            dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    // 关闭 '×'（悬停时 Win11 经典红色高亮）
    let ch = hover == Some(Hit::WinClose);
    if ch {
        fill_rect(dst, lay.win_close, [232, 17, 35, 255]);
    }
    let cc = if ch { [255, 255, 255, 255] } else { p.icon };
    icon::draw(
        dst,
        Icon::Cross,
        lay.win_close.x as f32 + lay.win_close.w as f32 * 0.5,
        lay.win_close.y as f32 + lay.win_close.h as f32 * 0.5,
        (13.0 * s).round(),
        cc,
    );
}

/// Chrome 激活标签标志性轮廓：顶部圆角 + 左右底角向外平滑凹弧。
fn draw_active_tab_shape(dst: &mut Pixmap, tr: SelRect, r: f32, fill: [u8; 4]) {
    let x0 = tr.x as f32;
    let y0 = tr.y as f32;
    let x1 = (tr.x + tr.w) as f32;
    let y1 = (tr.y + tr.h) as f32;
    let r = r.min((x1 - x0) * 0.25).min((y1 - y0) * 0.4);
    let mut pb = PathBuilder::new();
    // 从左下外展肩角起点出发，顺时针闭合
    pb.move_to(x0 - r, y1);
    pb.quad_to(x0, y1, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.quad_to(x0, y0, x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.quad_to(x1, y0, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 + r, y1);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(fill[0], fill[1], fill[2], fill[3]);
        paint.anti_alias = true;
        dst.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_circle(dst: &mut Pixmap, cx: f32, cy: f32, radius: f32, c: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
        paint.anti_alias = true;
        dst.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn ui_font(size: f32) -> FontSpec {
    let fam: std::sync::Arc<str> = std::sync::Arc::from(Lang::ui_family(crate::i18n::current()));
    FontSpec::from_parts(&fam, size, false, false)
}

fn ellipsize(s: &str, font: &FontSpec, max_w: f32) -> String {
    if text::measure(s, font).0 <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut cand = out.clone();
        cand.push(ch);
        cand.push('…');
        if text::measure(&cand, font).0 > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

fn fill_rect(dst: &mut Pixmap, r: SelRect, c: [u8; 4]) {
    if let Some(rect) = Rect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], c[3]));
        dst.fill_rect(rect, &paint, Transform::identity(), None);
    }
}
