// SPDX-License-Identifier: GPL-3.0-only
//! 工具栏落点（ADR 0059）：先把工具栏夹进**选区所在显示器的工作区**，再在夹过的
//! 纵向区间里决定「贴选区下方还是翻到上方」。
//!
//! 从 `layout` 拆出，保证单文件不超过 300 行。

use crate::overlay::geometry::{SelRect, info_offset, info_text_below, info_text_h};
use crate::overlay::ui::Ui;

/// 算出工具栏左上角。
///
/// `bounds` 是该显示器的**工作区**（覆盖层客户区坐标，已扣掉任务栏），调用方在 `limit` 为
/// `None` 时自己填整个虚拟桌面。`screen_h` 恒为虚拟屏高，只参与 `info_text_below` 的同侧判定
/// ——与 `geometry::text_rect` 保持同一口径，两处分叉会出现「文字放下面、工具栏也放下面」
/// 直接叠在一起。
pub(super) fn place(
    sel: SelRect,
    bounds: SelRect,
    screen_h: i32,
    total_h: i32,
    w: i32,
    show_output: bool,
    ui: Ui,
) -> (i32, i32) {
    let margin = ui.px(4.0);
    let (lo_x, hi_x) = (
        bounds.x + margin,
        (bounds.x + bounds.w - margin).max(bounds.x + margin + 1),
    );
    let (lo_y, hi_y) = (
        bounds.y + ui.px(2.0),
        (bounds.y + bounds.h - margin).max(bounds.y + ui.px(2.0) + 1),
    );
    // 横跨两块屏时选区中线落在哪块屏，工具栏就整块留在那块屏：否则它会贴着选区左边缘
    // 停在接缝上，一半在左屏一半在右屏（两屏缩放不同时更明显）。
    // 极窄的屏（工作区比工具栏还窄）退化成「至少留 1px」，总比画到隔壁屏上好。
    let x = sel.x.clamp(lo_x, (hi_x - w).max(lo_x));

    // 贴图编辑模式（`show_output == false`）不画信息文字，也不为它预留空间。
    let offset = info_offset(ui);
    let text_below = show_output && info_text_below(sel, screen_h, total_h, ui);
    let below = sel.y + sel.h + offset + if text_below { info_text_h(ui) } else { 0 };
    let y_raw = if below + total_h + margin <= hi_y {
        below
    } else if !show_output || text_below {
        // 文字在下方（或压根没有文字）：工具栏挪到选区上方，不会碰到文字
        (sel.y - offset - total_h).max(lo_y)
    } else {
        // 文字在上方：优先挪到文字之上；上方真放不下（选区贴着屏顶）才退到工作区底部
        let above_text = sel.y - info_text_h(ui) - offset - offset - total_h;
        if above_text >= lo_y {
            above_text
        } else {
            (hi_y - total_h).max(lo_y)
        }
    };
    // 翻到上方仍出界（选区贴着屏顶）时夹回来：贴住这块屏的顶边，而不是画到隔壁屏上。
    (x, y_raw.clamp(lo_y, (hi_y - total_h).max(lo_y)))
}
