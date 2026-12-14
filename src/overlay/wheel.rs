// SPDX-License-Identifier: GPL-3.0-only
//! 滚轮调整（EDT-4/EDT-5/EDT-7）：悬停对象上时连续调整该对象的线宽 / 模糊半径 / 字号，
//! 悬停空白时只改下一次绘制的默认值（`Ctrl` 3 倍步进）。
//! 命中用整块命中（`pick::hit_object`）：与「画还是拖」无关，不参与 ADR 0023 的通道分流。
//! 从 `pick` 拆出：那里是命中测试，这里是属性调整。

use crate::editor::Kind;

use super::geometry::{expand_rect, union_rect};

/// 滚轮没命中任何对象时，该改的「已选中水印」：
/// 否则光标不在字上时滚轮会落到下面的「改默认值」，用户以为改了，点一下又变回原样。
fn selected_water(selected: Option<usize>, is_water: impl Fn(usize) -> bool) -> Option<usize> {
    selected.filter(|i| is_water(*i))
}

impl super::Overlay {
    /// 鼠标滚轮（EDT-7/EDT-4）：
    /// - `Alt + 滚轮`：微调选区圆角半径（0 = 直角，向上增大圆角）；
    /// - 悬停在线条/矩形边框 / 模糊区域 / 文本上时，连续调整线宽、模糊半径或字号（Ctrl 3 倍步进）；
    /// - 无悬停对象时调整当前工具默认值。
    pub(super) fn on_mouse_wheel(&mut self, sx: i32, sy: i32, delta: i16, ctrl: bool, alt: bool) {
        let (x, y) = (sx - self.capture.origin_x, sy - self.capture.origin_y);
        let step = if ctrl { 3.0 } else { 1.0 } * if delta > 0 { 1.0 } else { -1.0 };
        // Alt + 滚轮：手动微调选区圆角半径（0 = 直角，支持随时开关或精调）
        if alt
            && !self.locked_selection
            && let Some(sel) = self.selection
        {
            let max_r = (sel.w.min(sel.h) as f32 * 0.5).min(120.0);
            let next = (self.selection_corner + step * 2.0).clamp(0.0, max_r);
            if (next - self.selection_corner).abs() >= 0.1 {
                self.selection_corner = next;
                self.repaint(expand_rect(sel, self.dirty_pad()));
            }
            return;
        }
        // 文本输入中：滚轮调整输入字号（EDT-4）
        if self.text_edit.is_some() {
            // EDT-23：水印输入态的字号 = 「框高 × 0.8 × 系数」，只改 `edit.font_size` 提交时会被丢掉
            //（用户反馈「滚轮缩小后点别处，又变回原来的字」）。这里与水印工具下的滚轮同一套：缩放框。
            if self.text_edit.as_ref().is_some_and(|e| e.water) {
                self.scale_water_text(step > 0.0);
                return;
            }
            if let Some(edit) = self.text_edit.as_mut() {
                let before = edit.font_size;
                edit.font_size = (edit.font_size + step).clamp(10.0, 96.0);
                self.font_size = edit.font_size;
                let changed = edit.font_size != before;
                self.repaint_text_edit();
                // 输入态下第二行读的是 `edit.font_size`（`font_state` 第一优先级），
                // 而 `repaint_text_edit` 的脏区不含工具栏：不补这一下，数字不动（issue #222 同族）。
                // 夹在 10 / 96 上时值没变，不必整条工具栏重绘。
                if changed {
                    self.repaint_toolbar_chrome();
                }
            }
            return;
        }
        if let Some(i) = self.hit_object(x, y) {
            self.adjust_object(i, step);
            return;
        }
        // 水印：有选中的水印就改它（与颜色 / 线型同一套「有选中即改它」）。
        // 否则光标不在字上时滚轮会落到下面的「改默认值」，用户以为改了，点一下又变回原样。
        if let Some(i) = selected_water(self.selected, |i| {
            matches!(self.doc.objects().get(i).map(|o| &o.kind), Some(Kind::Watermark { .. }))
        }) {
            self.adjust_object(i, step);
            return;
        }
        // 空白处滚动：只改默认值，供下一次绘制沿用。
        // 移动态（ADR 0036）没有待用工具，滚轮不调整任何东西——否则改掉的是用户看不见的值。
        let Some(tool) = self.mode.tool() else {
            return;
        };
        match tool {
            // 描边类工具（含直线 / 椭圆 / 手绘，EDT-13/14/15）：线宽连续可调
            crate::editor::Tool::Rect
            | crate::editor::Tool::Arrow
            | crate::editor::Tool::Line
            | crate::editor::Tool::Ellipse
            | crate::editor::Tool::Freehand => {
                self.line_width = (self.line_width + step).clamp(1.0, 32.0);
            }
            crate::editor::Tool::Text => {
                self.font_size = (self.font_size + step).clamp(10.0, 96.0);
            }
            crate::editor::Tool::Blur => self.blur_radius = (self.blur_radius + step).clamp(4.0, 64.0),
            // EDT-12：序号徽标随字号缩放
            crate::editor::Tool::Number => {
                let r = crate::editor::FONT_SIZE_RANGE;
                self.number_font_size = (self.number_font_size + step).clamp(r.0, r.1);
            }
            crate::editor::Tool::Highlight | crate::editor::Tool::Glow => {}
            // EDT-23 水印：滚轮 = 字号（透明度 / 间距在第二行滑杆上拖）——
            // 这里没有选中对象，只改「下次绘制」的默认值；单个与平铺同一套比例步进
            crate::editor::Tool::Watermark => {
                let (up, ctrl) = (step > 0.0, step.abs() > 1.5);
                self.water.tune = crate::editor::water::step_tune(self.water.tune, up, ctrl);
            }
        }
    }

    /// 调整指定对象的线宽 / 模糊半径 / 字号（差分入撤销栈），并同步全局默认值。
    fn adjust_object(&mut self, i: usize, step: f32) {
        let before = self.selected_clip();
        self.doc.begin();
        let changed = {
            let obj = &mut self.doc.objects_mut()[i];
            let changed = match &mut obj.kind {
                // 描边类工具（含直线 / 椭圆 / 手绘，EDT-13/14/15）：线宽连续可调
                Kind::Rect { .. }
                | Kind::Arrow { .. }
                | Kind::Line { .. }
                | Kind::Ellipse { .. }
                | Kind::Freehand { .. } => {
                    let w = (obj.style.width + step).clamp(1.0, 32.0);
                    let changed = (w - obj.style.width).abs() > 0.01;
                    if changed {
                        obj.style.width = w;
                        self.line_width = w;
                    }
                    changed
                }
                Kind::Blur { radius, .. } => {
                    let r = (*radius + step).clamp(4.0, 64.0);
                    let changed = (r - *radius).abs() > 0.01;
                    if changed {
                        *radius = r;
                        self.blur_radius = r;
                    }
                    changed
                }
                // 高亮/聚光：无可调属性
                Kind::Highlight { .. } | Kind::Glow { .. } => false,
                // EDT-12 序号标记：字号连续可调（徽标圆半径由 remeasure 重算）
                Kind::Number { font_size, .. } => {
                    let r = crate::editor::FONT_SIZE_RANGE;
                    let fs = (*font_size + step).clamp(r.0, r.1);
                    let changed = (*font_size - fs).abs() > 0.01;
                    if changed {
                        *font_size = fs;
                        self.number_font_size = fs;
                    }
                    changed
                }
                // 文本：字号连续可调，同步重建测量缓存（EDT-4）
                Kind::Text { font_size, .. } => {
                    let fs =
                        (*font_size + step).clamp(crate::editor::FONT_SIZE_RANGE.0, crate::editor::FONT_SIZE_RANGE.1);
                    let changed = (*font_size - fs).abs() > 0.01;
                    if changed {
                        *font_size = fs;
                        self.font_size = fs;
                    }
                    changed
                }
                // EDT-23 水印：**单个 = 缩放框**（框即尺寸，字随框变，与第二行字号 −/+ 同一套）；
                // **平铺 = 调字号系数**（框是整片选区，缩放它没意义）。
                // 早先单个也调 `tune`，但字早被框高卡住（放大只会被裁、缩小看着没变化）。
                Kind::Watermark { a, b, tile, tune, .. } => {
                    let (up, ctrl) = (step > 0.0, step.abs() > 1.5);
                    if *tile {
                        let next = crate::editor::water::step_tune(*tune, up, ctrl);
                        let changed = (*tune - next).abs() > 1e-4;
                        if changed {
                            *tune = next;
                            self.water.tune = next;
                        }
                        changed
                    } else {
                        match crate::editor::water::scale_box(*a, *b, up) {
                            Some((na, nb)) => {
                                // 夹回选区：否则框跑到暗化区，文字跟着跑出去
                                let (na, nb) = match self.selection {
                                    Some(s) => crate::editor::water::clamp_box(
                                        na,
                                        nb,
                                        (s.x as f32, s.y as f32, s.w as f32, s.h as f32),
                                    ),
                                    None => (na, nb),
                                };
                                *a = na;
                                *b = nb;
                                true
                            }
                            None => false,
                        }
                    }
                }
                Kind::Pixelate { block, .. } => {
                    let next = (*block + step as f32 * 2.0).clamp(4.0, 64.0);
                    let diff = (next - *block).abs() > 1e-3;
                    *block = next;
                    diff
                }
                Kind::Sticker { .. } => false,
            };
            // 非文本对象与未变字号下 remeasure 无操作
            if changed {
                crate::render::text::remeasure(&mut obj.kind);
            }
            changed
        };
        self.doc.commit(changed);
        if !changed {
            return;
        }
        // EDT-23：水印滚轮调字号 / 缩放框会让内容块缓存失效（源图重采样 / DirectWrite 栅格化），
        // 滚动期间先降分辨率，停手 250ms 后恢复（见 `water_preview`）
        if matches!(self.doc.objects().get(i).map(|o| &o.kind), Some(Kind::Watermark { .. })) {
            self.begin_water_preview();
        }
        let after = self.selected_clip();
        let dirty = union_rect(before, after);
        if let Some(d) = dirty {
            self.repaint(expand_rect(d, 4));
        }
        if let Some(bar) = &self.bar {
            // 撤销可用性与字号显示可能变化
            self.repaint(expand_rect(bar.rect, 2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 没命中对象时，滚轮改「已选中的水印」（否则落到「改默认值」，看着像改了又变回去）。
    #[test]
    fn wheel_falls_back_to_selected_watermark() {
        let water = |i: usize| i == 1;
        assert_eq!(selected_water(Some(1), water), Some(1));
        assert_eq!(selected_water(Some(2), water), None, "选中不是水印就不介入");
        assert_eq!(selected_water(None, water), None);
    }
}
