// SPDX-License-Identifier: GPL-3.0-only
//! 取色放大镜（issue #255 / ADR 0055 §6）：把准心周围的 `original` 像素按整数倍放大，
//! 叠黑色网格 + **中心格强调框**，让用户能**看准单个像素**。
//!
//! 为什么必须画网格：纯放大的色块只是一片颜色，判断不出「我现在对准的是哪一个像素」。
//! 网格线是唯一能定量读位置的东西（PixPin 的做法，用户提供的参考截图里也是黑网格 + 蓝十字）。
//!
//! **整数倍、不做插值**：`tiny-skia` 的 draw_pixmap 走双线性会把相邻像素糊成渐变，
//! 用户就没法判断边界。这里逐像素按 `CELL_BASE` 填方块，像素边界永远是硬的。
//!
//! 全部是 `original` 里的**原亮度**像素：全屏暗化时靠它比较「真实色 vs 暗背景」——
//! 色值框的色块与放大镜里中心格的颜色必须一致，否则用户会问「到底哪个是真的」。

use tiny_skia::Pixmap;

use crate::overlay::geometry::SelRect;
use crate::overlay::shape::rounded_rect;
use crate::overlay::ui::Ui;
use crate::theme::Palette;

/// 采样邻域的**行数**（**奇数**：准心必须落在正中心那一行）。
const ROWS: i32 = 15;
/// 单格边长（基准像素，即放大倍数）。
const CELL_BASE: f32 = 8.0;
/// 面板内边距（网格四周留一点，不贴边框）。
const PAD_BASE: f32 = 3.0;
/// 面板圆角。
const RADIUS_BASE: f32 = 4.0;

/// 网格的颜色（黑色半透明：压在任意底色上都能看见分界，又不至于压花颜色本身）。
/// 中心格不画十字，只用强调色描一圈——十字会在中心格中间再切一刀，反而看不清那一格的完整颜色。
const GRID: [u8; 4] = [0, 0, 0, 90];

/// 单格的像素边长。
///
/// **固定值**（不随面板宽度变）：格子一旦不是正方形，放大镜就变成“拉伸预览”，
/// 用户对“这个像素有多大”的判断会错。宽度不够时靠**减少列数**适配，不是缩格子。
fn cell_size(ui: Ui) -> i32 {
    ui.px(CELL_BASE)
}

/// 放大镜面板的**高度**（行数 × 格宽 + 上下内边距）：高度是固定的，宽度不是。
pub(super) fn panel_height(ui: Ui) -> i32 {
    ROWS * cell_size(ui) + ui.px(PAD_BASE) * 2
}

/// 放大镜的最小宽度：至少能摆下与纵向一样多的列（即最窄时是一个正方形）。
/// 色值框比它还窄时用它兜底，否则横向只剩几列、看不出相邻关系。
pub(super) fn min_panel_width(ui: Ui) -> i32 {
    ROWS * cell_size(ui) + ui.px(PAD_BASE) * 2
}

/// 给定面板宽度，横向能摆几列。
///
/// 取**奇数**并向下取整：偶数会让准心落在两格中间、没有“正中心那一格”；
/// 向下取整保证不超出内区（宁可右侧多一条内边距，也不把最后一列切掉）。
fn cols(width: i32, ui: Ui) -> i32 {
    let inner = (width - ui.px(PAD_BASE) * 2).max(1);
    let n = (inner / cell_size(ui)).max(1);
    if n % 2 == 1 { n } else { (n - 1).max(1) }
}

/// 在 `at`（面板矩形）内绘制放大镜，采样中心是 `(rx, ry)`（画布坐标）。
///
/// **宽度由调用方给**：放大镜与色值框同宽（issue #255 实测反馈），
/// 多出来的宽度换算成**更多列**（横向看更多像素），不拉伸格子。
///
/// 越界像素（准心贴画布边缘）**跳过不画**，露出下面的背景；
/// 不要拿边缘像素填充，那是在编造不存在的数据。
pub(super) fn render(pixmap: &mut Pixmap, src: &Pixmap, rx: i32, ry: i32, at: SelRect, ui: Ui, p: &Palette) {
    rounded_rect(
        pixmap,
        at,
        ui.f(RADIUS_BASE),
        [p.bg[0], p.bg[1], p.bg[2], 255],
        Some(p.border),
    );

    let pad = ui.px(PAD_BASE);
    let cell = cell_size(ui);
    let cols = cols(at.w, ui);
    let inner_w = (at.w - pad * 2).max(1);
    // 网格区在面板内水平居中：列数取整后剩下的不足一格（居中后两侧各半）
    let grid_x = at.x + pad + (inner_w - cols * cell) / 2;
    let grid_y = at.y + pad;
    // 准心在邻域里的下标（行数 / 列数都是奇数，所以是正中）
    let (half_c, half_r) = (cols / 2, ROWS / 2);
    let (dw, dh) = (pixmap.width() as i32, pixmap.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);

    for row in 0..ROWS {
        for col in 0..cols {
            let sx = rx + col - half_c;
            let sy = ry + row - half_r;
            if sx < 0 || sy < 0 || sx >= sw || sy >= sh {
                continue;
            }
            let Some(c) = sample_raw(src, sx, sy) else {
                continue;
            };
            let x = grid_x + col * cell;
            let y = grid_y + row * cell;
            // 逐像素填方格（不插值）：一条 scanline 一次填满，比逐像素 fill_rect 快
            let (x0, y0) = (x.clamp(0, dw), y.clamp(0, dh));
            let (x1, y1) = ((x + cell).clamp(0, dw), (y + cell).clamp(0, dh));
            for py in y0..y1 {
                let off = (py as usize * dw as usize + x0 as usize) * 4;
                let row_slice = &mut pixmap.data_mut()[off..off + (x1 - x0) as usize * 4];
                for px in row_slice.chunks_exact_mut(4) {
                    px.copy_from_slice(&c);
                }
            }
        }
    }

    draw_grid(pixmap, grid_x, grid_y, cols, cell);
    // 中心格强调框：明确标出「这一格就是被采样的那个像素」
    // （颜色取调色板的强调色，不另存一份常量，两个主题下与选区手柄同色）
    let center = SelRect {
        x: grid_x + half_c * cell,
        y: grid_y + half_r * cell,
        w: cell,
        h: cell,
    };
    outline(pixmap, center, p.accent, ui.f(2.0));
}

/// 网格线（每格一条 1px 线，含最外圈内边界）。
fn draw_grid(pixmap: &mut Pixmap, x0: i32, y0: i32, cols: i32, cell: i32) {
    let side_w = cols * cell;
    let side_h = ROWS * cell;
    let (dw, dh) = (pixmap.width() as i32, pixmap.height() as i32);
    // 垂直线
    for i in 0..=cols {
        let x = x0 + i * cell;
        if x < 0 || x >= dw {
            continue;
        }
        let y0c = y0.clamp(0, dh);
        let y1c = (y0 + side_h).clamp(0, dh);
        if y1c <= y0c {
            continue;
        }
        for py in y0c..y1c {
            let off = (py as usize * dw as usize + x as usize) * 4;
            let px = &mut pixmap.data_mut()[off..off + 4];
            let cur = [px[0], px[1], px[2], px[3]];
            px.copy_from_slice(&blend(&cur, &GRID));
        }
    }
    // 水平线
    for i in 0..=ROWS {
        let y = y0 + i * cell;
        if y < 0 || y >= dh {
            continue;
        }
        let x0c = x0.clamp(0, dw);
        let x1c = (x0 + side_w).clamp(0, dw);
        if x1c <= x0c {
            continue;
        }
        let off = (y as usize * dw as usize + x0c as usize) * 4;
        let row = &mut pixmap.data_mut()[off..off + (x1c - x0c) as usize * 4];
        for px in row.chunks_exact_mut(4) {
            let cur = [px[0], px[1], px[2], px[3]];
            px.copy_from_slice(&blend(&cur, &GRID));
        }
    }
}

/// 两像素 source-over 合成（`dst` 在下、`src` 在上，均预乘）。
fn blend(dst: &[u8], src: &[u8]) -> [u8; 4] {
    let sa = src[3] as u32;
    let inv = 255 - sa;
    let out = |i: usize| ((src[i] as u32 * sa + dst[i] as u32 * inv) / 255) as u8;
    [
        out(0),
        out(1),
        out(2),
        ((sa * 255 + dst[3] as u32 * inv) / 255).min(255) as u8,
    ]
}

/// 1px（按 `ui` 缩放）矩形描边。
fn outline(pixmap: &mut Pixmap, r: SelRect, color: [u8; 4], w: f32) {
    let w = w.max(1.0) as i32;
    let (dw, dh) = (pixmap.width() as i32, pixmap.height() as i32);
    let mut plot = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= dw || y >= dh {
            return;
        }
        let off = (y as usize * dw as usize + x as usize) * 4;
        let px = &mut pixmap.data_mut()[off..off + 4];
        let cur = [px[0], px[1], px[2], px[3]];
        px.copy_from_slice(&blend(&cur, &color));
    };
    for t in 0..w {
        for x in r.x..r.x + r.w {
            plot(x, r.y + t);
            plot(x, r.y + r.h - 1 - t);
        }
        for y in r.y..r.y + r.h {
            plot(r.x + t, y);
            plot(r.x + r.w - 1 - t, y);
        }
    }
}

/// 读源像素（原始预乘字节，直接拷贝不需要还原：放大镜要展示屏幕上那个像素本身）。
fn sample_raw(src: &Pixmap, x: i32, y: i32) -> Option<[u8; 4]> {
    let idx = ((y as usize * src.width() as usize) + x as usize) * 4;
    let d = src.data().get(idx..idx + 4)?;
    Some([d[0], d[1], d[2], d[3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Ui {
        Ui::from_scale(1.0)
    }

    /// 行数必须是奇数，否则准心落不到正中一行。
    #[test]
    fn row_count_is_odd() {
        assert_eq!(ROWS % 2, 1, "采样行数必须是奇数：{ROWS}");
    }

    /// 面板高度跟 UI 缩放，且网格区恰填满内区（不留露背景色缝）。
    #[test]
    fn panel_height_scales_with_ui() {
        for scale in [1.0f32, 1.25, 1.3, 1.5, 1.75, 2.0, 2.5, 3.0] {
            let ui = Ui::from_scale(scale);
            let cell = cell_size(ui);
            assert!(cell >= 1, "scale={scale} 时单格不能退化到 0");
            let inner = panel_height(ui) - ui.px(PAD_BASE) * 2;
            assert_eq!(
                inner,
                cell * ROWS,
                "scale={scale} 时网格高 {inner} ≠ 格宽 {cell} × {ROWS}"
            );
        }
    }

    /// 列数按宽度算，**恒为奇数**（准心必须在正中一列）。
    #[test]
    fn cols_is_always_odd() {
        for scale in [1.0f32, 1.3, 1.75, 2.0, 3.0] {
            let ui = Ui::from_scale(scale);
            for w in [1, 40, 100, 120, 133, 160, 213, 400, 2000] {
                let n = cols(w, ui);
                assert!(n >= 1, "scale={scale} w={w} 列数退化到 0");
                assert_eq!(n % 2, 1, "scale={scale} w={w} 列数 {n} 不是奇数");
            }
        }
    }

    /// 列数向下取整：网格区不能超出面板内区（否则最后一列被切掉）。
    #[test]
    fn cols_never_exceed_the_panel() {
        for w in [40, 100, 120, 133, 160, 213, 400, 2000] {
            let ui = base();
            let n = cols(w, ui);
            let inner = w - ui.px(PAD_BASE) * 2;
            assert!(
                n * cell_size(ui) <= inner.max(1),
                "w={w} 时 {n} 列 × {} 超出内区 {inner}",
                cell_size(ui)
            );
            // 再多两列就装不下（说明取到了能装的最大奇数）
            let next = n + 2;
            assert!(
                next * cell_size(ui) > inner,
                "w={w} 时还能再摆两列（{next} 列仍装得下），没取到最大值"
            );
        }
    }

    /// 准心贴画布边缘时，越界格必须跳过（不能拿边缘像素填充 —— 那是在编造数据）。
    #[test]
    fn out_of_bounds_cells_are_skipped() {
        let mut src = Pixmap::new(4, 4).expect("尺寸合法");
        for px in src.data_mut().chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 100, 50, 255]);
        }
        let mut dst = Pixmap::new(400, 400).expect("尺寸合法");
        // 画布只有 4×4，准心在左上角：只有右下那 4×4 格在画内，其余全越界
        let ui = base();
        let side = min_panel_width(ui);
        let at = SelRect {
            x: 0,
            y: 0,
            w: side,
            h: panel_height(ui),
        };
        render(&mut dst, &src, 0, 0, at, ui, &crate::theme::DARK);
        let pad = ui.px(PAD_BASE);
        let cell = cell_size(ui);
        let half = cols(side, ui) / 2;
        let half_r = ROWS / 2;
        // 中心格（准心 = 画布内真实像素）应该是那个源色
        let cx = pad + half * cell + cell / 2;
        let cy = pad + half_r * cell + cell / 2;
        let off = (cy as usize * dst.width() as usize + cx as usize) * 4;
        let c = &dst.data()[off..off + 4];
        assert_eq!(&c[..3], &[200, 100, 50], "中心格应是真实采到的像素");
        // 面板左上角那几格（准心左上方向）在画布外，应保持背景色而不是被涂成源像素
        let gx = pad + 1;
        let off = (gx as usize * dst.width() as usize + gx as usize) * 4;
        let c = &dst.data()[off..off + 4];
        assert!(
            !(c[0] == 200 && c[1] == 100 && c[2] == 50),
            "准心左上方向在画布外，不该被源像素填充，实际 {c:?}"
        );
    }

    /// 中心格强调框必须落在面板内，且横向真的在正中。
    #[test]
    fn center_cell_is_inside_panel() {
        let ui = base();
        let cell = cell_size(ui);
        let pad = ui.px(PAD_BASE);
        for width in [min_panel_width(ui), 160, 213, 400] {
            let n = cols(width, ui);
            let inner = width - pad * 2;
            let offset = pad + (inner - n * cell) / 2;
            let half = n / 2;
            let cx = offset + half * cell;
            assert!(cx + cell <= width - pad, "w={width} 中心格超出面板右侧");
            // 中心格四边到网格区边缘的距离应相等（真的在正中）
            assert_eq!(
                cx - offset,
                n * cell - (half * cell + cell),
                "w={width} 中心格不在水平正中"
            );
        }
        let half_r = ROWS / 2;
        let cy = pad + half_r * cell;
        assert!(cy + cell <= panel_height(ui) - pad, "中心格超出面板底部");
    }
}
