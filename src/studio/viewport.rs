// SPDX-License-Identifier: GPL-3.0-only
//! 画布视口坐标换算与渲染（STUDIO-1）：
//! - 屏幕坐标 ↔ 画布像素坐标双向换算；
//! - 适应窗口缩放与以鼠标为锚点的平滑缩放；
//! - 工作区背景、画布投影、透明棋盘格、底图 + 矢量标注合成、选中框与 8 向手柄绘制。

use tiny_skia::{Color, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, StrokeDash, Transform};

use crate::editor::{Bounds, Object, Point};
use crate::overlay::geometry::SelRect;
use crate::render;
use crate::theme::Palette;

use super::tab::Tab;

pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 8.0;
/// 8 向缩放手柄在屏幕上的半径（基准像素）。
pub const HANDLE_R_BASE: f32 = 4.5;

/// 视口中画布的屏幕矩形 `(left, top, width, height)`。
pub fn canvas_rect(view: SelRect, img_w: u32, img_h: u32, zoom: f32, pan: (f32, f32)) -> (f32, f32, f32, f32) {
    let cw = img_w as f32 * zoom;
    let ch = img_h as f32 * zoom;
    let cx = view.x as f32 + view.w as f32 * 0.5 + pan.0;
    let cy = view.y as f32 + view.h as f32 * 0.5 + pan.1;
    (cx - cw * 0.5, cy - ch * 0.5, cw, ch)
}

/// 窗口客户区坐标 → 画布像素坐标。
pub fn screen_to_canvas(view: SelRect, img_w: u32, img_h: u32, zoom: f32, pan: (f32, f32), sx: f32, sy: f32) -> Point {
    let (l, t, _, _) = canvas_rect(view, img_w, img_h, zoom, pan);
    Point::new((sx - l) / zoom, (sy - t) / zoom)
}

/// 画布像素坐标 → 窗口客户区坐标。
pub fn canvas_to_screen(view: SelRect, img_w: u32, img_h: u32, zoom: f32, pan: (f32, f32), p: Point) -> (f32, f32) {
    let (l, t, _, _) = canvas_rect(view, img_w, img_h, zoom, pan);
    (l + p.x * zoom, t + p.y * zoom)
}

/// 计算「适应视口」的缩放比例（大图缩小至留 32px 边距，小图保持 100% 不硬放大）。
pub fn fit_zoom(view: SelRect, img_w: u32, img_h: u32, pad: f32) -> f32 {
    if img_w == 0 || img_h == 0 || view.w <= 0 || view.h <= 0 {
        return 1.0;
    }
    let avail_w = (view.w as f32 - pad * 2.0).max(32.0);
    let avail_h = (view.h as f32 - pad * 2.0).max(32.0);
    (avail_w / img_w as f32)
        .min(avail_h / img_h as f32)
        .min(1.0)
        .clamp(ZOOM_MIN, ZOOM_MAX)
}

/// 以屏幕点 `(anchor_x, anchor_y)` 为不动点进行缩放，返回新的 `(zoom, pan)`。
pub fn zoom_at(
    view: SelRect,
    img_w: u32,
    img_h: u32,
    zoom: f32,
    pan: (f32, f32),
    anchor: (f32, f32),
    next_zoom: f32,
) -> (f32, (f32, f32)) {
    let nz = next_zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    if (nz - zoom).abs() < 1e-5 {
        return (zoom, pan);
    }
    let pt = screen_to_canvas(view, img_w, img_h, zoom, pan, anchor.0, anchor.1);
    let (nl, nt, _, _) = canvas_rect(view, img_w, img_h, nz, (0.0, 0.0));
    let new_pan = (anchor.0 - (nl + pt.x * nz), anchor.1 - (nt + pt.y * nz));
    (nz, new_pan)
}

/// 渲染视口区域：工作区底色 → 投影 → 棋盘格 → 合成画布 → 选中对象装饰。
/// 注意：外壳 UI 随后绘制在视口上方，天然遮盖越界像素，故不再每帧分配整窗 `Mask`。
/// `interactive` 为真时（拖拽平移 / 拖拽慢速特效）使用 `Nearest` 采样以保证高帧率，松手立即恢复 `Bilinear`。
#[allow(clippy::too_many_arguments)]
pub fn render_viewport(
    dst: &mut Pixmap,
    view: SelRect,
    tab: &mut Tab,
    draft: Option<&Object>,
    skip: Option<usize>,
    p: &Palette,
    scale: f32,
    interactive: bool,
    draw_selection: bool,
) {
    // 1) 工作区底色（比工具栏略暗/沉稳，突出画布边界）
    let dark = p.bg[0] < 128;
    let ws = if dark { [22, 22, 24, 255] } else { [228, 230, 235, 255] };
    fill_rect_rgba(dst, view.x as f32, view.y as f32, view.w as f32, view.h as f32, ws);

    let (l, t, cw, ch) = canvas_rect(view, tab.width(), tab.height(), tab.zoom, tab.pan);
    // 2) 画布柔和投影
    let sh = (6.0 * scale).round();
    fill_rect_rgba(
        dst,
        l + sh * 0.4,
        t + sh * 0.6,
        cw,
        ch,
        [0, 0, 0, if dark { 90 } else { 40 }],
    );

    // 3) 透明棋盘格（裁剪到视口 ∩ 画布）
    draw_checkerboard(dst, view, (l, t, cw, ch), (8.0 * scale).round().max(4.0) as i32);

    // 4) 合成画布：无草稿/隐藏对象时直接读 `baked_ref()` 缓存（零克隆、零重绘）
    let quality = if interactive || tab.zoom >= 2.0 {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    };
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality,
    };
    let xform = Transform::from_translate(l, t).pre_scale(tab.zoom, tab.zoom);
    if draft.is_none() && skip.is_none() {
        let composed = tab.baked_ref();
        dst.draw_pixmap(0, 0, composed.as_ref(), &paint, xform, None);
    } else if skip.is_some() {
        // 真正跳过被拖拽 / 正在编辑的对象，从原始底图合成其余对象作为静态背景层
        let mut composed = tab.history.base().clone();
        let clip = (0, 0, composed.width() as i32, composed.height() as i32);
        render::draw_objects(&mut composed, tab.history.objects(), draft, skip, clip);
        dst.draw_pixmap(0, 0, composed.as_ref(), &paint, xform, None);
    } else {
        let mut composed = tab.baked_ref().clone();
        let clip = (0, 0, composed.width() as i32, composed.height() as i32);
        if let Some(d) = draft {
            render::draw_objects(&mut composed, &[], Some(d), None, clip);
        }
        dst.draw_pixmap(0, 0, composed.as_ref(), &paint, xform, None);
    }

    // 5) 画布 1px 细边框
    stroke_rect_rgba(dst, l, t, cw, ch, 1.0, p.border);

    // 6) 选中对象的外框与 8 向手柄 + 曲线箭头贝塞尔控制柄（1:1 对齐 AirSnip 覆盖层）
    if draw_selection {
        render_selection_decorations(dst, view, tab, p, scale);
    }
}

/// 单独绘制当前选中对象的虚线包围框、8 向缩放手柄与曲线箭头控制柄（供高速拖拽层叠加复用）。
pub fn render_selection_decorations(dst: &mut Pixmap, view: SelRect, tab: &Tab, p: &Palette, scale: f32) {
    if let Some(obj) = tab.selected_object() {
        draw_selection_frame(dst, view, tab, obj.bounds(), p, scale);
        if let crate::editor::Kind::Arrow { from, c1, c2, to } = obj.kind {
            draw_arrow_ctrl_handles(dst, view, tab, from, c1, c2, to, scale);
        }
    }
}

/// 画布 8 向缩放手柄坐标（顺时针：0=左上, 1=上中, 2=右上, 3=右中, 4=右下, 5=下中, 6=左下, 7=左中）。
fn canvas_handle_pts(view: SelRect, tab: &Tab) -> [(f32, f32); 8] {
    let (l, t, cw, ch) = canvas_rect(view, tab.width(), tab.height(), tab.zoom, tab.pan);
    let r = l + cw;
    let b = t + ch;
    let mx = l + cw * 0.5;
    let my = t + ch * 0.5;
    [(l, t), (mx, t), (r, t), (r, my), (r, b), (mx, b), (l, b), (l, my)]
}

/// 命中测试画布 8 向缩放手柄（返回 0..8 索引，与 `handle_cursor` 一致）。
pub fn hit_canvas_handle(view: SelRect, tab: &Tab, sx: f32, sy: f32, scale: f32) -> Option<usize> {
    let tol = (8.0 * scale).max(7.0);
    for (i, (hx, hy)) in canvas_handle_pts(view, tab).into_iter().enumerate() {
        if (sx - hx).abs() <= tol && (sy - hy).abs() <= tol {
            return Some(i);
        }
    }
    None
}

/// 在画布四边中点与四角绘制精致的 8 向画布尺寸调节手柄（移动态且未选中对象时可见）。
pub fn draw_canvas_handles(dst: &mut Pixmap, view: SelRect, tab: &Tab, p: &Palette, scale: f32) {
    let r = (3.8 * scale).max(3.0);
    for (hx, hy) in canvas_handle_pts(view, tab) {
        fill_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, [255, 255, 255, 255]);
        stroke_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, (1.3 * scale).max(1.0), p.accent);
    }
}

/// 绘制拖动画布四边尺寸时的虚线预览框与目标像素尺寸标签。
#[allow(clippy::too_many_arguments)]
pub fn render_canvas_resize_preview(
    dst: &mut Pixmap,
    view: SelRect,
    tab: &Tab,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    p: &Palette,
    scale: f32,
) {
    let (l, t, _, _) = canvas_rect(view, tab.width(), tab.height(), tab.zoom, tab.pan);
    let sx0 = l + x0 as f32 * tab.zoom;
    let sy0 = t + y0 as f32 * tab.zoom;
    let nw = ((x1 - x0).max(1) as f32 * tab.zoom).max(2.0);
    let nh = ((y1 - y0).max(1) as f32 * tab.zoom).max(2.0);
    if let Some(rect) = Rect::from_xywh(sx0, sy0, nw, nh) {
        let mut pb = PathBuilder::new();
        pb.push_rect(rect);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(p.accent[0], p.accent[1], p.accent[2], 235);
            let stroke = Stroke {
                width: (1.8 * scale).max(1.2),
                dash: StrokeDash::new(vec![5.0 * scale, 3.0 * scale], 0.0),
                ..Default::default()
            };
            dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    let label = format!("{} × {}", (x1 - x0).max(1), (y1 - y0).max(1));
    let spec = crate::render::text::FontSpec::new(12.0 * scale);
    let (tw, th) = crate::render::text::measure(&label, &spec);
    let pw = tw + 12.0 * scale;
    let ph = th + 6.0 * scale;
    let px = (sx0 + nw - pw).clamp(view.x as f32 + 6.0, (view.x + view.w) as f32 - pw - 6.0);
    let py = (sy0 + nh + 6.0 * scale).clamp(view.y as f32 + 6.0, (view.y + view.h) as f32 - ph - 6.0);
    fill_rect_rgba(dst, px, py, pw, ph, [24, 24, 28, 220]);
    crate::render::text::draw(
        dst,
        Point::new(px + 6.0 * scale, py + 3.0 * scale),
        &label,
        &spec,
        [255, 255, 255, 255],
        Transform::identity(),
    );
}

fn draw_arrow_ctrl_handles(
    dst: &mut Pixmap,
    view: SelRect,
    tab: &Tab,
    from: Point,
    c1: Point,
    c2: Point,
    to: Point,
    scale: f32,
) {
    let to_scr = |pt: Point| canvas_to_screen(view, tab.width(), tab.height(), tab.zoom, tab.pan, pt);
    let (f, p1, p2, t) = (to_scr(from), to_scr(c1), to_scr(c2), to_scr(to));
    let mut pb = PathBuilder::new();
    pb.move_to(f.0, f.1);
    pb.line_to(p1.0, p1.1);
    pb.move_to(t.0, t.1);
    pb.line_to(p2.0, p2.1);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(16, 185, 129, 200);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.2 * scale).max(1.0),
            dash: StrokeDash::new(vec![3.0 * scale, 3.0 * scale], 0.0),
            ..Default::default()
        };
        dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    let r = (5.0 * scale).max(4.0);
    for (hx, hy) in [p1, p2] {
        if let Some(circle) = PathBuilder::from_circle(hx, hy, r) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(16, 185, 129, 255);
            paint.anti_alias = true;
            dst.fill_path(
                &circle,
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

/// 绘制裁剪选区遮罩与高亮边框（STUDIO-2）。
pub fn render_crop_overlay(dst: &mut Pixmap, view: SelRect, tab: &Tab, crop: (Point, Point), p: &Palette, scale: f32) {
    let (l, t, cw, ch) = canvas_rect(view, tab.width(), tab.height(), tab.zoom, tab.pan);
    let (x0, y0) = canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(crop.0.x.min(crop.1.x), crop.0.y.min(crop.1.y)),
    );
    let (x1, y1) = canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(crop.0.x.max(crop.1.x), crop.0.y.max(crop.1.y)),
    );
    let dim = [0, 0, 0, 120];
    fill_rect_rgba(dst, l, t, cw, (y0 - t).max(0.0), dim);
    fill_rect_rgba(dst, l, y1, cw, (t + ch - y1).max(0.0), dim);
    fill_rect_rgba(dst, l, y0, (x0 - l).max(0.0), (y1 - y0).max(0.0), dim);
    fill_rect_rgba(dst, x1, y0, (l + cw - x1).max(0.0), (y1 - y0).max(0.0), dim);
    stroke_rect_rgba(
        dst,
        x0,
        y0,
        (x1 - x0).max(1.0),
        (y1 - y0).max(1.0),
        (2.0 * scale).max(1.5),
        p.accent,
    );
    // 8 向裁剪边框手柄（支持拖动边框直接调整裁剪区域）
    let r = (HANDLE_R_BASE + 0.5) * scale;
    let mx = (x0 + x1) * 0.5;
    let my = (y0 + y1) * 0.5;
    for (hx, hy) in [
        (x0, y0),
        (mx, y0),
        (x1, y0),
        (x1, my),
        (x1, y1),
        (mx, y1),
        (x0, y1),
        (x0, my),
    ] {
        fill_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, [255, 255, 255, 255]);
        stroke_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, (1.5 * scale).max(1.0), p.accent);
    }
}

fn draw_selection_frame(dst: &mut Pixmap, view: SelRect, tab: &Tab, b: Bounds, p: &Palette, scale: f32) {
    let (x0, y0) = canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(b.x0, b.y0),
    );
    let (x1, y1) = canvas_to_screen(
        view,
        tab.width(),
        tab.height(),
        tab.zoom,
        tab.pan,
        Point::new(b.x1, b.y1),
    );
    let mut pb = PathBuilder::new();
    if let Some(r) = Rect::from_ltrb(x0, y0, x1, y1) {
        pb.push_rect(r);
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(p.accent[0], p.accent[1], p.accent[2], 230);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: (1.5 * scale).max(1.0),
            dash: StrokeDash::new(vec![4.0 * scale, 3.0 * scale], 0.0),
            ..Default::default()
        };
        dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    let r = HANDLE_R_BASE * scale;
    let mx = (x0 + x1) * 0.5;
    let my = (y0 + y1) * 0.5;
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
    for (hx, hy) in pts {
        fill_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, [255, 255, 255, 255]);
        stroke_rect_rgba(dst, hx - r, hy - r, r * 2.0, r * 2.0, (1.5 * scale).max(1.0), p.accent);
    }
}

fn draw_checkerboard(dst: &mut Pixmap, view: SelRect, canvas: (f32, f32, f32, f32), cell: i32) {
    let x0 = (canvas.0.floor() as i32).max(view.x).max(0);
    let y0 = (canvas.1.floor() as i32).max(view.y).max(0);
    let x1 = ((canvas.0 + canvas.2).ceil() as i32)
        .min(view.x + view.w)
        .min(dst.width() as i32);
    let y1 = ((canvas.1 + canvas.3).ceil() as i32)
        .min(view.y + view.h)
        .min(dst.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let w = dst.width() as usize;
    let data = dst.data_mut();
    for y in y0..y1 {
        let cy = (y - y0) / cell;
        let row = y as usize * w;
        for x in x0..x1 {
            let v: u8 = if ((x - x0) / cell + cy) % 2 == 0 { 242 } else { 214 };
            let off = (row + x as usize) * 4;
            data[off] = v;
            data[off + 1] = v;
            data[off + 2] = v;
            data[off + 3] = 255;
        }
    }
}

fn fill_rect_rgba(dst: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: [u8; 4]) {
    let Some(r) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(c[0], c[1], c[2], c[3]));
    dst.fill_rect(r, &paint, Transform::identity(), None);
}

fn stroke_rect_rgba(dst: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, width: f32, c: [u8; 4]) {
    let Some(r) = Rect::from_xywh(x, y, w, h) else {
        return;
    };
    let mut pb = PathBuilder::new();
    pb.push_rect(r);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
        let stroke = Stroke {
            width,
            ..Default::default()
        };
        dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_canvas_roundtrip() {
        let view = SelRect {
            x: 0,
            y: 100,
            w: 800,
            h: 600,
        };
        let p = Point::new(123.5, 456.25);
        let (sx, sy) = canvas_to_screen(view, 400, 300, 1.5, (20.0, -10.0), p);
        let back = screen_to_canvas(view, 400, 300, 1.5, (20.0, -10.0), sx, sy);
        assert!((back.x - p.x).abs() < 1e-3 && (back.y - p.y).abs() < 1e-3);
    }

    #[test]
    fn zoom_at_keeps_anchor_fixed() {
        let view = SelRect {
            x: 0,
            y: 80,
            w: 1000,
            h: 700,
        };
        let anchor = (350.0, 260.0);
        let before = screen_to_canvas(view, 800, 600, 1.0, (0.0, 0.0), anchor.0, anchor.1);
        let (nz, npan) = zoom_at(view, 800, 600, 1.0, (0.0, 0.0), anchor, 2.0);
        let after = screen_to_canvas(view, 800, 600, nz, npan, anchor.0, anchor.1);
        assert!((after.x - before.x).abs() < 1e-3 && (after.y - before.y).abs() < 1e-3);
    }

    #[test]
    fn fit_zoom_scales_down_large_and_caps_small_at_100() {
        let view = SelRect {
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        };
        assert!((fit_zoom(view, 400, 300, 20.0) - 1.0).abs() < 1e-4);
        assert!(fit_zoom(view, 3200, 2400, 20.0) < 0.3);
    }
}
