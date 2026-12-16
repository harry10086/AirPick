// SPDX-License-Identifier: GPL-3.0-only
//! 取色器的颜色核心（issue #255 / ADR 0055）：采样、三种格式串、复制用文本。
//!
//! **采样读冻结帧原图，不读上屏层**：上屏层（`display`）的选区外区域被
//! `surface::DIM_K` 压暗到约 52.7%，读它会给出错误色值（画面暗化是视觉设计，不是真实颜色）。
//! 冻结帧由 `BitBlt` / DDA 抓取，不含鼠标指针，所以原图该点的像素就是按下截图键那一刻的真实颜色。
//!
//! `tiny_skia::Pixmap` 是**预乘 RGBA**：读取时必须 `demultiply()` 还原，
//! 否则半透明像素会被算暗（屏幕像素 alpha 恒 255 时无差别，但这一层不该依赖那个前提）。

use tiny_skia::Pixmap;

use crate::editor::palette::rgb_to_hsv;

/// 取到的颜色（**非预乘** RGBA）。
pub(in crate::overlay) type Rgba = [u8; 4];

/// 色值显示格式（`Shift` 依次循环）。
///
/// 跨截图记忆（issue #255 实测反馈：批量取色时每次都要重新切到 RGB）。
/// 记忆走静态槽（`format_store` / `format_take`）+ `[picker] format`，
/// 与 `editor::linestyle` 的 `line_store` / `line_take` 同一套做法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// `#RRGGBB`（默认）。
    #[default]
    Hex,
    Rgb,
    Hsl,
}

impl Format {
    /// 循环顺序：HEX → RGB → HSL → HEX（默认 `Hex`，与设计 / 前端工具的习惯一致）。
    /// 全部格式（循环顺序：HEX → RGB → HSL → HEX）。
    ///
    /// `next()` 与测试共用这一处顺序，加第四种格式只改这里。
    pub(crate) const ALL: [Format; 3] = [Format::Hex, Format::Rgb, Format::Hsl];

    /// 下一个格式（从 `ALL` 推导，不另写一份 match）。
    pub(crate) fn next(self) -> Self {
        let n = Self::ALL.len();
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(i + 1) % n]
    }

    /// 按本格式渲染 `c`。
    pub(crate) fn render(self, c: Rgba) -> String {
        match self {
            Format::Hex => hex(c),
            Format::Rgb => rgb(c),
            Format::Hsl => hsl(c),
        }
    }
}

/// `#RRGGBB`（大写，与工具气泡里的色块提示同口径）。
pub(in crate::overlay) fn hex(c: Rgba) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// `rgb(r, g, b)`。
pub(in crate::overlay) fn rgb(c: Rgba) -> String {
    format!("rgb({}, {}, {})", c[0], c[1], c[2])
}

/// `hsl(h, s%, l%)`：色相取整、饱和度与亮度按百分数取整。
///
/// 由既有的 `palette::rgb_to_hsv` 推导，而不是另写一套 RGB→HSL：
/// 两套色相口径迟早会在取色面板与取色器之间对不上。
/// 换算关系：`l = v · (1 − s/2)`，`s_hsl = (v − l) / min(l, 1 − l)`。
pub(in crate::overlay) fn hsl(c: Rgba) -> String {
    let (h, s, v) = rgb_to_hsv(c);
    let l = v * (1.0 - s / 2.0);
    let s_hsl = if l <= 0.0 || l >= 1.0 {
        0.0
    } else {
        (v - l) / l.min(1.0 - l)
    };
    format!(
        "hsl({}, {}%, {}%)",
        h.round() as i32 % 360,
        (s_hsl * 100.0).round() as i32,
        (l * 100.0).round() as i32
    )
}

/// 覆盖层线程切过的格式：主线程在截图结束时取出并写回配置
/// （同 `editor::linestyle` 的 `line_store` / `line_take`）。
static FORMAT: std::sync::Mutex<Option<Format>> = std::sync::Mutex::new(None);

/// 记录选中的格式（覆盖层线程每次切换时调用）。
pub(super) fn format_store(f: Format) {
    if let Ok(mut g) = FORMAT.lock() {
        *g = Some(f);
    }
}

/// 取出并清空记录的格式（主线程写回配置用）。
pub(crate) fn format_take() -> Option<Format> {
    FORMAT.lock().ok().and_then(|mut g| g.take())
}

/// 采样：画布坐标 `(x, y)` 处的真实颜色；越界或取不到时返回 `None`。///
/// 越界返回 `None` 而不是夹取到边缘：虚拟屏边缘外的像素不存在，
/// 悄悄给个边缘色会让用户以为取到了正确值。
///
/// 从预乘 RGBA 还原成非预乘：`PremultipliedColorU8::demultiply()` 在 alpha=255 时
/// 原样返回，其余情况按 alpha 除回去。屏幕像素 alpha 恒为 255，但实现不该依赖那个前提。
pub(in crate::overlay) fn sample(pixmap: &Pixmap, x: i32, y: i32) -> Option<Rgba> {
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    if x < 0 || y < 0 || x >= w || y >= h {
        return None;
    }
    let idx = ((y as usize * pixmap.width() as usize) + x as usize) * 4;
    let data = pixmap.data();
    let px = data.get(idx..idx + 4)?;
    // `from_rgba` 校验「RGB 分量 ≤ alpha」，不合规返回 None（理论上不会发生）
    let c = tiny_skia::PremultipliedColorU8::from_rgba(px[0], px[1], px[2], px[3])?.demultiply();
    Some([c.red(), c.green(), c.blue(), c.alpha()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixmap(w: u32, h: u32, px: &[[u8; 4]]) -> Pixmap {
        let mut p = Pixmap::new(w, h).expect("尺寸合法");
        for (i, c) in px.iter().enumerate() {
            let x = (i as u32 % w) as usize;
            let y = (i as u32 / w) as usize;
            let idx = (y * w as usize + x) * 4;
            p.data_mut()[idx..idx + 4].copy_from_slice(c);
        }
        p
    }

    /// 三种格式串的样式（issue #255）：HEX 大写、RGB 带前缀、HSL 取整百分比。
    #[test]
    fn formats_render_expected_shapes() {
        assert_eq!(hex([31, 33, 35, 255]), "#1F2123");
        assert_eq!(rgb([31, 33, 35, 255]), "rgb(31, 33, 35)");
        // (31,33,35) 是极深的冷灰：色相约 210°、饱和度极低、亮度约 13%
        assert_eq!(hsl([31, 33, 35, 255]), "hsl(210, 6%, 13%)");
        // 纯白 / 纯黑不能出现除零或 `hsl(0, NaN%)`
        assert_eq!(hsl([255, 255, 255, 255]), "hsl(0, 0%, 100%)");
        assert_eq!(hsl([0, 0, 0, 255]), "hsl(0, 0%, 0%)");
        // 纯红：色相 0、满饱和、亮度 50%
        assert_eq!(hsl([255, 0, 0, 255]), "hsl(0, 100%, 50%)");
    }

    /// `Shift` 循环：HEX → RGB → HSL → HEX。
    #[test]
    fn format_cycles_three_ways() {
        assert_eq!(Format::Hex.next(), Format::Rgb);
        assert_eq!(Format::Rgb.next(), Format::Hsl);
        assert_eq!(Format::Hsl.next(), Format::Hex);
    }

    /// ADR 0055 §1：采样取真实像素；越界给 `None` 而不是夹到边缘。
    #[test]
    fn sample_reads_real_pixel_and_rejects_out_of_bounds() {
        let p = pixmap(
            2,
            2,
            &[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [10, 20, 30, 255]],
        );
        assert_eq!(sample(&p, 0, 0), Some([255, 0, 0, 255]));
        assert_eq!(sample(&p, 1, 0), Some([0, 255, 0, 255]));
        assert_eq!(sample(&p, 0, 1), Some([0, 0, 255, 255]));
        assert_eq!(sample(&p, 1, 1), Some([10, 20, 30, 255]));
        assert_eq!(sample(&p, -1, 0), None, "左侧越界");
        assert_eq!(sample(&p, 0, -1), None, "上方越界");
        assert_eq!(sample(&p, 2, 0), None, "右侧越界（半开区间）");
        assert_eq!(sample(&p, 0, 2), None, "下方越界（半开区间）");
    }

    /// 预乘 RGBA 必须还原：半透明像素直接读分量会被算暗（ADR 0055 §1）。
    #[test]
    fn sample_demultiplies_premultiplied_pixels() {
        // 50% 透明度的纯红，预乘后分量是 128（≈255×0.5）
        let p = pixmap(1, 1, &[[128, 0, 0, 128]]);
        let c = sample(&p, 0, 0).expect("画布内");
        assert_eq!(c[3], 128, "alpha 原样保留");
        assert!(c[0] >= 254, "红色分量应还原到约 255，实际 {}", c[0]);
    }

    /// 格式跨截图记忆（issue #255 实测反馈）：旧配置缺字段回退 HEX，已存的能往返。
    #[test]
    fn format_roundtrips_and_falls_back_to_hex() {
        assert_eq!(Format::default(), Format::Hex);
        assert_eq!(serde_json::to_string(&Format::Rgb).unwrap(), "\"rgb\"");
        assert_eq!(serde_json::from_str::<Format>("\"hsl\"").unwrap(), Format::Hsl);
        // 未知值报错而不是静默回落：`Config::load` 那边有专门的容错分支
        assert!(serde_json::from_str::<Format>("\"cmyk\"").is_err());
    }
}
