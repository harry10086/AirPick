// SPDX-License-Identifier: GPL-3.0-only
//! 选区更新与统一脏区重绘（CAP-2/3、PRD 6.3.2）：
//! 底图复位 → 标注对象 → 选中箭头的控制柄 → 选区装饰 → 工具栏，一次 `repaint` 完成并上屏。
//! 选区边框、手柄与聚光恢复的绘制见 `draw`。

mod dirty;
mod draw;
mod overlays;

use super::geometry::{SelRect, expand_rect, intersect_rect, same_rect, text_rect_in, union_rect};
use super::objedit;
use super::pick::draw_curve_handles;
use super::surface::{blit_region, draw_info_text, restore_region};
use super::{textinput, toolbar};
use crate::render;

use draw::{draw_handles, draw_rect, restore_glow};

/// 脏区域外扩基准值（覆盖边框、手柄与信息文字）。
const DIRTY_PAD_BASE: f32 = 60.0;

impl super::Overlay {
    /// 选区脏区外扩量（手柄、边框与信息文字都画在选区之外）。
    pub(super) fn dirty_pad(&self) -> i32 {
        self.ui.px(DIRTY_PAD_BASE)
    }

    /// 工具栏布局条件（EDT-16）：元素显隐来自设置，文本第二行的需求与贴图编辑模式叠加在其上。
    /// 放在这里而不是 `font`：它描述的是**整个工具栏**的显隐条件，不是字体的事。
    pub(super) fn toolbar_shown(&self) -> toolbar::Shown<'_> {
        toolbar::Shown {
            vis: &self.visibility,
            second: self.second_row(),
            show_output: !self.locked_selection,
            show_move: true,
            // issue #254：框选 / 拖手柄 / 平移选区期间工具栏先让位，松手再出现
            hidden: self.drag.is_some(),
        }
    }

    /// 装入新工具栏并记住它的高度（issue #254）：拖拽期间 `bar` 为 `None`，
    /// 尺寸提示仍要按「工具栏在时的高度」避让，否则拖拽一开始那行「宽 × 高」就会跳一下。
    pub(super) fn set_bar(&mut self, bar: Option<toolbar::Toolbar>) {
        if let Some(b) = &bar {
            self.bar_h = b.rect.h;
        }
        self.bar = bar;
    }

    /// 尺寸提示的避让高度（PRD 6.3 / issue #254）：工具栏在时就是它的高度；
    /// 拖拽隐藏期间沿用上一次的高度；平时没有工具栏就是 0。
    pub(super) fn reserved_bar_h(&self) -> i32 {
        match &self.bar {
            Some(b) => b.rect.h,
            None if self.drag.is_some() => self.bar_h,
            None => 0,
        }
    }

    /// 拖拽开始 / 结束时重算工具栏（issue #254）：拖拽中整条不画，松手立刻回来。
    pub(super) fn sync_toolbar_visibility(&mut self) {
        // issue #255 / ADR 0055：拖拽期间取色浮层也要收起来
        self.sync_picker_visibility();
        let Some(sel) = self.selection else {
            return;
        };
        let before = self.bar.as_ref().map(|b| b.rect);
        let (vw, vh) = (self.display.width() as i32, self.display.height() as i32);
        let suppress_bar =
            self.auto_open_studio && !self.locked_selection && self.phase == super::interaction::Phase::Selecting;
        let limit = (!self.locked_selection)
            .then(|| super::monitors::work_area_for(sel))
            .flatten();
        let new = if suppress_bar {
            None
        } else {
            toolbar::layout_in(sel, vw, vh, &self.toolbar_shown(), self.ui, limit)
        };
        let after = new.as_ref().map(|b| b.rect);
        self.set_bar(new);
        if before == after {
            return;
        }
        let old_tip = self.reset_tip().map(|r| expand_rect(r, 2));
        let dirty = union_rect(
            union_rect(before.map(|r| expand_rect(r, 2)), after.map(|r| expand_rect(r, 2))),
            old_tip,
        );
        let dirty = union_rect(
            dirty,
            Some(text_rect_in(sel, vw, vh, self.reserved_bar_h(), self.ui, limit)),
        );
        if let Some(d) = dirty {
            self.repaint(d);
        }
    }

    /// 更新选区并做脏矩形增量重绘（PRD 6.3.2）：
    /// 只处理旧/新选区的装饰与工具栏区域，避免每次鼠标移动全屏重绘。
    pub(super) fn set_selection(&mut self, new: Option<SelRect>) {
        if same_rect(self.selection, new) {
            return;
        }
        let (vw, vh) = (self.display.width() as i32, self.display.height() as i32);
        let old = self.selection;
        self.selection = new;
        // 工具栏随选区重建：悬停目标与气泡作废（EDT-10）
        let old_tip = self.reset_tip().map(|r| expand_rect(r, 2));
        // 选区变化后字体面板的位置失效（EDT-4）：收起并连旧区域一起重绘
        let old_chrome = self.chrome_rect();
        self.font_list = None;
        self.color_panel = None;
        self.line_menu = None;
        self.badge_menu = None;
        let suppress_bar =
            self.auto_open_studio && !self.locked_selection && self.phase == super::interaction::Phase::Selecting;
        let new_limit = new
            .filter(|_| !self.locked_selection)
            .and_then(super::monitors::work_area_for);
        let old_limit = old
            .filter(|_| !self.locked_selection)
            .and_then(super::monitors::work_area_for);
        let new_bar = if suppress_bar {
            None
        } else {
            new.and_then(|s| toolbar::layout_in(s, vw, vh, &self.toolbar_shown(), self.ui, new_limit))
        };
        self.set_bar(new_bar);
        let new_chrome = self.chrome_rect();

        let mut dirty: Option<SelRect> = None;
        let bar_h = self.reserved_bar_h();
        let pad = self.dirty_pad();
        for r in [
            old.map(|o| expand_rect(o, pad)),
            new.map(|n| expand_rect(n, pad)),
            old.map(|o| text_rect_in(o, vw, vh, bar_h, self.ui, old_limit)),
            new.map(|n| text_rect_in(n, vw, vh, bar_h, self.ui, new_limit)),
            old_chrome.map(|b| expand_rect(b, 2)),
            new_chrome.map(|b| expand_rect(b, 2)),
            old_tip,
        ]
        .into_iter()
        .flatten()
        {
            dirty = union_rect(dirty, Some(r));
        }
        if let Some(d) = dirty {
            self.repaint(d);
        }
    }

    /// 重绘指定区域并上屏（PRD 6.3.2 脏矩形）：
    /// 1) 底图复位（选区外恢复暗图、选区内回贴原图）2) 重绘标注 3) 选区装饰 4) 工具栏。
    pub(super) fn repaint(&mut self, r: SelRect) {
        if let Some(region) = self.draw_region(r) {
            self.present_region(region);
        }
    }

    /// 只把区域画进 `display`、不上屏（ADR 0037）。
    /// 覆盖层**尚未显示**时先把首帧内容备好：否则首帧先上一次全暗（`UpdateWindow` 的全窗 WM_PAINT）、
    /// 紧接着窗口吸附再把候选区改成半亮，用户会看到「明亮 → 极暗 → 半暗」两步变化。
    /// 返回实际生效的脏区（已被夹到画布内）；全在画布外时返回 `None`。
    pub(super) fn draw_region(&mut self, r: SelRect) -> Option<SelRect> {
        let _frame = crate::perf::frame();
        let r = self.expand_for_objects(r);
        let r = self.expand_for_selected(r);
        let r = self.expand_for_hint(r);
        // 工具栏 / 弹出面板 / 提示 / 尺寸提示是整块绘制的：相交就必须整块上屏（issue #222）
        let r = self.expand_for_chrome(r);
        let (w, h) = (self.display.width() as i32, self.display.height() as i32);
        let x0 = r.x.clamp(0, w);
        let y0 = r.y.clamp(0, h);
        let x1 = (r.x + r.w).clamp(0, w);
        let y1 = (r.y + r.h).clamp(0, h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let region = SelRect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };

        // 1) 底图复位（CAP-3：预生成暗图 + 选区回贴原图）
        // 首帧例外：`display` 初始内容就是 `dimmed`，无需回贴（省一次全屏拷贝）。
        // 聚光模式：选区内保持暗图，仅聚光对象/草稿区域恢复原图亮度（其余区域继续暗化）。
        // 判断包含正在拖拽的草稿，保证第一笔拖动时即进入暗化状态。
        let first_paint = self.first_paint;
        self.first_paint = false;
        if !first_paint {
            restore_region(&mut self.display, &self.dimmed, region);
        }
        if let Some(sel) = self.selection {
            if let Some(overlap) = intersect_rect(region, sel) {
                let glow_on = self
                    .doc
                    .objects()
                    .iter()
                    .chain(self.draft.iter())
                    .any(|o| matches!(o.kind, crate::editor::Kind::Glow { .. }));
                if glow_on {
                    // 逐个恢复聚光区域（草稿也包含在内；与 overlap 求交后回贴原图）
                    for obj in self.doc.objects().iter().chain(self.draft.iter()) {
                        if let crate::editor::Kind::Glow { a, b, corner } = obj.kind {
                            // 重新计算区域四边（floor/ceil 取整，不能用截断：浮点值可能为负或非整数）
                            let (gx0, gy0) = (a.x.min(b.x).floor(), a.y.min(b.y).floor());
                            let (gx1, gy1) = (a.x.max(b.x).ceil(), a.y.max(b.y).ceil());
                            let gr = SelRect {
                                x: gx0 as i32,
                                y: gy0 as i32,
                                w: (gx1 - gx0) as i32,
                                h: (gy1 - gy0) as i32,
                            };
                            if let Some(part) = intersect_rect(overlap, gr) {
                                restore_glow(&mut self.display, &self.original, part, (gx0, gy0, gx1, gy1), corner);
                            }
                        }
                    }
                } else if self.selection_corner >= 0.5 {
                    let frect = (
                        sel.x as f32,
                        sel.y as f32,
                        (sel.x + sel.w) as f32,
                        (sel.y + sel.h) as f32,
                    );
                    restore_glow(&mut self.display, &self.original, overlap, frect, self.selection_corner);
                } else {
                    blit_region(&mut self.display, &self.original, overlap);
                }
            }
        } else if self.snap.candidate.is_some() {
            // 1b) 窗口吸附候选（CAP-6 / ADR 0037 / ADR 0039）：亮度三档
            //     「桌面暗 < 窗口半亮 < 控件全亮」，细节见 `snap::shade_candidate`。
            //     候选只在没有选区时存在（`Overlay::snap_enabled`），与选区互斥。
            super::snap::shade_candidate(&mut self.display, &self.original, region, &self.snap);
        }
        // 2) 标注对象（含正在拖拽的草稿）；二次编辑中的文本对象隐藏，由输入框呈现（EDT-4）
        render::draw_objects(
            &mut self.display,
            self.doc.objects(),
            self.draft.as_ref(),
            self.text_edit.as_ref().and_then(|e| e.obj_index),
            (x0, y0, x1, y1),
        );
        // 2b) 选中对象的包围框与八向控制柄（EDT-7），箭头另画曲线控制柄（EDT-3）；
        // 仅屏幕显示，不进导出烘焙
        if let Some(obj) = self.selected_object().cloned()
            && render::intersects(&obj.bounds(), (x0, y0, x1, y1))
        {
            objedit::draw_frame(&mut self.display, &obj, self.ui);
            draw_curve_handles(&mut self.display, &obj, self.ui);
        }
        // 2c) 文本输入框（EDT-4；仅屏幕显示，提交后为对象）
        let edit_color = self.current_color();
        if let Some(edit) = &self.text_edit {
            if intersect_rect(expand_rect(edit.region(), 2), region).is_some() {
                textinput::draw_edit(&mut self.display, edit, edit_color, self.ui);
            }
        }
        // 3) 选区边框与手柄（只在与选区装饰区域相交时重画）
        if let Some(sel) = self.selection {
            if intersect_rect(expand_rect(sel, self.dirty_pad()), region).is_some() {
                draw_rect(&mut self.display, sel, self.selection_corner, self.ui);
                draw_handles(&mut self.display, sel, self.ui);
            }
        } else if let Some(cand) = self.snap.candidate
            && intersect_rect(expand_rect(cand, 2), region).is_some()
        {
            // 3b) 候选框：只有一条强调色细边，不画手柄（预览不是已确认）
            super::snap::draw_candidate(&mut self.display, cand, self.snap.corner, self.ui);
        }
        // 4) 工具栏
        let state = self.bar_state();
        if let Some(bar) = &self.bar {
            if intersect_rect(expand_rect(bar.rect, 2), region).is_some() {
                toolbar::draw(&mut self.display, bar, &state, self.palette);
            }
        }
        // 5) 字体列表面板（EDT-4）：位于工具栏之外，需单独覆盖
        if let Some(rect) = self.font_list.as_ref().map(|p| p.rect)
            && intersect_rect(expand_rect(rect, 2), region).is_some()
        {
            let (family, ..) = self.font_state();
            let panel = self.font_list.clone().expect("已判定为 Some");
            toolbar::fontlist::render(&mut self.display, &panel, &family, self.palette);
        }
        // 5b) 取色面板（EDT-7，issue #73）：同样位于工具栏之外
        if let Some(rect) = self.color_panel.as_ref().map(|p| p.rect)
            && intersect_rect(expand_rect(rect, 2), region).is_some()
            && let Some(panel) = self.color_panel.as_ref()
        {
            toolbar::colorpanel::render(&mut self.display, panel, self.palette);
        }
        // 5c) 线型下拉（EDT-18）：在工具栏上方 / 下方，需单独覆盖
        if let Some(rect) = self.line_menu.as_ref().map(|m| m.rect())
            && intersect_rect(expand_rect(rect, 2), region).is_some()
            && let Some(menu) = self.line_menu.as_ref()
        {
            toolbar::linemenu::render(&mut self.display, menu, self.line_style, self.palette);
        }
        // 5d) 徽标形态下拉（EDT-20）：同上，同样在工具栏之外
        if let Some(rect) = self.badge_menu.as_ref().map(|m| m.rect())
            && intersect_rect(expand_rect(rect, 2), region).is_some()
            && let Some(menu) = self.badge_menu.as_ref()
        {
            toolbar::badgemenu::render(&mut self.display, menu, self.badge_mark, self.palette);
        }
        // 6) 选区尺寸提示（HUD）：走 DirectWrite 栅格化，与工具栏文字同一套渲染。
        //    贴图编辑模式（ADR 0028）不需要尺寸提示；工具栏也不再为它预留空间（见 toolbar::layout_ex）
        if let Some(sel) = self.selection
            && !self.locked_selection
        {
            let bar_h = self.reserved_bar_h();
            let limit = super::monitors::work_area_for(sel);
            let tr = text_rect_in(sel, w, h, bar_h, self.ui, limit);
            if intersect_rect(tr, region).is_some() {
                draw_info_text(&mut self.display, tr, sel, self.ui);
            }
        } else if let Some(cand) = self.snap.candidate {
            // 候选没有工具栏，避让高度按 0 算；尺寸提示夹回屏内（贴底候选也不丢，ADR 0037）
            let r = super::snap::candidate_text_rect(cand, w, h, self.ui);
            if intersect_rect(r, region).is_some() {
                draw_info_text(&mut self.display, r, cand, self.ui);
            }
        }
        // 7) 屏显悬浮元素（提示气泡 / 二次确认 / 快速保存轻提示）：见 `overlays`
        self.draw_floaters(region);
        Some(region)
    }
}

#[cfg(test)]
mod tests {
    use super::super::geometry::same_rect;
    use super::SelRect;

    /// EDT-23：水印旋转手柄站在框外 20px 以上，比通用手柄外扩量(12px)远——
    /// 脏区只外扩 12 的话手柄画得出来但上不了屏。判定在 `selection::dirty`。
    #[test]
    fn selection_dirty_covers_old_and_new() {
        // 简单回归：set_selection 依赖 same_rect 判断无变化
        assert!(same_rect(None, None));
        assert!(same_rect(
            Some(SelRect { x: 0, y: 0, w: 1, h: 1 }),
            Some(SelRect { x: 0, y: 0, w: 1, h: 1 })
        ));
        assert!(!same_rect(None, Some(SelRect { x: 0, y: 0, w: 1, h: 1 })));
    }
}
