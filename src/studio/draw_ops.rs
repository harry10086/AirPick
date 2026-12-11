// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器矢量对象草稿构造与 8 向手柄几何（STUDIO-1）。

use std::sync::Arc;

use crate::editor::{
    Badge, BadgeMark, Bounds, DEFAULT_FONT_FAMILY, Kind, Object, Point, Style, Tool, WaterContent, snap_direction,
    square_corner,
};
use crate::i18n::StudioKey as K;
use crate::overlay::geometry::SelRect;
use crate::render;

use super::tab::Tab;
use super::viewport;

/// 构造拖拽中的标注对象草稿（复用 `editor::Kind` 全套 11 种矢量对象）。
pub(super) fn make_draft(
    tool: Tool,
    start: Point,
    end: Point,
    shift: bool,
    filled: bool,
    rect_rounded: bool,
    badge_mark: BadgeMark,
    number_size: f32,
    blur_radius: f32,
    water_tile: bool,
    water_alpha: f32,
    water_text: &str,
    water_image: Option<&Arc<str>>,
    style: Style,
    existing: &[Object],
) -> Object {
    let end = match tool {
        Tool::Rect | Tool::Ellipse if shift => square_corner(start, end),
        Tool::Line | Tool::Arrow if shift => snap_direction(start, end),
        _ => end,
    };
    let kind = match tool {
        Tool::Rect => Kind::Rect {
            a: start,
            b: end,
            radius: if rect_rounded { 12.0 } else { 0.0 },
            filled,
        },
        Tool::Arrow => Kind::arrow(start, end),
        Tool::Highlight => Kind::Highlight {
            a: start,
            b: end,
            corner: 0.0,
        },
        Tool::Blur => Kind::Blur {
            a: start,
            b: end,
            radius: blur_radius,
            corner: 0.0,
        },
        Tool::Glow => Kind::Glow {
            a: start,
            b: end,
            corner: 0.0,
        },
        Tool::Number => {
            let mark = Badge::create(badge_mark, existing);
            let radius = render::number_radius(number_size, mark);
            Kind::Number {
                center: start,
                tip: end,
                mark,
                font_size: number_size,
                radius,
            }
        }
        Tool::Line => Kind::Line { from: start, to: end },
        Tool::Ellipse => Kind::Ellipse {
            a: start,
            b: end,
            filled,
        },
        Tool::Freehand => Kind::Freehand {
            pts: Arc::new(vec![start, end]),
        },
        Tool::Watermark => {
            let content = match water_image {
                Some(path) => Arc::new(WaterContent::Image { path: path.clone() }),
                None => Arc::new(WaterContent::Text {
                    text: Arc::from(if water_text.is_empty() {
                        K::DefaultWatermark.text()
                    } else {
                        water_text
                    }),
                    font_family: Arc::from(DEFAULT_FONT_FAMILY),
                    bold: false,
                    italic: false,
                }),
            };
            Kind::Watermark {
                a: start,
                b: Point::new(end.x.max(start.x + 80.0), end.y.max(start.y + 32.0)),
                angle: 0.0,
                alpha: water_alpha,
                tile: water_tile,
                tune: crate::editor::water::DEFAULT_TUNE,
                gap: crate::editor::water::TILE_GAP,
                shift: Point::new(0.0, 0.0),
                content,
            }
        }
        Tool::Text => Kind::Rect {
            a: start,
            b: end,
            radius: 0.0,
            filled: false,
        },
    };
    Object { kind, style }
}

/// 判定刚松手的草稿是否为「未拖动的退化点」（避免单击画布误生成白色小方框）。
pub(super) fn is_degenerate_draft(obj: &Object) -> bool {
    match &obj.kind {
        Kind::Number { .. } | Kind::Watermark { .. } | Kind::Text { .. } | Kind::Sticker { .. } => false,
        Kind::Rect { a, b, .. }
        | Kind::Ellipse { a, b, .. }
        | Kind::Highlight { a, b, .. }
        | Kind::Blur { a, b, .. }
        | Kind::Glow { a, b, .. }
        | Kind::Pixelate { a, b, .. } => (b.x - a.x).abs() < 4.0 && (b.y - a.y).abs() < 4.0,
        Kind::Arrow { from, to, .. } | Kind::Line { from, to } => (to.x - from.x).hypot(to.y - from.y) < 4.0,
        Kind::Freehand { pts } => {
            pts.len() < 2 || (pts.len() == 2 && (pts[1].x - pts[0].x).hypot(pts[1].y - pts[0].y) < 3.0)
        }
    }
}

/// 命中测试选中对象的 8 向缩放手柄（屏幕坐标）。
pub(super) fn hit_handle(view: SelRect, tab: &Tab, b: Bounds, sx: f32, sy: f32, scale: f32) -> Option<usize> {
    let (x0, y0) = viewport::canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(b.x0, b.y0),
    );
    let (x1, y1) = viewport::canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(b.x1, b.y1),
    );
    let (mx, my) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let pts = [
        (x0, y0),
        (mx, y0),
        (x1, y0),
        (x1, my),
        (x1, y1),
        (mx, y1),
        (x0, y1),
        (x0, my),
    ];
    let tol = (viewport::HANDLE_R_BASE + 3.0) * scale;
    pts.iter()
        .enumerate()
        .find_map(|(i, &(hx, hy))| ((sx - hx).abs() <= tol && (sy - hy).abs() <= tol).then_some(i))
}

/// 根据拖动的 8 向手柄计算新的包围盒。
pub(super) fn resize_bounds(orig: Bounds, handle: usize, p: Point) -> Bounds {
    let mut b = orig;
    match handle {
        0 => {
            b.x0 = p.x;
            b.y0 = p.y;
        }
        1 => b.y0 = p.y,
        2 => {
            b.x1 = p.x;
            b.y0 = p.y;
        }
        3 => b.x1 = p.x,
        4 => {
            b.x1 = p.x;
            b.y1 = p.y;
        }
        5 => b.y1 = p.y,
        6 => {
            b.x0 = p.x;
            b.y1 = p.y;
        }
        7 => b.x0 = p.x,
        _ => {}
    }
    Bounds {
        x0: b.x0.min(b.x1 - 4.0),
        y0: b.y0.min(b.y1 - 4.0),
        x1: b.x1.max(b.x0 + 4.0),
        y1: b.y1.max(b.y0 + 4.0),
    }
}

/// 弹窗询问是否保存未保存更改（返回 `IDYES` / `IDNO` / `IDCANCEL`）。
pub(super) fn ask_unsaved(
    hwnd: windows::Win32::Foundation::HWND,
    name: &str,
) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_YESNOCANCEL, MessageBoxW};
    use windows::core::PCWSTR;
    let prompt = crate::i18n::fill(K::UnsavedPrompt.text(), &[("name", name)]);
    let title: Vec<u16> = K::WindowTitle.text().encode_utf16().chain([0]).collect();
    let body: Vec<u16> = prompt.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNOCANCEL | MB_ICONWARNING,
        )
    }
}
