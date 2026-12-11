// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器画布鼠标与键盘交互（STUDIO-1）：
//! 缩放（Ctrl+滚轮）、平移（Space+拖拽 / 中键拖拽）、矢量对象创建/选中/移动/缩放/文本内联输入。

use std::sync::Arc;

use crate::editor::{Bounds, Kind, Mode, Object, Point, Tool, WaterContent};
use crate::i18n::StudioKey as K;

use super::draw_ops::{hit_handle, make_draft, resize_bounds};
use super::layout::Hit;
use super::ops;
use super::state::{Drag, ExtraTool, InlineTarget, Studio};
use super::viewport;

/// 鼠标移动触发的最小脏区类型（避免移动鼠标时全窗重绘）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MoveDirty {
    None,
    StatusOnly,
    ChromeAndTip,
    ViewportAndStatus,
}

impl Studio {
    pub fn on_lbutton_down(&mut self, sx: i32, sy: i32, shift: bool) {
        let lay = self.layout();
        let Some(hit) = lay.hit_test(sx, sy) else {
            return;
        };
        match hit {
            Hit::WinMenu => self.open_file_menu(),
            Hit::Tab(i) => {
                self.commit_inline_text();
                if i < self.tabs.len() {
                    self.active = i;
                }
            }
            Hit::TabClose(i) => {
                self.commit_inline_text();
                self.close_tab(i);
            }
            Hit::TabNew => {
                self.commit_inline_text();
                self.new_blank_tab();
            }
            Hit::WinMin => unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE,
                );
            },
            Hit::WinMax => unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{IsZoomed, SW_MAXIMIZE, SW_RESTORE, ShowWindow};
                let _ = ShowWindow(
                    self.hwnd,
                    if IsZoomed(self.hwnd).as_bool() {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
            },
            Hit::WinClose => unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(self.hwnd),
                    windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            },
            Hit::Cmd(cmd) => self.execute(cmd),
            Hit::Canvas => self.on_canvas_down(sx as f32, sy as f32, shift),
        }
    }

    pub fn on_mbutton_down(&mut self, sx: i32, sy: i32) {
        let lay = self.layout();
        if lay.hit_test(sx, sy) == Some(Hit::Canvas)
            && let Some(tab) = self.active_tab()
        {
            self.drag = Some(Drag::Pan {
                start_screen: (sx as f32, sy as f32),
                start_pan: tab.pan,
            });
        }
    }

    pub fn on_lbutton_dblclk(&mut self, sx: i32, sy: i32) {
        let lay = self.layout();
        let hit = lay.hit_test(sx, sy);
        if hit == Some(Hit::Cmd(super::layout::Cmd::Gradient)) {
            self.cycle_gradient();
            return;
        }
        if hit != Some(Hit::Canvas) {
            return;
        }
        enum DblHit {
            Text(usize, Point, String, f32, bool, bool),
            Water(usize),
        }
        let found = self.active_tab().and_then(|tab| {
            let cp = viewport::screen_to_canvas(
                lay.viewport,
                tab.width(),
                tab.height(),
                tab.zoom,
                tab.pan,
                sx as f32,
                sy as f32,
            );
            let tol = 6.0 / tab.zoom;
            tab.objects()
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, obj)| match &obj.kind {
                    Kind::Text {
                        pos,
                        text,
                        font_size,
                        bold,
                        italic,
                        ..
                    } if obj.hit(cp, tol) => Some(DblHit::Text(i, *pos, text.to_string(), *font_size, *bold, *italic)),
                    Kind::Watermark { content, .. }
                        if matches!(content.as_ref(), WaterContent::Text { .. }) && obj.hit(cp, tol) =>
                    {
                        Some(DblHit::Water(i))
                    }
                    _ => None,
                })
        });
        match found {
            Some(DblHit::Text(i, pos, text, font_size, bold, italic)) => {
                (self.font_size, self.bold, self.italic) = (font_size, bold, italic);
                self.start_inline_text(pos, text, InlineTarget::EditText(i));
            }
            Some(DblHit::Water(i)) => {
                if let Some(t) = self.active_tab_mut() {
                    t.selected = Some(i);
                }
                self.begin_edit_selected_watermark();
            }
            None => {}
        }
    }

    /// 鼠标移动：精确返回最小重绘区域（画布移动只刷状态栏，工具栏悬停只刷顶部与气泡）。
    pub(super) fn on_mouse_move(&mut self, sx: i32, sy: i32, shift: bool) -> MoveDirty {
        let lay = self.layout();
        let next_hover = lay.hit_test(sx, sy);
        let hover_changed = next_hover != self.hover;
        self.hover = next_hover;
        let mut status_changed = false;
        if let Some(tab) = self.active_tab() {
            let next_pos = (self.hover == Some(Hit::Canvas)).then(|| {
                let p = viewport::screen_to_canvas(
                    lay.viewport,
                    tab.width(),
                    tab.height(),
                    tab.zoom,
                    tab.pan,
                    sx as f32,
                    sy as f32,
                );
                (p.x.floor() as i32, p.y.floor() as i32)
            });
            if next_pos != self.cursor_canvas {
                self.cursor_canvas = next_pos;
                status_changed = true;
            }
        }
        if self.drag.is_some() {
            self.update_drag(sx as f32, sy as f32, shift);
            return MoveDirty::ViewportAndStatus;
        }
        if hover_changed {
            return MoveDirty::ChromeAndTip;
        }
        if status_changed {
            return MoveDirty::StatusOnly;
        }
        MoveDirty::None
    }

    pub fn on_button_up(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Pan { .. } => {}
            Drag::Crop { start, end } => {
                if (end.x - start.x).abs() >= 4.0 && (end.y - start.y).abs() >= 4.0 {
                    self.crop_rect = Some((start, end));
                } else {
                    self.crop_rect = None;
                }
            }
            Drag::CropResize { .. } | Drag::CropMove { .. } => {}
            Drag::Draw { draft, .. } | Drag::DrawPixelate { draft, .. } => {
                if super::draw_ops::is_degenerate_draft(&draft) {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.selected = None;
                    }
                    return;
                }
                if let Some(tab) = self.active_tab_mut() {
                    tab.history.begin();
                    tab.history.push(draft);
                    tab.selected = Some(tab.history.objects().len() - 1);
                    tab.history.commit(true);
                }
            }
            Drag::MoveObj { index, moved, .. } => {
                enum ClickEdit {
                    Text(Point, String, f32, Arc<str>, bool, bool, bool),
                    Water,
                }
                let click_edit = if !moved {
                    self.active_tab()
                        .and_then(|t| t.objects().get(index))
                        .and_then(|obj| match &obj.kind {
                            Kind::Text {
                                pos,
                                text,
                                font_size,
                                font_family,
                                bold,
                                italic,
                                ..
                            } => Some(ClickEdit::Text(
                                *pos,
                                text.to_string(),
                                *font_size,
                                font_family.clone(),
                                *bold,
                                *italic,
                                obj.style.text_vertical,
                            )),
                            Kind::Watermark { content, .. }
                                if matches!(content.as_ref(), WaterContent::Text { .. }) =>
                            {
                                Some(ClickEdit::Water)
                            }
                            _ => None,
                        })
                } else {
                    None
                };
                if let Some(tab) = self.active_tab_mut() {
                    tab.history.commit(moved);
                }
                match click_edit {
                    Some(ClickEdit::Text(pos, text, font_size, fam, bold, italic, vert)) => {
                        (
                            self.font_size,
                            self.font_family,
                            self.bold,
                            self.italic,
                            self.text_vertical,
                        ) = (font_size, fam, bold, italic, vert);
                        self.start_inline_text(pos, text, InlineTarget::EditText(index));
                    }
                    Some(ClickEdit::Water) => self.begin_edit_selected_watermark(),
                    None => {}
                }
            }
            Drag::ResizeObj { moved, .. } | Drag::ArrowCtrl { moved, .. } => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.history.commit(moved);
                }
            }
            Drag::ResizeCanvas { x0, y0, x1, y1, .. } => {
                let new_w = (x1 - x0).clamp(16, 8192) as u32;
                let new_h = (y1 - y0).clamp(16, 8192) as u32;
                let changed = self
                    .active_tab()
                    .is_some_and(|t| x0 != 0 || y0 != 0 || t.width() != new_w || t.height() != new_h);
                let bg = self.canvas_fill_bg();
                if changed
                    && let Some(pm) = self
                        .active_tab()
                        .and_then(|t| ops::resize_canvas(t.history.base(), x0, y0, new_w, new_h, bg))
                {
                    if let Some(t) = self.active_tab_mut() {
                        let (old_w, old_h) = (t.width() as f32, t.height() as f32);
                        t.history.begin();
                        t.history.replace_base(pm);
                        if x0 != 0 || y0 != 0 {
                            for obj in t.history.objects_mut() {
                                obj.kind.translate(-x0 as f32, -y0 as f32);
                            }
                        }
                        // 补偿中心平移偏移，使原图在屏幕上的视觉位置不跳动
                        t.pan.0 += ((x0 + x1) as f32 - old_w) * 0.5 * t.zoom;
                        t.pan.1 += ((y0 + y1) as f32 - old_h) * 0.5 * t.zoom;
                        t.history.commit(true);
                    }
                    self.show_toast(crate::i18n::fill(
                        K::ToastResized.text(),
                        &[("w", &new_w.to_string()), ("h", &new_h.to_string())],
                    ));
                }
            }
        }
    }

    pub fn on_wheel(&mut self, sx: i32, sy: i32, delta: i16, ctrl: bool, shift: bool) {
        let lay = self.layout();
        if lay.hit_test(sx, sy) != Some(Hit::Canvas) {
            return;
        }
        let steps = delta as f32 / 120.0;
        if ctrl {
            let factor = 1.15_f32.powf(steps);
            if let Some(t) = self.active_tab_mut() {
                let (nz, np) = viewport::zoom_at(
                    lay.viewport,
                    t.width(),
                    t.height(),
                    t.zoom,
                    t.pan,
                    (sx as f32, sy as f32),
                    t.zoom * factor,
                );
                (t.zoom, t.pan, t.fit_pending) = (nz, np, false);
            }
        } else if shift {
            let scale = self.scale;
            if let Some(t) = self.active_tab_mut() {
                t.pan.0 += steps * 48.0 * scale;
            }
        } else if self.context_row() != super::layout::ContextRow::None {
            // 1:1 对齐 AirSnip：画布上滚动滚轮直接微调线宽/字号/模糊/马赛克/水印透明度
            self.step_context_param(steps.signum());
        } else {
            let scale = self.scale;
            if let Some(t) = self.active_tab_mut() {
                t.pan.1 += steps * 48.0 * scale;
            }
        }
    }

    pub fn on_char(&mut self, ch: char) -> bool {
        let Some(ed) = self.inline_text.as_mut() else {
            return false;
        };
        if !ch.is_control() {
            ed.text.push(ch);
            self.caret_visible = true;
            self.sync_ime_pos();
            return true;
        }
        false
    }

    pub fn on_inline_text_key(&mut self, vk: u32, ctrl: bool) -> bool {
        let Some(ed) = self.inline_text.as_mut() else {
            return false;
        };
        match vk {
            0x56 if ctrl => {
                if let Some(txt) = crate::output::read_text_from_clipboard() {
                    let clean: String = txt.chars().filter(|c| !c.is_control() || *c == '\n').collect();
                    ed.text.push_str(&clean);
                    self.caret_visible = true;
                    self.sync_ime_pos();
                }
            }
            0x08 => {
                ed.text.pop();
                self.caret_visible = true;
                self.sync_ime_pos();
            }
            0x0D => self.commit_inline_text(),
            0x1B => self.cancel_inline_text(),
            _ => return false,
        }
        true
    }

    fn on_canvas_down(&mut self, sx: f32, sy: f32, shift: bool) {
        self.commit_inline_text();
        let lay = self.layout();
        let Some(tab) = self.active_tab() else {
            return;
        };
        if self.space_down {
            self.drag = Some(Drag::Pan {
                start_screen: (sx, sy),
                start_pan: tab.pan,
            });
            return;
        }
        let cp = viewport::screen_to_canvas(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, sx, sy);

        // STUDIO-2 扩展工具：裁剪（支持 8 向边框拖拽 + 框内平移 + 自由重画） / 马赛克 / 取色器
        match self.extra_tool {
            ExtraTool::Crop => {
                if let Some((a, b)) = self.crop_rect {
                    let cb = Bounds {
                        x0: a.x.min(b.x),
                        y0: a.y.min(b.y),
                        x1: a.x.max(b.x),
                        y1: a.y.max(b.y),
                    };
                    if let Some(h) = hit_handle(lay.viewport, tab, cb, sx, sy, self.scale) {
                        self.drag = Some(Drag::CropResize {
                            handle: h,
                            orig: (Point::new(cb.x0, cb.y0), Point::new(cb.x1, cb.y1)),
                        });
                        return;
                    }
                    if cp.x >= cb.x0 && cp.x <= cb.x1 && cp.y >= cb.y0 && cp.y <= cb.y1 {
                        self.drag = Some(Drag::CropMove { last: cp });
                        return;
                    }
                }
                self.crop_rect = Some((cp, cp));
                self.drag = Some(Drag::Crop { start: cp, end: cp });
                return;
            }
            ExtraTool::Pixelate => {
                let draft = Object {
                    kind: Kind::Pixelate {
                        a: cp,
                        b: cp,
                        block: self.mosaic_block,
                        corner: 0.0,
                    },
                    style: self.current_style(),
                };
                self.drag = Some(Drag::DrawPixelate { start: cp, draft });
                return;
            }
            ExtraTool::Eyedropper => {
                let baked = tab.bake();
                if let Some(col) = ops::sample_pixel(&baked, cp.x.floor() as i32, cp.y.floor() as i32) {
                    let hex = format!("#{:02X}{:02X}{:02X}", col[0], col[1], col[2]);
                    self.custom_color = Some([col[0], col[1], col[2], 255]);
                    let _ = crate::output::copy_text_to_clipboard(&hex);
                    self.show_toast(crate::i18n::fill(K::ToastPickedColor.text(), &[("hex", &hex)]));
                }
                return;
            }
            ExtraTool::None => {}
        }

        // 优先命中选中曲线箭头的两个贝塞尔控制柄（1:1 对齐 AirSnip 覆盖层）
        if let Some(idx) = tab.selected
            && let Some(obj) = tab.objects().get(idx)
            && let Some([c1, c2]) = obj.kind.control_points()
        {
            let tol = 8.0 * self.scale;
            for (ci, pt) in [c1, c2].into_iter().enumerate() {
                let (hx, hy) =
                    viewport::canvas_to_screen(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, pt);
                if (sx - hx).abs() <= tol && (sy - hy).abs() <= tol {
                    if let Some(t) = self.active_tab_mut() {
                        t.history.begin();
                    }
                    self.drag = Some(Drag::ArrowCtrl {
                        index: idx,
                        ctrl_idx: ci,
                        moved: false,
                    });
                    return;
                }
            }
        }

        if let Some(idx) = tab.selected
            && let Some(obj) = tab.objects().get(idx)
            && let Some(h) = hit_handle(lay.viewport, tab, obj.bounds(), sx, sy, self.scale)
        {
            let orig_bounds = obj.bounds();
            let orig_obj = obj.clone();
            if let Some(t) = self.active_tab_mut() {
                t.history.begin();
            }
            self.drag = Some(Drag::ResizeObj {
                index: idx,
                handle: h,
                orig_bounds,
                orig_obj,
                moved: false,
            });
            return;
        }
        // 已选中对象内部按下直接拖动移动（即使当前处于绘制工具态，如荧光笔/矩形也能直接挪位置）
        if let Some(idx) = tab.selected
            && let Some(obj) = tab.objects().get(idx)
            && obj.hit(cp, 6.0 / tab.zoom)
        {
            if let Some(t) = self.active_tab_mut() {
                t.history.begin();
            }
            self.drag = Some(Drag::MoveObj {
                index: idx,
                last: cp,
                moved: false,
            });
            return;
        }
        if let Mode::Move = self.mode {
            if tab.selected.is_none()
                && let Some(h) = viewport::hit_canvas_handle(lay.viewport, tab, sx, sy, self.scale)
            {
                self.drag = Some(Drag::ResizeCanvas {
                    handle: h,
                    x0: 0,
                    y0: 0,
                    x1: tab.width() as i32,
                    y1: tab.height() as i32,
                });
                return;
            }
            let tol = 6.0 / tab.zoom;
            let hit_idx = tab
                .objects()
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, o)| o.hit(cp, tol).then_some(i));
            let start_pan = tab.pan;
            if let Some(t) = self.active_tab_mut() {
                t.selected = hit_idx;
                if let Some(idx) = hit_idx {
                    t.history.begin();
                    self.drag = Some(Drag::MoveObj {
                        index: idx,
                        last: cp,
                        moved: false,
                    });
                } else {
                    // 移动态下在空白处直接左键拖拽即可平移整个画布（单击不拖则仅取消选中）
                    self.drag = Some(Drag::Pan {
                        start_screen: (sx, sy),
                        start_pan,
                    });
                }
            }
            return;
        }
        let Mode::Draw(tool) = self.mode else { return };
        let in_image = cp.x >= 0.0 && cp.y >= 0.0 && cp.x <= tab.width() as f32 && cp.y <= tab.height() as f32;
        if matches!(tool, Tool::Text | Tool::Number | Tool::Watermark) && !in_image {
            return;
        }
        if tool == Tool::Text {
            self.start_inline_text(cp, String::new(), InlineTarget::NewText);
            return;
        }
        if tool == Tool::Blur && self.blur_mosaic {
            let draft = Object {
                kind: Kind::Pixelate {
                    a: cp,
                    b: cp,
                    block: self.mosaic_block,
                    corner: 0.0,
                },
                style: self.current_style(),
            };
            self.drag = Some(Drag::DrawPixelate { start: cp, draft });
            return;
        }
        let style = self.current_style();
        let badge = self.badge_mark;
        let rounded = self.rect_rounded;
        let existing = self.active_tab().map_or(&[][..], |t| t.objects());
        let water_img = self.water_is_image.then(|| self.water_image_path.as_ref()).flatten();
        let draft = make_draft(
            tool,
            cp,
            cp,
            shift,
            self.filled,
            rounded,
            badge,
            self.number_size,
            self.blur_radius,
            self.water_tile,
            self.water_alpha,
            &self.water_text,
            water_img,
            style,
            existing,
        );
        self.drag = Some(Drag::Draw { tool, start: cp, draft });
    }

    fn update_drag(&mut self, sx: f32, sy: f32, shift: bool) {
        let lay = self.layout();
        let Some((img_w, img_h, zoom, pan)) = self.active_tab().map(|t| (t.width(), t.height(), t.zoom, t.pan)) else {
            return;
        };
        let cp = viewport::screen_to_canvas(lay.viewport, img_w, img_h, zoom, pan, sx, sy);
        let style = self.current_style();
        let filled = self.filled;
        let rounded = self.rect_rounded;
        let badge = self.badge_mark;

        let Some(mut drag) = self.drag.take() else {
            return;
        };
        match &mut drag {
            Drag::Pan {
                start_screen,
                start_pan,
            } => {
                if let Some(t) = self.active_tab_mut() {
                    t.pan = (start_pan.0 + sx - start_screen.0, start_pan.1 + sy - start_screen.1);
                }
            }
            Drag::Crop { start, end } => {
                *end = Point::new(cp.x.clamp(0.0, img_w as f32), cp.y.clamp(0.0, img_h as f32));
                self.crop_rect = Some((*start, *end));
            }
            Drag::CropResize { handle, orig } => {
                let ob = Bounds {
                    x0: orig.0.x,
                    y0: orig.0.y,
                    x1: orig.1.x,
                    y1: orig.1.y,
                };
                let to = resize_bounds(ob, *handle, cp);
                let (w, h) = (img_w as f32, img_h as f32);
                self.crop_rect = Some((
                    Point::new(to.x0.clamp(0.0, w), to.y0.clamp(0.0, h)),
                    Point::new(to.x1.clamp(0.0, w), to.y1.clamp(0.0, h)),
                ));
            }
            Drag::CropMove { last } => {
                if let Some((a, b)) = self.crop_rect {
                    let (w, h) = (img_w as f32, img_h as f32);
                    let (x0, y0, x1, y1) = (a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y));
                    let dx = (cp.x - last.x).clamp(-x0, w - x1);
                    let dy = (cp.y - last.y).clamp(-y0, h - y1);
                    self.crop_rect = Some((Point::new(x0 + dx, y0 + dy), Point::new(x1 + dx, y1 + dy)));
                    *last = cp;
                }
            }
            Drag::DrawPixelate { start, draft } => {
                draft.kind = Kind::Pixelate {
                    a: *start,
                    b: cp,
                    block: self.mosaic_block,
                    corner: 0.0,
                };
            }
            Drag::Draw { tool, start, draft } => {
                if *tool == Tool::Freehand {
                    if let Kind::Freehand { pts } = &mut draft.kind {
                        let v = Arc::make_mut(pts);
                        if v.last().is_none_or(|p| (p.x - cp.x).hypot(p.y - cp.y) >= 2.0) {
                            v.push(cp);
                        }
                    }
                } else {
                    let existing = self.active_tab().map_or(&[][..], |t| t.objects());
                    let water_img = self.water_is_image.then(|| self.water_image_path.as_ref()).flatten();
                    *draft = make_draft(
                        *tool,
                        *start,
                        cp,
                        shift,
                        filled,
                        rounded,
                        badge,
                        self.number_size,
                        self.blur_radius,
                        self.water_tile,
                        self.water_alpha,
                        &self.water_text,
                        water_img,
                        style,
                        existing,
                    );
                }
            }
            Drag::MoveObj { index, last, moved } => {
                let (dx, dy) = (cp.x - last.x, cp.y - last.y);
                if (dx.abs() > 1e-3 || dy.abs() > 1e-3)
                    && let Some(t) = self.active_tab_mut()
                    && let Some(obj) = t.history.objects_mut().get_mut(*index)
                {
                    obj.kind.translate(dx, dy);
                    *last = cp;
                    *moved = true;
                }
            }
            Drag::ArrowCtrl { index, ctrl_idx, moved } => {
                if let Some(t) = self.active_tab_mut()
                    && let Some(obj) = t.history.objects_mut().get_mut(*index)
                {
                    obj.kind.set_control(*ctrl_idx, cp);
                    *moved = true;
                }
            }
            Drag::ResizeObj {
                index,
                handle,
                orig_bounds,
                orig_obj,
                moved,
            } => {
                let to = resize_bounds(*orig_bounds, *handle, cp);
                if let Some(t) = self.active_tab_mut()
                    && let Some(obj) = t.history.objects_mut().get_mut(*index)
                {
                    let mut next = orig_obj.clone();
                    next.kind.remap(*orig_bounds, to);
                    match &mut next.kind {
                        Kind::Number {
                            font_size,
                            radius,
                            mark,
                            ..
                        } => {
                            *radius = crate::render::number_radius(*font_size, *mark);
                        }
                        Kind::Text { .. } => crate::render::text::remeasure_obj(&mut next),
                        _ => {}
                    }
                    *obj = next;
                    *moved = true;
                }
            }
            Drag::ResizeCanvas { handle, x0, y0, x1, y1 } => {
                let px = cp.x.round() as i32;
                let py = cp.y.round() as i32;
                if matches!(*handle, 0 | 6 | 7) {
                    *x0 = px.clamp(*x1 - 8192, *x1 - 16);
                }
                if matches!(*handle, 2 | 3 | 4) {
                    *x1 = px.clamp(*x0 + 16, *x0 + 8192);
                }
                if matches!(*handle, 0 | 1 | 2) {
                    *y0 = py.clamp(*y1 - 8192, *y1 - 16);
                }
                if matches!(*handle, 4 | 5 | 6) {
                    *y1 = py.clamp(*y0 + 16, *y0 + 8192);
                }
            }
        }
        self.drag = Some(drag);
    }

    /// 根据当前指针所在画布手柄/对象/工具态返回对应 Win32 光标（8 向缩放箭头 / 四向移动箭头 / 手型 / 十字）。
    pub fn cursor_id_at(&self, sx: i32, sy: i32) -> windows::core::PCWSTR {
        use windows::Win32::UI::WindowsAndMessaging::*;
        if self.space_down || matches!(self.drag, Some(Drag::Pan { .. })) {
            return IDC_HAND;
        }
        match &self.drag {
            Some(Drag::ResizeObj { handle, .. })
            | Some(Drag::CropResize { handle, .. })
            | Some(Drag::ResizeCanvas { handle, .. }) => return handle_cursor(*handle),
            Some(Drag::MoveObj { .. }) | Some(Drag::CropMove { .. }) | Some(Drag::ArrowCtrl { .. }) => {
                return IDC_SIZEALL;
            }
            _ => {}
        }
        let lay = self.layout();
        if lay.hit_test(sx, sy) != Some(Hit::Canvas) {
            return IDC_ARROW;
        }
        let Some(tab) = self.active_tab() else { return IDC_ARROW };
        let (fsx, fsy) = (sx as f32, sy as f32);
        let cp = viewport::screen_to_canvas(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, fsx, fsy);
        if self.extra_tool == ExtraTool::Crop {
            if let Some((a, b)) = self.crop_rect {
                let cb = Bounds {
                    x0: a.x.min(b.x),
                    y0: a.y.min(b.y),
                    x1: a.x.max(b.x),
                    y1: a.y.max(b.y),
                };
                if let Some(h) = hit_handle(lay.viewport, tab, cb, fsx, fsy, self.scale) {
                    return handle_cursor(h);
                }
                if cp.x >= cb.x0 && cp.x <= cb.x1 && cp.y >= cb.y0 && cp.y <= cb.y1 {
                    return IDC_SIZEALL;
                }
            }
            return IDC_CROSS;
        }
        if let Some(obj) = tab.selected_object() {
            if let Some([c1, c2]) = obj.kind.control_points() {
                let tol = 8.0 * self.scale;
                for pt in [c1, c2] {
                    let (hx, hy) =
                        viewport::canvas_to_screen(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, pt);
                    if (fsx - hx).abs() <= tol && (fsy - hy).abs() <= tol {
                        return IDC_SIZEALL;
                    }
                }
            }
            if let Some(h) = hit_handle(lay.viewport, tab, obj.bounds(), fsx, fsy, self.scale) {
                return handle_cursor(h);
            }
            if obj.hit(cp, 6.0 / tab.zoom) {
                return IDC_SIZEALL;
            }
        }
        if self.mode == Mode::Move {
            if tab.selected.is_none()
                && let Some(h) = viewport::hit_canvas_handle(lay.viewport, tab, fsx, fsy, self.scale)
            {
                return handle_cursor(h);
            }
            let tol = 6.0 / tab.zoom;
            if tab.objects().iter().rev().any(|o| o.hit(cp, tol)) {
                return IDC_SIZEALL;
            }
            return IDC_ARROW;
        }
        if self.mode == Mode::Draw(Tool::Text) {
            return IDC_IBEAM;
        }
        IDC_CROSS
    }
}

fn handle_cursor(h: usize) -> windows::core::PCWSTR {
    use windows::Win32::UI::WindowsAndMessaging::*;
    match h {
        0 | 4 => IDC_SIZENWSE,
        2 | 6 => IDC_SIZENESW,
        1 | 5 => IDC_SIZENS,
        3 | 7 => IDC_SIZEWE,
        _ => IDC_ARROW,
    }
}
