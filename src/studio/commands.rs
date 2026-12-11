// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器工具栏命令分发与属性调节（STUDIO-1）。

use std::sync::Arc;

use crate::editor::{ALPHA_RANGE, FONT_SIZE_RANGE, Gradient, Kind, Mode, Object, Point, SharedPixmap};
use crate::i18n::StudioKey as K;

use super::effects;
use super::layout::{Cmd, ContextRow, PALETTE_COUNT};
use super::ops;
use super::state::{ExtraTool, Studio, SubPanel};
use super::viewport;

impl Studio {
    pub fn execute(&mut self, cmd: Cmd) {
        self.commit_inline_text();
        match cmd {
            Cmd::MenuFont => self.open_font_menu(),
            Cmd::ToggleImageBar => self.toggle_sub_panel(SubPanel::Image),
            Cmd::ToggleEffectsBar => self.toggle_sub_panel(SubPanel::Effects),
            Cmd::ToggleLineBar => self.toggle_sub_panel(SubPanel::LineStyle),
            Cmd::NewBlank => self.new_blank_tab(),
            Cmd::OpenFile => self.open_file_dialog(),
            Cmd::PasteTab => self.paste_as_new_tab(),
            Cmd::NewCapture => self.request_capture(),
            Cmd::QuickCapture => self.request_quick_capture(),
            Cmd::Save => self.save_active(false),
            Cmd::SaveAs => self.save_active(true),
            Cmd::Copy => self.copy_active(),
            Cmd::Pin => self.pin_active(),
            Cmd::Undo => {
                if let Some(t) = self.active_tab_mut()
                    && t.history.undo()
                {
                    t.clamp_selection();
                }
            }
            Cmd::Redo => {
                if let Some(t) = self.active_tab_mut()
                    && t.history.redo()
                {
                    t.clamp_selection();
                }
            }
            Cmd::DeleteObj => {
                self.delete_selected();
            }
            Cmd::Move => {
                self.extra_tool = ExtraTool::None;
                self.sub_panel = SubPanel::Auto;
                self.crop_rect = None;
                self.mode = Mode::Move;
            }
            Cmd::Tool(tool) => {
                self.extra_tool = ExtraTool::None;
                self.sub_panel = SubPanel::Auto;
                self.crop_rect = None;
                self.mode = Mode::Draw(tool);
                if let Some(t) = self.active_tab_mut() {
                    t.selected = None;
                }
            }
            Cmd::Eyedropper => {
                self.extra_tool = ExtraTool::Eyedropper;
                self.sub_panel = SubPanel::Auto;
                self.crop_rect = None;
            }
            Cmd::InsertImage => self.insert_sticker_layer(),
            Cmd::Ocr => {
                if let Some(pm) = self.active_tab().map(|t| t.bake()) {
                    crate::ocr::open_for_pixmap(pm);
                }
            }
            Cmd::Crop => {
                self.extra_tool = ExtraTool::Crop;
                self.sub_panel = SubPanel::Auto;
                if let Some(t) = self.active_tab() {
                    // 默认套住整张图边框，直接拖拽 8 个边角手柄即可裁剪，也可在外部重画自由选区
                    self.crop_rect = Some((Point::new(0.0, 0.0), Point::new(t.width() as f32, t.height() as f32)));
                }
            }
            Cmd::CropApply => {
                self.apply_crop();
            }
            Cmd::CropCancel => {
                self.crop_rect = None;
                self.extra_tool = ExtraTool::None;
            }
            Cmd::SetWaterImage(is_img) => {
                if is_img {
                    if self.water_image_path.is_none() {
                        let Some(p) = crate::app::filedlg::pick_image_file(self.hwnd) else {
                            return;
                        };
                        self.water_image_path = Some(Arc::from(p.to_string_lossy().as_ref()));
                    }
                    self.water_is_image = true;
                } else {
                    self.water_is_image = false;
                }
                if let Some(t) = self.active_tab_mut() {
                    t.selected = None;
                }
            }
            Cmd::SetWaterTile(tile) => {
                self.water_tile = tile;
                self.apply_water_tile_to_selected();
            }
            Cmd::PickWaterImage => {
                let Some(p) = crate::app::filedlg::pick_image_file(self.hwnd) else {
                    return;
                };
                let path: Arc<str> = Arc::from(p.to_string_lossy().as_ref());
                self.water_image_path = Some(path.clone());
                self.water_is_image = true;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && let Some(obj) = t.history.objects().get(idx)
                    && matches!(
                        &obj.kind,
                        Kind::Watermark { content, .. } if matches!(content.as_ref(), crate::editor::WaterContent::Image { .. })
                    )
                {
                    t.history.begin();
                    if let Kind::Watermark { content, .. } = &mut t.history.objects_mut()[idx].kind {
                        *content = Arc::new(crate::editor::WaterContent::Image { path });
                    }
                    t.history.commit(true);
                }
            }
            Cmd::SetLineStyle(ls) => {
                self.line_style = ls;
                self.apply_line_to_selected();
            }
            Cmd::SetBadgeMark(m) => {
                self.badge_mark = m;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Number { .. }))
                {
                    let next_badge = crate::editor::Badge::create(m, t.history.objects());
                    t.history.begin();
                    if let Kind::Number {
                        mark,
                        font_size,
                        radius,
                        ..
                    } = &mut t.history.objects_mut()[idx].kind
                    {
                        *mark = next_badge;
                        *radius = crate::render::number_radius(*font_size, next_badge);
                    }
                    t.history.commit(true);
                }
            }
            Cmd::ToggleBadgeInvert => {
                self.badge_invert = !self.badge_invert;
                let inv = self.badge_invert;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Number { .. }))
                {
                    t.history.begin();
                    t.history.objects_mut()[idx].style.badge_invert = inv;
                    t.history.commit(true);
                }
            }
            Cmd::SetRectRounded(rounded) => {
                self.rect_rounded = rounded;
                let r = if rounded { 12.0 } else { 0.0 };
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Rect { .. }))
                {
                    t.history.begin();
                    if let Kind::Rect { radius, .. } = &mut t.history.objects_mut()[idx].kind {
                        *radius = r;
                    }
                    t.history.commit(true);
                }
            }
            Cmd::SetArrowHead(h) => {
                self.arrow_head = h;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Arrow { .. }))
                {
                    t.history.begin();
                    t.history.objects_mut()[idx].style.arrow_head = h;
                    t.history.commit(true);
                }
            }
            Cmd::SetArrowTail(tl) => {
                self.arrow_tail = tl;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Arrow { .. }))
                {
                    t.history.begin();
                    t.history.objects_mut()[idx].style.arrow_tail = tl;
                    t.history.commit(true);
                }
            }
            Cmd::SetGlowEllipse(el) => {
                self.glow_ellipse = el;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Glow { .. }))
                {
                    t.history.begin();
                    t.history.objects_mut()[idx].style.glow_ellipse = el;
                    t.history.commit(true);
                }
            }
            Cmd::SetBlurMosaic(m) => {
                self.blur_mosaic = m;
                let (blk, rad) = (self.mosaic_block, self.blur_radius);
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                {
                    let next_kind = match t.history.objects().get(idx).map(|o| &o.kind) {
                        Some(Kind::Blur { a, b, corner, .. }) if m => Some(Kind::Pixelate {
                            a: *a,
                            b: *b,
                            block: blk,
                            corner: *corner,
                        }),
                        Some(Kind::Pixelate { a, b, corner, .. }) if !m => Some(Kind::Blur {
                            a: *a,
                            b: *b,
                            radius: rad,
                            corner: *corner,
                        }),
                        _ => None,
                    };
                    if let Some(nk) = next_kind {
                        t.history.begin();
                        t.history.objects_mut()[idx].kind = nk;
                        t.history.commit(true);
                    }
                }
            }
            Cmd::EditWaterText => self.begin_edit_selected_watermark(),
            Cmd::PickColor => self.pick_custom_color(),
            Cmd::ParamDec => self.step_context_param(-1.0),
            Cmd::ParamInc => self.step_context_param(1.0),
            Cmd::RotateCcw => self.apply_raster_transform(ops::rotate_ccw, K::ToastRotated),
            Cmd::RotateCw => self.apply_raster_transform(ops::rotate_cw, K::ToastRotated),
            Cmd::FlipH => self.apply_raster_transform(ops::flip_h, K::ToastFlipped),
            Cmd::FlipV => self.apply_raster_transform(ops::flip_v, K::ToastFlipped),
            Cmd::ResizeApply => self.apply_resize_pct(),
            Cmd::ResizeDec => {
                self.resize_pct = self.resize_pct.saturating_sub(10).max(10);
            }
            Cmd::ResizeInc => {
                self.resize_pct = (self.resize_pct + 10).min(400);
            }
            Cmd::ExpandApply => {
                let pad = self.expand_pad;
                self.expand_canvas_pad(pad);
            }
            Cmd::ExpandDec => {
                self.expand_pad = self.expand_pad.saturating_sub(8).max(8);
            }
            Cmd::ExpandInc => {
                self.expand_pad = (self.expand_pad + 8).min(512);
            }
            Cmd::ToggleCanvasTransparent => {
                self.canvas_transparent = !self.canvas_transparent;
            }
            Cmd::Beautify => self.apply_beautify(true),
            Cmd::SetBeautifyBg(i) => {
                self.beautify_bg = i % effects::BEAUTIFY_PRESETS.len();
                // 若刚刚执行过美化，点击其他色调直接基于美化前原底图实时切换背景，无需先撤销
                let live = self.active_tab().is_some_and(|t| {
                    t.beautify_source
                        .as_ref()
                        .is_some_and(|(rev, _)| *rev == t.history.revision())
                });
                if live {
                    self.apply_beautify(false);
                }
            }
            Cmd::Grayscale => self.apply_base_effect(effects::grayscale, K::ToastEffectApplied),
            Cmd::Invert => self.apply_base_effect(effects::invert, K::ToastEffectApplied),
            Cmd::Sharpen => self.apply_base_effect(effects::sharpen, K::ToastEffectApplied),
            Cmd::Brighten => {
                self.apply_base_effect(|p| effects::brightness_contrast(p, 0.08, 1.08), K::ToastEffectApplied)
            }
            Cmd::RoundCorners => self.apply_round_corners(true),
            Cmd::Swatch(i) => self.select_swatch(i),
            Cmd::Gradient => self.select_gradient(),
            Cmd::ToggleFill => {
                self.filled = !self.filled;
                self.apply_fill_to_selected();
            }
            Cmd::ToggleBold => {
                self.bold = !self.bold;
                self.apply_text_style_to_selected();
            }
            Cmd::ToggleItalic => {
                self.italic = !self.italic;
                self.apply_text_style_to_selected();
            }
            Cmd::ToggleVertical => {
                self.text_vertical = !self.text_vertical;
                self.apply_text_style_to_selected();
            }
            Cmd::ZoomOut => self.step_zoom(1.0 / 1.25),
            Cmd::ZoomIn => self.step_zoom(1.25),
            Cmd::ZoomReset => {
                if let Some(t) = self.active_tab_mut() {
                    t.zoom = 1.0;
                    t.pan = (0.0, 0.0);
                    t.fit_pending = false;
                }
            }
            Cmd::ZoomFit => self.fit_active_tab(),
        }
    }

    pub fn fit_active_tab(&mut self) {
        let view = self.layout().viewport;
        let pad = 24.0 * self.scale;
        if let Some(t) = self.active_tab_mut() {
            t.zoom = viewport::fit_zoom(view, t.width(), t.height(), pad);
            t.pan = (0.0, 0.0);
            t.fit_pending = false;
        }
    }

    pub fn apply_crop(&mut self) -> bool {
        let Some((a, b)) = self.crop_rect.take() else {
            return false;
        };
        let (x0, y0) = (
            a.x.min(b.x).max(0.0).floor() as u32,
            a.y.min(b.y).max(0.0).floor() as u32,
        );
        let (x1, y1) = (a.x.max(b.x).ceil() as u32, a.y.max(b.y).ceil() as u32);
        let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if cw < 4 || ch < 4 {
            return false;
        }
        let cropped = self
            .active_tab()
            .and_then(|t| ops::crop_pixmap(t.history.base(), x0, y0, cw, ch));
        let Some(next) = cropped else {
            return false;
        };
        let (nw, nh) = (next.width(), next.height());
        if let Some(t) = self.active_tab_mut() {
            t.history.begin();
            t.history.replace_base(next);
            for obj in t.history.objects_mut() {
                obj.kind.translate(-(x0 as f32), -(y0 as f32));
            }
            t.selected = None;
            t.fit_pending = true;
            t.history.commit(true);
        }
        self.extra_tool = ExtraTool::None;
        self.show_toast(crate::i18n::fill(
            K::ToastCropped.text(),
            &[("w", &nw.to_string()), ("h", &nh.to_string())],
        ));
        true
    }

    fn apply_beautify(&mut self, toast: bool) {
        let bg = self.beautify_bg;
        let Some(t) = self.active_tab_mut() else { return };
        let cur_rev = t.history.revision();
        if let Some((rev, src)) = t.beautify_source.as_ref()
            && *rev == cur_rev
        {
            let src = Arc::clone(src);
            if let Some((pm, _, _)) = effects::beautify_frame_preset_with_offset(&src, bg) {
                t.history.replace_base(pm);
                t.beautify_source = Some((t.history.revision(), src));
            }
            return;
        }
        let src = t.history.base_arc();
        let Some((pm, ox, oy)) = effects::beautify_frame_preset_with_offset(&src, bg) else {
            return;
        };
        t.history.begin();
        t.history.replace_base(pm);
        for obj in t.history.objects_mut() {
            obj.kind.translate(ox as f32, oy as f32);
        }
        t.fit_pending = true;
        t.history.commit(true);
        t.beautify_source = Some((t.history.revision(), src));
        t.round_source = None;
        if toast {
            self.show_toast(K::ToastBeautified.text().into());
        }
    }

    fn apply_round_corners(&mut self, toast: bool) {
        let r = self.corner_radius;
        let Some(t) = self.active_tab_mut() else { return };
        let cur_rev = t.history.revision();
        if let Some((rev, src)) = t.round_source.as_ref()
            && *rev == cur_rev
        {
            let src = Arc::clone(src);
            if let Some(pm) = effects::round_corners(&src, r) {
                t.history.replace_base(pm);
                t.round_source = Some((t.history.revision(), src));
            }
            return;
        }
        let src = t.history.base_arc();
        let Some(pm) = effects::round_corners(&src, r) else {
            return;
        };
        t.history.begin();
        t.history.replace_base(pm);
        t.history.commit(true);
        t.round_source = Some((t.history.revision(), src));
        t.beautify_source = None;
        if toast {
            self.show_toast(K::ToastRounded.text().into());
        }
    }

    fn apply_base_effect(&mut self, f: fn(&tiny_skia::Pixmap) -> Option<tiny_skia::Pixmap>, toast: K) {
        let Some(pm) = self.active_tab().and_then(|t| f(t.history.base())) else {
            return;
        };
        self.replace_base_keep_objects(pm);
        self.show_toast(toast.text().into());
    }

    fn replace_base_keep_objects(&mut self, pm: tiny_skia::Pixmap) {
        if let Some(t) = self.active_tab_mut() {
            t.history.begin();
            t.history.replace_base(pm);
            t.history.commit(true);
        }
    }

    fn apply_raster_transform(&mut self, f: fn(&tiny_skia::Pixmap) -> Option<tiny_skia::Pixmap>, toast: K) {
        let Some(pm) = self.active_tab().and_then(|t| f(&t.bake())) else {
            return;
        };
        self.replace_baked_base(pm);
        self.show_toast(toast.text().into());
    }

    fn apply_resize_pct(&mut self) {
        let pct = self.resize_pct;
        let Some(pm) = self.active_tab().and_then(|t| {
            let b = t.bake();
            let nw = ((b.width() as f32 * pct as f32 / 100.0).round() as u32).clamp(1, 8192);
            let nh = ((b.height() as f32 * pct as f32 / 100.0).round() as u32).clamp(1, 8192);
            ops::resize_pixmap(&b, nw, nh)
        }) else {
            return;
        };
        let (w, h) = (pm.width(), pm.height());
        self.replace_baked_base(pm);
        self.show_toast(crate::i18n::fill(
            K::ToastResized.text(),
            &[("w", &w.to_string()), ("h", &h.to_string())],
        ));
    }

    fn replace_baked_base(&mut self, pm: tiny_skia::Pixmap) {
        if let Some(t) = self.active_tab_mut() {
            t.history.begin();
            t.history.replace_base(pm);
            while !t.history.objects().is_empty() {
                t.history.remove(0);
            }
            t.selected = None;
            t.fit_pending = true;
            t.history.commit(true);
        }
    }

    fn expand_canvas_pad(&mut self, pad: u32) {
        let bg = self.canvas_fill_bg();
        let Some(pm) = self
            .active_tab()
            .and_then(|t| ops::expand_canvas(t.history.base(), pad, bg))
        else {
            return;
        };
        let (w, h) = (pm.width(), pm.height());
        if let Some(t) = self.active_tab_mut() {
            t.history.begin();
            t.history.replace_base(pm);
            for obj in t.history.objects_mut() {
                obj.kind.translate(pad as f32, pad as f32);
            }
            t.fit_pending = true;
            t.history.commit(true);
        }
        self.show_toast(crate::i18n::fill(
            K::ToastPadded.text(),
            &[("w", &w.to_string()), ("h", &h.to_string())],
        ));
    }

    /// Ctrl+V：将剪贴板中的图片直接粘贴为当前画布上的可移动/缩放贴图图层。
    pub fn paste_image_layer(&mut self) {
        if self.active_tab().is_none() {
            self.execute(Cmd::PasteTab);
            return;
        }
        let Some(pm) = crate::pin::read_clipboard_image() else {
            self.show_toast(K::ToastNoClipboardImage.text().into());
            return;
        };
        self.add_sticker_pixmap(pm);
    }

    fn insert_sticker_layer(&mut self) {
        let Some(p) = crate::app::filedlg::pick_image_file(self.hwnd) else {
            return;
        };
        let Some(pm) = crate::render::image_asset::load(&p.to_string_lossy()).map(|a| (*a).clone()) else {
            return;
        };
        self.add_sticker_pixmap(pm);
    }

    fn add_sticker_pixmap(&mut self, pm: tiny_skia::Pixmap) {
        let (iw, ih) = (pm.width() as f32, pm.height() as f32);
        let style = self.current_style();
        if let Some(t) = self.active_tab_mut() {
            let ox = ((t.width() as f32 - iw) * 0.5).max(0.0);
            let oy = ((t.height() as f32 - ih) * 0.5).max(0.0);
            let obj = Object {
                kind: Kind::Sticker {
                    a: Point::new(ox, oy),
                    b: Point::new(ox + iw, oy + ih),
                    image: SharedPixmap(Arc::new(pm)),
                },
                style,
            };
            t.history.begin();
            t.history.push(obj);
            t.selected = Some(t.history.objects().len() - 1);
            t.history.commit(true);
        }
        self.extra_tool = ExtraTool::None;
        self.mode = Mode::Move;
        self.show_toast(K::ToastStickerAdded.text().into());
    }

    fn select_swatch(&mut self, i: usize) {
        self.custom_color = None;
        self.use_gradient = false;
        self.gradient_step = 0;
        self.color_idx = i % PALETTE_COUNT;
        let col = self.swatch_color(self.color_idx);
        self.gradient = Gradient::nth(col, 0);
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
        {
            t.history.begin();
            if let Some(obj) = t.history.objects_mut().get_mut(idx) {
                obj.style.color = col;
                obj.style.gradient = None;
            }
            t.history.commit(true);
        }
    }

    fn select_gradient(&mut self) {
        self.use_gradient = true;
        let g = self.gradient;
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
        {
            t.history.begin();
            if let Some(obj) = t.history.objects_mut().get_mut(idx) {
                obj.style.gradient = Some(g);
            }
            t.history.commit(true);
        }
    }

    /// 双击渐变色块：切换到下一套 OKLCH 渐变色板并立即应用到选中对象。
    pub fn cycle_gradient(&mut self) {
        self.gradient_step = self.gradient_step.wrapping_add(1);
        let base = self.swatch_color(self.color_idx % PALETTE_COUNT);
        self.gradient = Gradient::nth(base, self.gradient_step);
        self.select_gradient();
    }

    fn step_zoom(&mut self, factor: f32) {
        let view = self.layout().viewport;
        let anchor = (view.x as f32 + view.w as f32 * 0.5, view.y as f32 + view.h as f32 * 0.5);
        if let Some(t) = self.active_tab_mut() {
            let (nz, np) = viewport::zoom_at(view, t.width(), t.height(), t.zoom, t.pan, anchor, t.zoom * factor);
            t.zoom = nz;
            t.pan = np;
            t.fit_pending = false;
        }
    }

    fn adjust_stroke(&mut self, delta: f32) {
        self.stroke_width = (self.stroke_width + delta).clamp(1.0, 32.0);
        let w = self.stroke_width;
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
        {
            t.history.begin();
            if let Some(obj) = t.history.objects_mut().get_mut(idx) {
                obj.style.width = w;
            }
            t.history.commit(true);
        }
    }

    fn apply_fill_to_selected(&mut self) {
        let filled = self.filled;
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
            && let Some(obj) = t.history.objects().get(idx)
            && matches!(obj.kind, Kind::Rect { .. } | Kind::Ellipse { .. })
        {
            t.history.begin();
            match &mut t.history.objects_mut()[idx].kind {
                Kind::Rect { filled: f, .. } | Kind::Ellipse { filled: f, .. } => *f = filled,
                _ => {}
            }
            t.history.commit(true);
        }
    }

    /// 统一调节当前上下文工具参数（步进器按钮与画布滚轮共用）。
    pub fn step_context_param(&mut self, dir: f32) {
        match self.context_row() {
            ContextRow::Text => {
                self.font_size = (self.font_size + dir * 2.0).clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1);
                let fs = self.font_size;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Text { .. }))
                {
                    t.history.begin();
                    if let Kind::Text { font_size, .. } = &mut t.history.objects_mut()[idx].kind {
                        *font_size = fs;
                    }
                    crate::render::text::remeasure_obj(&mut t.history.objects_mut()[idx]);
                    t.history.commit(true);
                }
            }
            ContextRow::Effects => {
                self.corner_radius = (self.corner_radius + dir * 4.0).clamp(4.0, 200.0);
                // 若刚刚执行过圆角，调节半径时基于圆角前原底图无损实时刷新
                let live = self.active_tab().is_some_and(|t| {
                    t.round_source
                        .as_ref()
                        .is_some_and(|(rev, _)| *rev == t.history.revision())
                });
                if live {
                    self.apply_round_corners(false);
                }
            }
            ContextRow::Number => {
                self.number_size = (self.number_size + dir * 2.0).clamp(12.0, 64.0);
                let ns = self.number_size;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Number { .. }))
                {
                    t.history.begin();
                    if let Kind::Number {
                        font_size,
                        radius,
                        mark,
                        ..
                    } = &mut t.history.objects_mut()[idx].kind
                    {
                        *font_size = ns;
                        *radius = crate::render::number_radius(ns, *mark);
                    }
                    t.history.commit(true);
                }
            }
            ContextRow::Glow => {
                let next = (self.glow_dim as i32 + (dir * 15.0) as i32).clamp(40, 230) as u8;
                self.glow_dim = next;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Glow { .. }))
                {
                    t.history.begin();
                    t.history.objects_mut()[idx].style.glow_dim = next;
                    t.history.commit(true);
                }
            }
            ContextRow::LineStyle | ContextRow::Rect | ContextRow::Arrow => self.adjust_stroke(dir),
            ContextRow::Water => {
                self.water_alpha = (self.water_alpha + dir * 0.05).clamp(ALPHA_RANGE.0, ALPHA_RANGE.1);
                let a = self.water_alpha;
                if let Some(t) = self.active_tab_mut()
                    && let Some(idx) = t.selected
                    && matches!(
                        t.history.objects().get(idx).map(|o| &o.kind),
                        Some(Kind::Watermark { .. })
                    )
                {
                    t.history.begin();
                    if let Kind::Watermark { alpha, .. } = &mut t.history.objects_mut()[idx].kind {
                        *alpha = a;
                    }
                    t.history.commit(true);
                }
            }
            ContextRow::Blur => {
                if self.is_mosaic_active() {
                    self.mosaic_block = (self.mosaic_block + dir * 2.0).clamp(4.0, 64.0);
                    let blk = self.mosaic_block;
                    if let Some(t) = self.active_tab_mut()
                        && let Some(idx) = t.selected
                        && matches!(
                            t.history.objects().get(idx).map(|o| &o.kind),
                            Some(Kind::Pixelate { .. })
                        )
                    {
                        t.history.begin();
                        if let Kind::Pixelate { block, .. } = &mut t.history.objects_mut()[idx].kind {
                            *block = blk;
                        }
                        t.history.commit(true);
                    }
                } else {
                    self.blur_radius = (self.blur_radius + dir * 2.0).clamp(2.0, 48.0);
                    let r = self.blur_radius;
                    if let Some(t) = self.active_tab_mut()
                        && let Some(idx) = t.selected
                        && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Blur { .. }))
                    {
                        t.history.begin();
                        if let Kind::Blur { radius, .. } = &mut t.history.objects_mut()[idx].kind {
                            *radius = r;
                        }
                        t.history.commit(true);
                    }
                }
            }
            ContextRow::Param => self.adjust_stroke(dir),
            _ => {}
        }
    }

    fn apply_text_style_to_selected(&mut self) {
        let (b, it, vert) = (self.bold, self.italic, self.text_vertical);
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
            && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Text { .. }))
        {
            t.history.begin();
            let obj = &mut t.history.objects_mut()[idx];
            if let Kind::Text { bold, italic, .. } = &mut obj.kind {
                *bold = b;
                *italic = it;
            }
            obj.style.text_vertical = vert;
            crate::render::text::remeasure_obj(obj);
            t.history.commit(true);
        }
    }

    pub(super) fn begin_edit_selected_watermark(&mut self) {
        let found = self.active_tab().and_then(|t| {
            let idx = t.selected?;
            if let Kind::Watermark { a, b, content, .. } = &t.objects().get(idx)?.kind
                && let crate::editor::WaterContent::Text { text, .. } = content.as_ref()
            {
                return Some((idx, Point::new(a.x.min(b.x), a.y.min(b.y)), text.to_string()));
            }
            None
        });
        if let Some((idx, pos, text)) = found {
            self.start_inline_text(pos, text, super::state::InlineTarget::EditWatermark(idx));
        }
    }

    fn toggle_sub_panel(&mut self, p: SubPanel) {
        self.extra_tool = ExtraTool::None;
        self.crop_rect = None;
        self.sub_panel = if self.sub_panel == p { SubPanel::Auto } else { p };
    }

    fn apply_water_tile_to_selected(&mut self) {
        let tile = self.water_tile;
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
            && matches!(
                t.history.objects().get(idx).map(|o| &o.kind),
                Some(Kind::Watermark { .. })
            )
        {
            t.history.begin();
            if let Kind::Watermark { tile: slot, .. } = &mut t.history.objects_mut()[idx].kind {
                *slot = tile;
            }
            t.history.commit(true);
        }
    }

    pub(super) fn apply_line_to_selected(&mut self) {
        let ls = self.line_style;
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
        {
            t.history.begin();
            if let Some(obj) = t.history.objects_mut().get_mut(idx) {
                obj.style.line = ls;
            }
            t.history.commit(true);
        }
    }
}
