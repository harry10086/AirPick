// SPDX-License-Identifier: GPL-3.0-only
//! 圆角矩形元素自动识别与透明圆角裁切：
//! 1) 顶层窗口：读取 Win11 DWM `DWMWA_WINDOW_CORNER_PREFERENCE` + 窗口 DPI，精确换算 8dip / 4dip 圆角像素；
//! 2) 内部 UI 卡片 / 按钮 / 网页元素（UIA 子控件或自绘无边框窗口）：只扫描四角 `32×32` 区域做切点 + 圆弧一致性拟合（< 0.1ms）；
//! 3) 导出裁切：复用 `crate::render::mask::corner_coverage` 仅处理四个 `r×r` 角落，保留完整抗锯齿透明通道。

use std::mem::size_of;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND, DWMWCP_ROUND,
    DWMWCP_ROUNDSMALL, DwmGetWindowAttribute,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::IsZoomed;

use super::super::geometry::SelRect;
use crate::render::mask;

/// 像素圆角检测允许的最大圆角半径（物理像素）。
const MAX_DETECT_RADIUS: i32 = 32;
/// 像素圆角检测允许的最小圆角半径（小于 3px 视觉上近乎直角，易受 1px 边框干扰）。
const MIN_DETECT_RADIUS: i32 = 3;

/// 自动识别候选元素的圆角半径（物理像素）：
/// - 顶层窗口优先查 Win11 DWM 属性；若 DWM 返回 0（如自绘圆角无边框窗）则回退像素边角拟合；
/// - UIA 子控件直接走像素边角拟合。
pub(in crate::overlay) fn detect_candidate_corner(
    original: &Pixmap,
    hwnd: isize,
    rect: SelRect,
    is_window_level: bool,
) -> f32 {
    if is_window_level {
        let dwm_r = detect_window_corner(hwnd);
        if dwm_r >= 1.0 {
            return dwm_r;
        }
    }
    detect_pixel_corner(original, rect)
}

/// 计算 Win11 非最大化圆角窗口的 DWM 1dip 半透明外描边像素宽度（100%~150% DPI 为 1px，200% DPI 为 2px）。
/// `DWMWA_EXTENDED_FRAME_BOUNDS` 包含这圈外描边，直接按它裁剪会在四边漏出 1px 底层背景；
/// 内缩该宽度后，选区紧贴窗口实心内容边缘，与圆角同心且零背景渗漏。
pub(in crate::overlay) fn win11_border_inset(hwnd_raw: isize) -> i32 {
    if detect_window_corner_raw(hwnd_raw).is_none() {
        return 0;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi >= 192 { 2 } else { 1 }
}

/// 读取 Win11 顶层窗口的 DWM 圆角偏好并按窗口 DPI 换算为内缩后的同心圆角半径（物理像素）。
/// 最大化窗口、显式禁用圆角的窗口、或不支持该属性的旧系统一律返回 `0.0`。
pub(in crate::overlay) fn detect_window_corner(hwnd_raw: isize) -> f32 {
    let Some((dip, scale)) = detect_window_corner_raw(hwnd_raw) else {
        return 0.0;
    };
    let inset = if scale >= 2.0 { 2.0 } else { 1.0 };
    (dip * scale - inset).round().max(1.0)
}

fn detect_window_corner_raw(hwnd_raw: isize) -> Option<(f32, f32)> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        if IsZoomed(hwnd).as_bool() {
            return None;
        }
        let mut pref = DWM_WINDOW_CORNER_PREFERENCE(0);
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw mut pref).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        )
        .is_err()
        {
            return None;
        }
        let dip = match pref {
            p if p == DWMWCP_DONOTROUND => return None,
            p if p == DWMWCP_ROUNDSMALL => 4.0,
            p if p == DWMWCP_ROUND || p == DWMWCP_DEFAULT => 8.0,
            _ => return None,
        };
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        Some((dip, scale))
    }
}

/// 轻量像素边角拟合：只检查 `rect` 的 4 个角区，识别卡片/弹窗/按钮等圆角矩形的像素半径。
/// 要求四角切点对称且通过 1/4 圆弧内外一致性校验，宁可漏判也不误切直角元素。
pub(in crate::overlay) fn detect_pixel_corner(original: &Pixmap, rect: SelRect) -> f32 {
    let (pw, ph) = (original.width() as i32, original.height() as i32);
    if rect.w < 16 || rect.h < 16 || rect.x < 0 || rect.y < 0 || rect.x + rect.w > pw || rect.y + rect.h > ph {
        return 0.0;
    }
    let max_r = MAX_DETECT_RADIUS.min(rect.w / 3).min(rect.h / 3);
    if max_r < MIN_DETECT_RADIUS {
        return 0.0;
    }
    let data = original.data();
    let stride = original.width() as usize;
    let px_at = |x: i32, y: i32| -> [u8; 3] {
        let off = (y as usize * stride + x as usize) * 4;
        [data[off], data[off + 1], data[off + 2]]
    };

    // 四个角：(起点 x, 起点 y, x 向内步进, y 向内步进)
    let corners = [
        (rect.x, rect.y, 1, 1),
        (rect.x + rect.w - 1, rect.y, -1, 1),
        (rect.x, rect.y + rect.h - 1, 1, -1),
        (rect.x + rect.w - 1, rect.y + rect.h - 1, -1, -1),
    ];

    let mut radii = [0i32; 4];
    for (ci, &(cx, cy, sx, sy)) in corners.iter().enumerate() {
        let bg = px_at(cx, cy);
        // 沿水平边与垂直边向内扫描，寻找首次明显偏离外角背景色的位置
        let mut dx = 0;
        while dx <= max_r && color_dist(px_at(cx + sx * dx, cy), bg) <= 22 {
            dx += 1;
        }
        let mut dy = 0;
        while dy <= max_r && color_dist(px_at(cx, cy + sy * dy), bg) <= 22 {
            dy += 1;
        }
        if dx < MIN_DETECT_RADIUS || dy < MIN_DETECT_RADIUS || dx > max_r || dy > max_r {
            return 0.0;
        }
        if (dx - dy).abs() > 3 {
            return 0.0;
        }
        radii[ci] = (dx + dy + 1) / 2;
    }

    // 四个角半径需基本一致（避免把不规则图形误判为圆角矩形）
    let min_r = *radii.iter().min().unwrap();
    let max_found = *radii.iter().max().unwrap();
    if max_found - min_r > 3 {
        return 0.0;
    }
    // 像素扫描测得的是第 0 行（距顶边约 c = 0.5px）上圆弧的切点距离 d；
    // 由圆方程 (R - d)^2 + (R - c)^2 = R^2 反解真实圆角半径：R = (d + c) + sqrt(2*d*c)
    let d_avg = (radii.iter().sum::<i32>() as f32 / 4.0 - 0.5).max(1.0);
    let r = (d_avg + 0.5 + d_avg.sqrt())
        .round()
        .clamp(3.0, MAX_DETECT_RADIUS as f32);

    // 1/4 圆弧内外校验：沿 45° 对角线，圆弧外侧（0.25r 处）应仍接近背景色，
    // 圆弧内侧（0.70r 处，即圆心方向内侧）应已进入前景元素（明显偏离背景色）。
    // 注：圆角外顶点到圆弧沿 45° 的距离为 r * (1 - √2/2) ≈ 0.293r，
    // 但在直角坐标系中，从顶点走 (0.20r, 0.20r) 在弧外，走 (0.65r, 0.65r) 稳在弧内。
    for &(cx, cy, sx, sy) in &corners {
        let bg = px_at(cx, cy);
        let out_d = ((r * 0.18).floor() as i32).max(0);
        let in_d = ((r * 0.65).ceil() as i32).max(2);
        let p_out = px_at(cx + sx * out_d, cy + sy * out_d);
        let p_in = px_at(cx + sx * in_d, cy + sy * in_d);
        if color_dist(p_out, bg) > 28 || color_dist(p_in, bg) <= 24 {
            return 0.0;
        }
    }
    r
}

/// 将 `pixmap` 的四个角落按 `radius` 做抗锯齿透明裁切（仅遍历四角 `r×r` 像素）。
pub(in crate::overlay) fn apply_round_mask(pixmap: &mut Pixmap, radius: f32) {
    let (w, h) = (pixmap.width(), pixmap.height());
    let rect = (0.0, 0.0, w as f32, h as f32);
    let r = mask::clamp_radius(rect, radius.max(0.0));
    if r < 0.5 {
        return;
    }
    let ws = w as usize;
    let hs = h as usize;
    let rc = (r.ceil() as usize + 1).min(ws).min(hs);
    let data = pixmap.data_mut();
    let y_ranges = [0..rc, hs.saturating_sub(rc)..hs];
    let x_ranges = [0..rc, ws.saturating_sub(rc)..ws];
    for yr in &y_ranges {
        for y in yr.clone() {
            let py = y as f32 + 0.5;
            let row = y * ws;
            for xr in &x_ranges {
                for x in xr.clone() {
                    let px = x as f32 + 0.5;
                    let cov = mask::corner_coverage(px, py, rect, r);
                    if cov >= 1.0 {
                        continue;
                    }
                    let off = (row + x) * 4;
                    if cov <= 0.0 {
                        data[off..off + 4].fill(0);
                    } else {
                        for c in 0..4 {
                            data[off + c] = (data[off + c] as f32 * cov).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn color_dist(a: [u8; 3], b: [u8; 3]) -> i32 {
    (a[0] as i32 - b[0] as i32).abs() + (a[1] as i32 - b[1] as i32).abs() + (a[2] as i32 - b[2] as i32).abs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    fn make_card_scene(radius: f32, bg: [u8; 4], card: [u8; 4]) -> (Pixmap, SelRect) {
        let mut pm = Pixmap::new(240, 180).unwrap();
        pm.fill(Color::from_rgba8(bg[0], bg[1], bg[2], bg[3]));
        let r = SelRect {
            x: 20,
            y: 20,
            w: 200,
            h: 140,
        };
        crate::overlay::shape::rounded_rect(&mut pm, r, radius, card, None);
        (pm, r)
    }

    #[test]
    fn sharp_rect_returns_zero() {
        let (pm, r) = make_card_scene(0.0, [240, 240, 245, 255], [40, 45, 55, 255]);
        assert_eq!(detect_pixel_corner(&pm, r), 0.0);
    }

    #[test]
    fn detects_rounded_card_radii() {
        for want in [8.0f32, 12.0, 16.0] {
            let (pm, r) = make_card_scene(want, [242, 244, 248, 255], [32, 36, 44, 255]);
            let got = detect_pixel_corner(&pm, r);
            assert!((got - want).abs() <= 2.0, "圆角 {want}px 识别偏差过大：got={got}");
        }
    }

    #[test]
    fn apply_round_mask_clears_outer_corners_and_keeps_center() {
        let mut pm = Pixmap::new(100, 80).unwrap();
        pm.fill(Color::from_rgba8(200, 50, 50, 255));
        apply_round_mask(&mut pm, 12.0);
        // 四个外顶点完全透明
        for (x, y) in [(0, 0), (99, 0), (0, 79), (99, 79)] {
            assert_eq!(pm.pixel(x, y).unwrap().alpha(), 0, "({x},{y}) 应为透明");
        }
        // 中心像素保持不透明
        assert_eq!(pm.pixel(50, 40).unwrap().alpha(), 255);
    }
}
