// SPDX-License-Identifier: GPL-3.0-only
//! 屏幕白板底部悬浮工具栏布局、第二行上下文参数条、悬浮提示气泡与绘制（WB-2）。

use tiny_skia::{Paint, PathBuilder, Pixmap, Rect, Stroke, StrokeDash, Transform};

use crate::editor::{LineStyle, Point, Tool};
use crate::i18n::{OverlayKey as O, StudioKey as K};
use crate::overlay::geometry::{SelRect, in_rect};
use crate::overlay::shape::rounded_rect;
use crate::render::icon::{self, Icon};
use crate::render::text::{self, FontSpec};
use crate::theme::Palette;

use super::{BoardBg, Whiteboard};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WbCmd {
    Tool(Tool),
    Color(usize),
    WidthDec,
    WidthInc,
    Bg(BoardBg),
    Undo,
    Redo,
    Clear,
    ToStudio,
    Copy,
    Save,
    Close,
    // 第二行上下文参数（对齐快捷编辑）
    FontPick,
    ToggleBold,
    ToggleItalic,
    FontDec,
    FontInc,
    ToggleFill,
    CycleLineStyle,
}

pub(super) struct BarLayout {
    pub bar: SelRect,
    pub row2: Option<SelRect>,
    pub items: Vec<(SelRect, WbCmd)>,
    pub dividers: Vec<i32>,
    pub width_val: SelRect,
    pub font_val: Option<SelRect>,
}

impl BarLayout {
    pub fn hit(&self, x: i32, y: i32) -> Option<WbCmd> {
        let in_main = in_rect(self.bar, x, y);
        let in_r2 = self.row2.is_some_and(|r| in_rect(r, x, y));
        if !in_main && !in_r2 {
            return None;
        }
        self.items.iter().find_map(|&(r, c)| in_rect(r, x, y).then_some(c))
    }

    pub fn repaint_rect(&self, s: f32) -> SelRect {
        let tip_h = (36.0 * s).round() as i32;
        let top = self.row2.map_or(self.bar.y, |r| r.y) - tip_h;
        let bottom = self.bar.y + self.bar.h + (4.0 * s) as i32;
        SelRect {
            x: (self.bar.x - (40.0 * s) as i32).max(0),
            y: top.max(0),
            w: self.bar.w + (80.0 * s) as i32,
            h: (bottom - top.max(0)).max(1),
        }
    }
}

pub(super) fn layout_bar(screen_w: i32, screen_h: i32, tool: Tool, s: f32) -> BarLayout {
    let px = |v: f32| (v * s).round() as i32;
    let btn = px(28.0);
    let sw = px(20.0);
    let gap = px(4.0);
    let pad = px(8.0);
    let bar_h = px(42.0);
    let mut items = Vec::with_capacity(34);
    let mut dividers = Vec::new();
    let mut x = pad;
    let by = (bar_h - btn) / 2;
    let sy = (bar_h - sw) / 2;

    for t in [
        Tool::Freehand,
        Tool::Highlight,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Text,
    ] {
        items.push((
            SelRect {
                x,
                y: by,
                w: btn,
                h: btn,
            },
            WbCmd::Tool(t),
        ));
        x += btn + gap;
    }
    x += px(2.0);
    dividers.push(x);
    x += px(6.0);

    for i in 0..6 {
        items.push((SelRect { x, y: sy, w: sw, h: sw }, WbCmd::Color(i)));
        x += sw + gap;
    }
    x += px(2.0);
    items.push((
        SelRect {
            x,
            y: by,
            w: px(22.0),
            h: btn,
        },
        WbCmd::WidthDec,
    ));
    x += px(22.0);
    let width_val = SelRect {
        x,
        y: by,
        w: px(26.0),
        h: btn,
    };
    x += px(26.0);
    items.push((
        SelRect {
            x,
            y: by,
            w: px(22.0),
            h: btn,
        },
        WbCmd::WidthInc,
    ));
    x += px(22.0) + gap;

    x += px(2.0);
    dividers.push(x);
    x += px(6.0);

    for bg in [BoardBg::Screen, BoardBg::White, BoardBg::Dark] {
        items.push((
            SelRect {
                x,
                y: by,
                w: px(42.0),
                h: btn,
            },
            WbCmd::Bg(bg),
        ));
        x += px(42.0) + gap;
    }
    x += px(2.0);
    dividers.push(x);
    x += px(6.0);

    for cmd in [WbCmd::Undo, WbCmd::Redo, WbCmd::Clear] {
        items.push((
            SelRect {
                x,
                y: by,
                w: btn,
                h: btn,
            },
            cmd,
        ));
        x += btn + gap;
    }
    x += px(2.0);
    dividers.push(x);
    x += px(6.0);

    for cmd in [WbCmd::ToStudio, WbCmd::Copy, WbCmd::Save, WbCmd::Close] {
        items.push((
            SelRect {
                x,
                y: by,
                w: btn,
                h: btn,
            },
            cmd,
        ));
        x += btn + gap;
    }

    let bar_w = x - gap + pad;
    let bx = (screen_w - bar_w) / 2;
    let by0 = (screen_h - bar_h - px(24.0)).max(8);
    for (r, _) in &mut items {
        r.x += bx;
        r.y += by0;
    }
    for d in &mut dividers {
        *d += bx;
    }
    let width_val = SelRect {
        x: width_val.x + bx,
        y: width_val.y + by0,
        w: width_val.w,
        h: width_val.h,
    };

    // 第二行上下文参数条（位于主栏正上方，对齐快捷编辑工具栏）
    let mut row2 = None;
    let mut font_val = None;
    let r2_h = px(34.0);
    let r2_y = by0 - r2_h - px(6.0);
    let r2_by = r2_y + (r2_h - px(24.0)) / 2;
    let b2 = px(24.0);
    if tool == Tool::Text {
        let mut r2_items = Vec::new();
        let mut rx = pad;
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: px(124.0),
                h: b2,
            },
            WbCmd::FontPick,
        ));
        rx += px(124.0) + gap;
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: b2,
                h: b2,
            },
            WbCmd::ToggleBold,
        ));
        rx += b2 + gap;
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: b2,
                h: b2,
            },
            WbCmd::ToggleItalic,
        ));
        rx += b2 + px(8.0);
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: b2,
                h: b2,
            },
            WbCmd::FontDec,
        ));
        rx += b2;
        let fv = SelRect {
            x: rx,
            y: r2_by,
            w: px(32.0),
            h: b2,
        };
        rx += px(32.0);
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: b2,
                h: b2,
            },
            WbCmd::FontInc,
        ));
        rx += b2 + pad;
        let r2_x = bx;
        for (r, c) in r2_items {
            items.push((
                SelRect {
                    x: r.x + r2_x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                },
                c,
            ));
        }
        font_val = Some(SelRect {
            x: fv.x + r2_x,
            y: fv.y,
            w: fv.w,
            h: fv.h,
        });
        row2 = Some(SelRect {
            x: r2_x,
            y: r2_y,
            w: rx,
            h: r2_h,
        });
    } else if matches!(
        tool,
        Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Line | Tool::Freehand
    ) {
        let mut r2_items = Vec::new();
        let mut rx = pad;
        if matches!(tool, Tool::Rect | Tool::Ellipse) {
            r2_items.push((
                SelRect {
                    x: rx,
                    y: r2_by,
                    w: b2,
                    h: b2,
                },
                WbCmd::ToggleFill,
            ));
            rx += b2 + gap;
        }
        r2_items.push((
            SelRect {
                x: rx,
                y: r2_by,
                w: px(42.0),
                h: b2,
            },
            WbCmd::CycleLineStyle,
        ));
        rx += px(42.0) + pad;
        let r2_x = bx;
        for (r, c) in r2_items {
            items.push((
                SelRect {
                    x: r.x + r2_x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                },
                c,
            ));
        }
        row2 = Some(SelRect {
            x: r2_x,
            y: r2_y,
            w: rx,
            h: r2_h,
        });
    }

    BarLayout {
        bar: SelRect {
            x: bx,
            y: by0,
            w: bar_w,
            h: bar_h,
        },
        row2,
        items,
        dividers,
        width_val,
        font_val,
    }
}

pub(super) fn render_bar(dst: &mut Pixmap, lay: &BarLayout, wb: &Whiteboard, p: &Palette, s: f32) {
    rounded_rect(dst, lay.bar, 10.0 * s, [p.bg[0], p.bg[1], p.bg[2], 246], Some(p.border));
    if let Some(r2) = lay.row2 {
        rounded_rect(dst, r2, 8.0 * s, [p.bg[0], p.bg[1], p.bg[2], 246], Some(p.border));
    }
    for &dx in &lay.dividers {
        let r = SelRect {
            x: dx,
            y: lay.bar.y + (9.0 * s) as i32,
            w: 1,
            h: lay.bar.h - (18.0 * s) as i32,
        };
        rounded_rect(dst, r, 0.0, p.divider, None);
    }
    let font = FontSpec::new(11.5 * s);
    draw_centered(dst, lay.width_val, &format!("{}", wb.stroke_w as i32), &font, p.text);
    if let Some(fv) = lay.font_val {
        draw_centered(dst, fv, &format!("{}", wb.font_size as i32), &font, p.text);
    }

    for &(r, cmd) in &lay.items {
        let active = match cmd {
            WbCmd::Tool(t) => wb.tool == t,
            WbCmd::Bg(bg) => wb.bg_mode == bg,
            WbCmd::ToggleBold => wb.bold,
            WbCmd::ToggleItalic => wb.italic,
            WbCmd::ToggleFill => wb.filled,
            _ => false,
        };
        let hovered = wb.hover == Some(cmd);
        if active {
            rounded_rect(dst, r, 6.0 * s, p.accent_soft, Some(p.accent));
        } else if hovered {
            rounded_rect(dst, r, 6.0 * s, p.row_hover, None);
        }
        match cmd {
            WbCmd::Color(i) => {
                let c = wb.swatch_color(i);
                rounded_rect(
                    dst,
                    r,
                    4.0 * s,
                    c,
                    Some(if wb.color_idx == i { p.accent } else { p.swatch_border }),
                );
            }
            WbCmd::WidthDec | WbCmd::FontDec => draw_centered(dst, r, "−", &font, p.text),
            WbCmd::WidthInc | WbCmd::FontInc => draw_centered(dst, r, "+", &font, p.text),
            WbCmd::Bg(BoardBg::Screen) => draw_centered(dst, r, "屏幕", &font, if active { p.accent } else { p.text }),
            WbCmd::Bg(BoardBg::White) => draw_centered(dst, r, "白板", &font, if active { p.accent } else { p.text }),
            WbCmd::Bg(BoardBg::Dark) => draw_centered(dst, r, "黑板", &font, if active { p.accent } else { p.text }),
            WbCmd::Close => draw_centered(dst, r, "✕", &font, p.text),
            WbCmd::FontPick => {
                rounded_rect(dst, r, 4.0 * s, [0, 0, 0, 0], Some(p.border));
                draw_centered(dst, r, &format!("{} ▾", wb.font_family), &font, p.text);
            }
            WbCmd::CycleLineStyle => draw_line_sample(dst, r, wb.line_style, p.icon, s),
            _ => {
                if let Some(ic) = icon_of(cmd) {
                    let col = if active { p.accent } else { p.icon };
                    icon::draw(
                        dst,
                        ic,
                        r.x as f32 + r.w as f32 * 0.5,
                        r.y as f32 + r.h as f32 * 0.5,
                        r.w.min(r.h) as f32 * 0.78,
                        col,
                    );
                }
            }
        }
    }

    // 悬停文字提示气泡（画在对应按钮正上方）
    if let Some(cmd) = wb.hover
        && let Some(tip) = tip_of(cmd)
        && let Some(&(anchor, _)) = lay.items.iter().find(|(_, c)| *c == cmd)
    {
        let tf = FontSpec::new(11.5 * s);
        let (tw, th) = text::measure(tip, &tf);
        let px = (8.0 * s).round() as i32;
        let py = (4.0 * s).round() as i32;
        let bw = tw.ceil() as i32 + px * 2;
        let bh = th.ceil() as i32 + py * 2;
        let bx = (anchor.x + (anchor.w - bw) / 2).clamp(4, (dst.width() as i32 - bw - 4).max(4));
        let by = (anchor.y - bh - (6.0 * s).round() as i32).max(4);
        let tr = SelRect {
            x: bx,
            y: by,
            w: bw,
            h: bh,
        };
        rounded_rect(dst, tr, 5.0 * s, [p.bg[0], p.bg[1], p.bg[2], 248], Some(p.border));
        draw_centered(dst, tr, tip, &tf, p.text);
    }
}

fn tip_of(cmd: WbCmd) -> Option<&'static str> {
    Some(match cmd {
        WbCmd::Tool(Tool::Freehand) => O::TipToolFreehand.text(),
        WbCmd::Tool(Tool::Highlight) => O::TipToolHighlight.text(),
        WbCmd::Tool(Tool::Arrow) => O::TipToolArrow.text(),
        WbCmd::Tool(Tool::Line) => O::TipToolLine.text(),
        WbCmd::Tool(Tool::Rect) => O::TipToolRect.text(),
        WbCmd::Tool(Tool::Ellipse) => O::TipToolEllipse.text(),
        WbCmd::Tool(Tool::Text) => O::TipToolText.text(),
        WbCmd::Color(_) => crate::i18n::SettingsKey::GroupColors.text(),
        WbCmd::WidthDec => K::TipStrokeDec.text(),
        WbCmd::WidthInc => K::TipStrokeInc.text(),
        WbCmd::Bg(BoardBg::Screen) => "当前屏幕画笔",
        WbCmd::Bg(BoardBg::White) => "纯白白板",
        WbCmd::Bg(BoardBg::Dark) => "深色黑板",
        WbCmd::Undo => O::TipUndo.text(),
        WbCmd::Redo => O::TipRedo.text(),
        WbCmd::Clear => "清屏",
        WbCmd::ToStudio => O::TipStudio.text(),
        WbCmd::Copy => O::TipCopy.text(),
        WbCmd::Save => O::TipSave.text(),
        WbCmd::Close => "退出白板 (Esc)",
        WbCmd::FontPick => "切换字体",
        WbCmd::ToggleBold => "粗体",
        WbCmd::ToggleItalic => "斜体",
        WbCmd::FontDec => "减小字号",
        WbCmd::FontInc => "增大字号",
        WbCmd::ToggleFill => O::TipFill.text(),
        WbCmd::CycleLineStyle => O::TipLineStyle.text(),
        _ => return None,
    })
}

fn draw_line_sample(dst: &mut Pixmap, r: SelRect, style: LineStyle, color: [u8; 4], s: f32) {
    let mut pb = PathBuilder::new();
    let y = r.y as f32 + r.h as f32 * 0.5;
    pb.move_to(r.x as f32 + 5.0 * s, y);
    pb.line_to((r.x + r.w) as f32 - 5.0 * s, y);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        let dash = match style {
            LineStyle::Solid => None,
            LineStyle::Dashed => StrokeDash::new(vec![5.0 * s, 3.0 * s], 0.0),
            LineStyle::DashDot => StrokeDash::new(vec![5.0 * s, 2.5 * s, 1.8 * s, 2.5 * s], 0.0),
        };
        dst.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 2.0 * s,
                dash,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn icon_of(cmd: WbCmd) -> Option<Icon> {
    Some(match cmd {
        WbCmd::Tool(Tool::Freehand) => Icon::Freehand,
        WbCmd::Tool(Tool::Highlight) => Icon::Highlight,
        WbCmd::Tool(Tool::Arrow) => Icon::Arrow,
        WbCmd::Tool(Tool::Line) => Icon::Line,
        WbCmd::Tool(Tool::Rect) => Icon::Rect,
        WbCmd::Tool(Tool::Ellipse) => Icon::Ellipse,
        WbCmd::Tool(Tool::Text) => Icon::Text,
        WbCmd::ToggleBold => Icon::Bold,
        WbCmd::ToggleItalic => Icon::Italic,
        WbCmd::ToggleFill => Icon::Fill,
        WbCmd::Undo => Icon::Undo,
        WbCmd::Redo => Icon::Redo,
        WbCmd::Clear => Icon::Delete,
        WbCmd::ToStudio => Icon::Studio,
        WbCmd::Copy => Icon::Copy,
        WbCmd::Save => Icon::Save,
        _ => return None,
    })
}

fn draw_centered(dst: &mut Pixmap, r: SelRect, s: &str, font: &FontSpec, col: [u8; 4]) {
    let (tw, th) = text::measure(s, font);
    let x = r.x as f32 + (r.w as f32 - tw) * 0.5;
    let y = r.y as f32 + (r.h as f32 - th) * 0.5;
    text::draw(dst, Point::new(x, y), s, font, col, Transform::identity());
}

pub(super) fn draw_inline_box(
    dst: &mut Pixmap,
    pos: Point,
    txt: &str,
    font: &FontSpec,
    col: [u8; 4],
    accent: [u8; 4],
    caret: bool,
    s: f32,
) {
    let (tw, th) = text::measure(txt, font);
    let line_h = th.max(font.size);
    let (bw, bh) = (tw.max(24.0 * s) + 10.0 * s, line_h + 6.0 * s);
    if let Some(rc) = Rect::from_xywh(pos.x - 4.0 * s, pos.y - 3.0 * s, bw, bh) {
        let mut pb = PathBuilder::new();
        pb.push_rect(rc);
        if let Some(path) = pb.finish() {
            let mut p = Paint::default();
            p.set_color_rgba8(accent[0], accent[1], accent[2], 210);
            let st = Stroke {
                width: (1.2 * s).max(1.0),
                dash: StrokeDash::new(vec![4.0 * s, 3.0 * s], 0.0),
                ..Default::default()
            };
            dst.stroke_path(&path, &p, &st, Transform::identity(), None);
        }
    }
    if !txt.is_empty() {
        text::draw(dst, pos, txt, font, col, Transform::identity());
    }
    if caret
        && let Some(cr) = Rect::from_xywh(
            pos.x + tw + 1.0,
            pos.y + 1.0,
            (1.8 * s).max(1.5),
            (line_h - 2.0).max(8.0),
        )
    {
        let mut p = Paint::default();
        p.set_color_rgba8(col[0], col[1], col[2], 255);
        dst.fill_rect(cr, &p, Transform::identity(), None);
    }
}
