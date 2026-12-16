// SPDX-License-Identifier: GPL-3.0-only
//! 覆盖层坐标下的显示器边界（多屏）。
//!
//! 覆盖层窗口横跨整个虚拟屏幕，因此 `SelRect` 用的是**虚拟桌面坐标**
//! （原点在 `SM_XVIRTUALSCREEN`，左上那块屏的左上角不一定是 (0,0)）。
//!
//! 布局（`toolbar::layout_ex`）过去拿 `screen_w / screen_h` 当边界，而那是整个
//! 虚拟桌面的尺寸：跨屏截图时工具栏可以落在两屏接缝上，一半在左屏、一半在右屏；
//! 两块屏缩放不同时更明显（左半按 100%、右半按 150% 画，像被切开）。
//!
//! 这里给出「选区所在那块显示器的工作区」，换算回覆盖层客户区坐标，布局按它收边。

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

use super::geometry::SelRect;

/// 虚拟桌面原点：覆盖层客户区 (0,0) 对应的屏幕坐标。
///
/// 多屏时左/上可能有负坐标屏，`(0,0)` 屏幕坐标落在那块屏上，不能当原点用。
pub(super) fn virtual_origin() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)) }
}

/// 选区所在显示器的工作区，已换算成覆盖层客户区坐标。
///
/// 取「与选区相交面积最大」的那块屏（`MonitorFromRect` 的语义，无相交时取最近）。
/// 这样跨屏拖动选区时工具栏不会在两块屏之间来回跳，而是跟着占得多的那块。
/// 任一步失败返回 `None`，调用方退回「整个虚拟桌面」的旧行为。
pub(super) fn work_area_for(sel: SelRect) -> Option<SelRect> {
    let (vx, vy) = virtual_origin();
    let rect = RECT {
        left: vx + sel.x,
        top: vy + sel.y,
        right: vx + sel.x + sel.w,
        bottom: vy + sel.y + sel.h,
    };
    unsafe {
        let mon = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        if mon.0.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        let w = info.rcWork;
        Some(SelRect {
            x: w.left - vx,
            y: w.top - vy,
            w: (w.right - w.left).max(1),
            h: (w.bottom - w.top).max(1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实显示器上取到的边界必须落在某个合法矩形里：
    /// 宽高为正，且能包住选区的中心点（`MonitorFromRect` 的最近语义保证不跑偏）。
    #[test]
    fn work_area_contains_selection_center() {
        let sel = SelRect {
            x: 100,
            y: 100,
            w: 200,
            h: 120,
        };
        let Some(a) = work_area_for(sel) else {
            return; // 无显示器（CI / 无头会话）：跳过
        };
        assert!(a.w > 0 && a.h > 0, "工作区尺寸应为正：{a:?}");
        let (cx, cy) = (sel.x + sel.w / 2, sel.y + sel.h / 2);
        assert!(
            cx >= a.x && cx <= a.x + a.w && cy >= a.y && cy <= a.y + a.h,
            "选区中心 {cx},{cy} 不在工作区 {a:?} 内"
        );
    }
}
