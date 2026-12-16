// SPDX-License-Identifier: GPL-3.0-only
//! 脏区扩展（CAP-3 / EDT-23 / issue #222）：一次重绘最终上屏的区域，要在绘制前按四件事扩张——
//! 悬浮提示整条、**工具栏与弹出面板整块**、选中对象的手柄、与它相交的对象完整包围盒，
//! 否则会出现「画进了 `display` 但没 `present_region`」的残缺 / 残影。
//!
//! 从 `selection/mod.rs` 拆出：加完水印旋转手柄后那边撞了单文件 300 行硬限。

use crate::render;

use super::super::geometry::{SelRect, expand_rect, intersect_rect, text_rect_in, union_rect};
use super::super::objedit;

/// 对象包围框与控制柄的脏区外扩基准值（手柄画在包围盒之外）。
const HANDLE_PAD_BASE: f32 = 12.0;

impl super::super::Overlay {
    /// 二次确认提示整条画进 `display`，脏区若只切过它一部分，未呈现的像素会在后续上屏时被重复合成；
    /// 故与提示相交时把脏区扩到整条提示矩形（OUT-3 / issue #120）。
    pub(super) fn expand_for_hint(&self, r: SelRect) -> SelRect {
        let mut r = match &self.cancel_hint {
            Some(h) if intersect_rect(h.rect, r).is_some() => union_rect(Some(r), Some(h.rect)).unwrap_or(r),
            _ => r,
        };
        // 快速保存提示同理（ADR 0041）：只切过一部分会把残余像素留在屏上
        if let Some(t) = &self.quick.toast
            && intersect_rect(t.rect, r).is_some()
        {
            r = union_rect(Some(r), Some(t.rect)).unwrap_or(r);
        }
        r
    }

    /// 工具栏、弹出面板、提示气泡、文本输入框与尺寸提示都是**整块绘制**的：
    /// `draw_region` 只以「与脏区相交」为条件就整块重画，而 `present_region` 只上传脏区。
    /// 脏区若只切过它们一部分，交集内被换成新内容、交集外仍是上一帧的旧像素 ——
    /// 字号格这种「几位数字叠加在旧数字上」看起来就是乱码，而且不自愈（后续重绘又只传一部分），
    /// 直到整屏重绘（再次截图）才恢复（issue #222）。故相交时一律把脏区扩到整块。
    pub(super) fn expand_for_chrome(&self, r: SelRect) -> SelRect {
        let blocks = [
            self.bar.as_ref().map(|b| b.rect),
            self.font_list.as_ref().map(|p| p.rect),
            self.color_panel.as_ref().map(|p| p.rect),
            self.line_menu.as_ref().map(|m| m.rect()),
            self.badge_menu.as_ref().map(|m| m.rect()),
            self.tip.bubble.as_ref().map(|b| b.rect),
            self.text_edit.as_ref().map(|e| e.region()),
            // 取色浮层（issue #255 / ADR 0055）：整块绘制，相交就必须整块上屏
            self.picker.rect,
        ];
        let mut r = grow_for_blocks(r, blocks.into_iter().flatten(), CHROME_PAD);
        // 尺寸提示（HUD）同样整块绘制：位置由选区几何算出，故在这里现算
        let (w, h) = (self.display.width() as i32, self.display.height() as i32);
        let hud = match self.selection {
            Some(sel) if !self.locked_selection => {
                let bar_h = self.reserved_bar_h();
                let limit = super::super::monitors::work_area_for(sel);
                Some(text_rect_in(sel, w, h, bar_h, self.ui, limit))
            }
            // 窗口吸附的候选尺寸提示（ADR 0037）：没有工具栏，避让高度按 0 算
            _ => self
                .snap
                .candidate
                .map(|c| super::super::snap::candidate_text_rect(c, w, h, self.ui)),
        };
        if let Some(hud) = hud {
            r = grow_for_blocks(r, std::iter::once(hud), 0);
        }
        r
    }

    /// 选中对象的手柄画在包围盒之外，脏区需一并覆盖（否则手柄残缺或残留）。
    pub(super) fn expand_for_selected(&self, r: SelRect) -> SelRect {
        let Some(obj) = self.selected_object() else {
            return r;
        };
        if !render::intersects(&obj.bounds(), (r.x, r.y, r.x + r.w, r.y + r.h)) {
            return r;
        }
        selected_handle_region(r, self.ui.px(HANDLE_PAD_BASE), objedit::rotate_grip_rect(obj, self.ui))
    }

    /// 把脏区扩展到与它相交的所有标注对象的完整包围盒：
    /// 保证被绘制的对象不会画到 `region` 之外，避免像素图与窗口显示不一致。
    pub(super) fn expand_for_objects(&self, r: SelRect) -> SelRect {
        let mut r = r;
        loop {
            let clip = (r.x, r.y, r.x + r.w, r.y + r.h);
            let mut changed = false;
            for obj in self.doc.objects().iter().chain(self.draft.iter()) {
                let bounds = obj.bounds();
                if render::intersects(&bounds, clip) {
                    let c = render::bounds_to_clip(&bounds);
                    let b = SelRect {
                        x: c.0,
                        y: c.1,
                        w: c.2 - c.0,
                        h: c.3 - c.1,
                    };
                    if let Some(u) = union_rect(Some(r), Some(b)) {
                        if u != r {
                            r = u;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                return r;
            }
        }
    }
}

/// 整块绘制元素的外扩量（与 `draw_region` 绘制判据里的 `expand_rect(rect, 2)` 一致）。
const CHROME_PAD: i32 = 2;

/// 与 `r` 相交（外扩 `pad`）的整块元素一律并进 `r`：**画多少就必须上屏多少**。
fn grow_for_blocks(r: SelRect, blocks: impl Iterator<Item = SelRect>, pad: i32) -> SelRect {
    let mut r = r;
    for block in blocks {
        let block = expand_rect(block, pad);
        if intersect_rect(block, r).is_some() {
            r = union_rect(Some(r), Some(block)).unwrap_or(r);
        }
    }
    r
}

/// 选中对象手柄所在的脏区：区域外扩 `pad`，水印再并上旋转手柄矩形（EDT-23）。
///
/// 旋转手柄站在框顶边外 `ROTATE_GRIP_BASE`(20px)，比 `pad`(12px) 更远：
/// 不并进来，它会**被画进 `display` 但不进脏区**，`present_region` 不会上传它——
/// 用户看到的就是「刚画完水印，旋转手柄不在」。
fn selected_handle_region(r: SelRect, pad: i32, grip: Option<SelRect>) -> SelRect {
    let r = expand_rect(r, pad);
    match grip {
        Some(g) => union_rect(Some(r), Some(g)).unwrap_or(r),
        None => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// issue #222：脏区只切过工具栏一部分时必须扩到整块。
    /// 否则 `toolbar::draw` 把整条工具栏画进 `display`、`present_region` 只传切过的那一块，
    /// 屏上就成了「上半是新数字、下半还是旧数字」的乱码（用户反馈的字体大小格子）。
    #[test]
    fn partial_overlap_grows_to_whole_block() {
        let bar = SelRect {
            x: 100,
            y: 200,
            w: 700,
            h: 67,
        };
        let digit_cell = SelRect {
            x: 390,
            y: 237,
            w: 34,
            h: 30,
        };
        // 脏区底边切过第二行（含字号格）：必须扩到整条工具栏
        let cut = SelRect {
            x: 100,
            y: 200,
            w: 700,
            h: 45,
        };
        assert!(intersect_rect(cut, digit_cell).is_some(), "前提：脏区确实切过字号格");
        let grown = grow_for_blocks(cut, std::iter::once(bar), CHROME_PAD);
        assert!(
            grown.y + grown.h >= bar.y + bar.h + CHROME_PAD,
            "必须盖到工具栏底边：{grown:?} vs {bar:?}"
        );
        assert_eq!(grown.x, bar.x - CHROME_PAD);
        assert_eq!(grown.w, bar.w + CHROME_PAD * 2);

        // 完全不相交：原样返回（不能无脑扩，否则每次输入框重绘都整条工具栏上屏）
        let far = SelRect {
            x: 0,
            y: 0,
            w: 50,
            h: 50,
        };
        assert_eq!(grow_for_blocks(far, std::iter::once(bar), CHROME_PAD), far);

        // 已经完全包含：不缩也不动
        let whole = expand_rect(bar, CHROME_PAD);
        assert_eq!(grow_for_blocks(whole, std::iter::once(bar), CHROME_PAD), whole);
    }

    /// EDT-23：水印旋转手柄站在框外 20px 以上，比通用手柄外扩量(12px)远——
    /// 脏区只外扩 12 的话手柄画得出来但上不了屏（用户反馈：新画的水印没有旋转手柄）。
    #[test]
    fn selected_dirty_region_includes_rotate_grip() {
        let obj = SelRect {
            x: 100,
            y: 100,
            w: 200,
            h: 100,
        };
        let grip = SelRect {
            x: 190,
            y: 62,
            w: 20,
            h: 50,
        };
        // 无手柄（普通对象）：只外扩 pad
        let plain = selected_handle_region(obj, 12, None);
        assert_eq!(plain, expand_rect(obj, 12));
        assert!(plain.y > grip.y, "不并手柄时够不到它：{plain:?}");
        // 有水印手柄：矩形必须盖到它
        let with_grip = selected_handle_region(obj, 12, Some(grip));
        assert!(
            with_grip.y <= grip.y && with_grip.x <= grip.x && with_grip.y + with_grip.h >= grip.y + grip.h,
            "旋转手柄必须进脏区：{with_grip:?} vs {grip:?}"
        );
    }
}
