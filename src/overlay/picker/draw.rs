// SPDX-License-Identifier: GPL-3.0-only
//! 色值浮层的几何与绘制（issue #255 / ADR 0055 §5）。
//!
//! 结构（对齐 PixPin 的信息密度，去掉本批不需要的「P: 切换全局/相对坐标」）：
//!
//! ```text
//! ┌───────────────────┐
//! │  放大镜（与下方同宽）  │  ← 准心周围像素等倍放大
//! ├───────────────────┤
//! │ ██  #1F2123       │  ← 色块 + 当前格式的数值（等宽字体）
//! │ Shift: 切换格式  C: 复制 │  ← 按键提示（界面字体、次要色）
//! └───────────────────┘
//! ```
//!
//! 早先还有一行「准心屏幕坐标」，已按实测反馈删掉（目标用户是写样式的人，坐标没用）。
//!
//! **色块不是装饰**：自绘十字光标是实心画到中心的（`cursor/paint.rs` 的
//! `for d in -arm..=arm` 含 `d = 0`），中心像素被白点盖住，用户眼睛看不到它本色。
//! 色块是唯一能看见「准心那个像素到底什么颜色」的东西。
//!
//! **放大镜**（`magnifier`）：整块矩形 = 放大镜（上）+ 间隙 + 色值框（下），
//! 两个子矩形由 `split` 切出，**两者同宽**（不是正方形放大镜居中）。
//!
//! **落点逐轴翻转**：光标右下优先，该轴放不下就翻到左 / 上（见 `place_axis`）。
//! 早先只做钳位，准心在右下角时浮层被钳回屏内、直接盖住准心，看着像「没出现」。

use tiny_skia::{Pixmap, Transform};

use crate::editor::Point;
use crate::i18n::OverlayKey as K;
use crate::overlay::geometry::SelRect;
use crate::overlay::shape::rounded_rect;
use crate::overlay::ui::Ui;
use crate::render::text::{self as dwrite, FontSpec};
use crate::theme::Palette;

use super::Picker;
use super::magnifier;

/// 光标到浮层的间距（避让十字光标本身：半臂 14 基准像素 + 描边）。
const OFFSET_BASE: f32 = 20.0;
/// 浮层内边距。
const PAD_BASE: f32 = 10.0;
/// 浮层圆角。
const RADIUS_BASE: f32 = 6.0;
/// 色块边长。
const SWATCH_BASE: f32 = 22.0;
/// 色块与数值的间距。
const SWATCH_GAP_BASE: f32 = 7.0;
/// 主行（色值）字号：**取色器最重要的信息**，要比尺寸提示（16 加粗）还大一号。
/// 这里曾经写 15 / 12 / 11，三行全偏小，用户实测反馈「下面的两排字体太小」（第二次踩同一个坑）。
const VALUE_FONT_BASE: f32 = 20.0;
/// 提示行字号：与色值行相差不大，备注文字不是「可以看不见」的文字。
const HINT_FONT_BASE: f32 = 15.0;
/// 行距。
const LINE_GAP_BASE: f32 = 5.0;
/// 离屏幕边缘的最小留白。
const MARGIN_BASE: f32 = 4.0;

/// 两行的字体规格。
///
/// 构造一次、传给 `measure` 与 `render`：`refresh_picker` 在每次鼠标移动都跑，
/// 构造里有 `Arc::from` 与语言查表，不该在 `measure` / `render` 里各来一遍。
struct Specs {
    value: FontSpec,
    hint: FontSpec,
}

impl Specs {
    fn of(ui: Ui) -> Self {
        Self {
            value: FontSpec::mono(ui.f(VALUE_FONT_BASE)),
            hint: FontSpec::new(ui.f(HINT_FONT_BASE)),
        }
    }
}

/// 浮层内容：由 Picker 状态算出的两段文本。
///
/// 早先还有一行「准心屏幕坐标」，已按实测反馈删掉：目标是写样式 / 校对界面色的人，
/// 屏幕坐标对他们没用，反而占掉一行高度与一行宽度。
struct Lines {
    value: String,
    hint: String,
}

impl Lines {
    fn of(picker: &Picker) -> Option<Self> {
        Some(Self {
            value: picker.text()?,
            hint: hint_text(),
        })
    }
}

/// 按键提示：中文 / 日文要短（浮层宽度直接受它约束），英文也刻意压短。
fn hint_text() -> String {
    format!("{}  {}", K::PickerHintFormat.text(), K::PickerHintCopy.text())
}

/// 浮层矩形：光标**右下优先，放不下就翻到左上**，两边都放不下才钳进屏内。
///
/// **宽度按当前格式的实际文本量**，不预留最长格式串：早先按 `rgb(255, 255, 255)` 预留，
/// HEX 时右侧空出一大截（用户实测反馈“右边空白太多”）。切换格式时浮层宽度会变，
/// 但它生在光标旁、不以它居中，变宽不会造成跳动感。
///
/// 放大镜在色值框**上方**、与之**同宽**（不是正方形居中），
/// 两者共用同一个 `rect`，绘制时按 `split` 切分。
const MAGNIFIER_GAP_BASE: f32 = 4.0;

/// 单轴落点（ADR 0055 §5 修订）：**先试正向（光标右 / 下），放不下就翻到反向（左 / 上）**，
/// 两个方向都放不下时才钳进屏内。
///
/// 早先只做钳位不翻转，准心在屏幕右下角时浮层被钳回屏内、**直接盖在光标身上**——
/// 放大镜压在准心上，用户看到的是“没反应”（实测反馈）。
///
/// 翻转用「反向是否完全放得下」做判据，所以判据本身就是连续的：
/// 光标往右推到反向也放不下的位置时，光标早已跨过那半块屏，不存在来回跳。
fn place_axis(pos: i32, offset: i32, extent: i32, limit: i32, margin: i32) -> i32 {
    let forward = pos + offset;
    if forward + extent + margin <= limit {
        return forward.max(margin);
    }
    let backward = pos - offset - extent;
    if backward >= margin {
        return backward;
    }
    // 两边都放不下（屏比浮层还小）：钳回屏内，至少保证完整可见
    forward.clamp(margin, (limit - extent - margin).max(margin))
}

pub(super) fn layout(picker: &Picker, vw: i32, vh: i32, ui: Ui) -> Option<SelRect> {
    let lines = Lines::of(picker)?;
    let (w, h) = measure(&lines, ui, &Specs::of(ui));
    let offset = ui.px(OFFSET_BASE);
    let margin = ui.px(MARGIN_BASE);
    // 总尺寸 = 放大镜 + 间隙 + 色值框，两者同宽（宽度取色值框需求与放大镜最小宽度的较大值）
    let mag_h = magnifier::panel_height(ui);
    let gap = ui.px(MAGNIFIER_GAP_BASE);
    let total_w = w.max(magnifier::min_panel_width(ui));
    let total_h = mag_h + gap + h;
    let x = place_axis(picker.rx, offset, total_w, vw, margin);
    let y = place_axis(picker.ry, offset, total_h, vh, margin);
    Some(SelRect {
        x,
        y,
        w: total_w,
        h: total_h,
    })
}

/// 放大镜与色值框的切分：返回 `(放大镜矩形, 色值框矩形)`。
/// **两者同宽**（issue #255 实测反馈：放大镜居中则左右各空一大块），
/// 放大镜多出来的宽度换算成更多列（见 `magnifier::cols`），不是拉伸格子。
pub(super) fn split(rect: SelRect, ui: Ui) -> (SelRect, SelRect) {
    let mag_h = magnifier::panel_height(ui).min(rect.h);
    let gap = ui.px(MAGNIFIER_GAP_BASE);
    let mag_rect = SelRect {
        x: rect.x,
        y: rect.y,
        w: rect.w,
        h: mag_h,
    };
    let box_rect = SelRect {
        x: rect.x,
        y: rect.y + mag_h + gap,
        w: rect.w.max(1),
        h: (rect.h - mag_h - gap).max(1),
    };
    (mag_rect, box_rect)
}

/// 浮层的宽高（`layout` 与单测共用）。
///
/// **宽度按“最宽一行”算**：色值行（色块 + 数值）与提示行取较大值。
/// 文字在框内**水平居中**，所以不用为某一行单独预留。
fn measure(lines: &Lines, ui: Ui, s: &Specs) -> (i32, i32) {
    let swatch = ui.f(SWATCH_BASE);
    let gap = ui.f(SWATCH_GAP_BASE);
    let pad = ui.f(PAD_BASE);
    let line_gap = ui.f(LINE_GAP_BASE);
    // 按**当前格式的实际文本**量宽（切换格式时宽度会变，但浮层不以它居中，不会跳）
    let (value_text_w, value_h) = dwrite::measure(&lines.value, &s.value);
    let (hint_w, hint_h) = dwrite::measure(&lines.hint, &s.hint);
    let text_w = (swatch + gap + value_text_w).max(hint_w);
    let w = (text_w + pad * 2.0).ceil() as i32;
    let h = (pad * 2.0 + value_h.max(swatch) + line_gap + hint_h).ceil() as i32;
    (w.max(ui.px(60.0)), h)
}

/// 绘制浮层（屏幕显示层，**不进导出烘焙**）：放大镜在上、色值框在下。
///
/// 两行都**水平居中**到色值框：「色块 + 色值」作为一个整体居中，提示行单独居中。
/// 左对齐时，框宽由最宽那行决定，窄的那行右侧会空出一块（用户实测反馈“浪费空间”）。
pub(super) fn render(pixmap: &mut Pixmap, picker: &Picker, src: &Pixmap, ui: Ui, p: &Palette) {
    let Some(rect) = picker.rect else {
        return;
    };
    let Some(lines) = Lines::of(picker) else {
        return;
    };
    let (mag_rect, box_rect) = split(rect, ui);
    // 放大镜先画（它在上面），它自己带背景与描边
    magnifier::render(pixmap, src, picker.rx, picker.ry, mag_rect, ui, p);
    // 色值框背景不透明：半透明底叠在暗图上会让小字发灰（同 `toolbar::tip`）
    let bg = [p.bg[0], p.bg[1], p.bg[2], 255];
    rounded_rect(pixmap, box_rect, ui.f(RADIUS_BASE), bg, Some(p.border));

    let pad = ui.f(PAD_BASE);
    let line_gap = ui.f(LINE_GAP_BASE);
    let swatch = ui.f(SWATCH_BASE);
    let gap = ui.f(SWATCH_GAP_BASE);
    let inner_w = box_rect.w as f32 - pad * 2.0;
    // 行内左边界 = 内区中心 - 本行宽度的一半（即水平居中）
    let centered = |line_w: f32| box_rect.x as f32 + pad + (inner_w - line_w) * 0.5;
    let mut top = box_rect.y as f32 + pad;

    // 1) 色块 + 色值（整体居中；色值用等宽字体，读数变化不抖）
    let specs = Specs::of(ui);
    let (value_text_w, value_h) = dwrite::measure(&lines.value, &specs.value);
    let group_w = swatch + gap + value_text_w;
    let group_x = centered(group_w);
    if let Some(c) = picker.color {
        let sw = SelRect {
            x: group_x as i32,
            y: top as i32,
            w: swatch as i32,
            h: swatch as i32,
        };
        rounded_rect(pixmap, sw, ui.f(2.0), c, Some(p.swatch_border));
    }
    // 文字垂直居中到色块
    let value_y = top + (swatch - value_h) / 2.0;
    dwrite::draw(
        pixmap,
        Point::new(group_x + swatch + gap, value_y),
        &lines.value,
        &specs.value,
        p.text,
        Transform::identity(),
    );
    top += swatch.max(value_h) + line_gap;

    // 2) 按键提示（次级正文色：`icon_dim` 是「禁用态」色，两种主题低 alpha，用来画正文看不清）
    let (hint_w, _) = dwrite::measure(&lines.hint, &specs.hint);
    dwrite::draw(
        pixmap,
        Point::new(centered(hint_w), top),
        &lines.hint,
        &specs.hint,
        p.text_dim,
        Transform::identity(),
    );
}

#[cfg(test)]
mod tests {
    use super::super::Format;
    use super::*;

    fn picker(rx: i32, ry: i32) -> Picker {
        Picker {
            rx,
            ry,
            format: Format::Hex,
            color: Some([31, 33, 35, 255]),
            rect: None,
        }
    }

    fn base() -> Ui {
        Ui::from_scale(1.0)
    }

    /// 色值行必须**等宽**：每个字符占同一宽度，数值变化时整行不横向抖。
    ///
    /// 排除空格：DirectWrite 的布局会对**末尾空白**做省略处理（量到 1px），
    /// 那是量宽 API 的行为，不代表字体不等宽；色值串里也没有空格。
    /// 同时钉死“没回落成比例字体”：`Consolas` 不可用时 DirectWrite 会回落到
    /// 默认字体（比例体），这里会直接失败。
    #[test]
    fn value_font_is_monospaced() {
        let spec = Specs::of(base()).value;
        let chars = ["0", "1", "4", "7", "8", "A", "D", "F", "#", "(", ")"];
        let widths: Vec<f32> = chars.iter().map(|c| dwrite::measure(c, &spec).0).collect();
        let first = widths[0];
        for (c, w) in chars.iter().zip(&widths) {
            assert!((w - first).abs() < 0.01, "字符 {c:?} 宽 {w} ≠ {first}，不是等宽字体");
        }
        // 交叉验证：比例字体下 `1` 与 `8` 宽度必然不同，这里应该相等
        let (w1, w8) = (dwrite::measure("1111", &spec).0, dwrite::measure("8888", &spec).0);
        assert!((w1 - w8).abs() < 0.01, "1111 与 8888 宽度不同：{w1} vs {w8}");
    }

    /// HEX 色值恒为 7 个字符，等宽下**不同颜色宽度完全一致**（不横向抖）。
    ///
    /// 只测 HEX：RGB / HSL 的数字位数天生会变（`rgb(9, …)` vs `rgb(238, …)`），
    /// 那是**内容变长**、不是字体抖动，等宽不负责这件事。
    #[test]
    fn hex_width_is_stable_across_colors() {
        let mut widths = Vec::new();
        for c in [
            [0x11, 0x11, 0x11, 255],
            [0xFF, 0x00, 0x00, 255],
            [0x08, 0x9A, 0xF2, 255],
        ] {
            let mut p = picker(400, 300);
            p.color = Some(c);
            widths.push((c, layout(&p, 1920, 1080, base()).expect("应有浮层").w));
        }
        let (first, w0) = (widths[0].0, widths[0].1);
        for (c, w) in &widths {
            assert_eq!(*w, w0, "{first:?} 与 {c:?} 宽度不同：{w0} vs {w}");
        }
    }

    /// 字号不得退回「小字」档（项目反复踩的坑）：
    /// 用户两次反馈过外观字号偏小（一次是这个浮层）。这里把两条下限钉死：
    /// - 色值行要比尺寸提示（16 **加粗**）明显大，它才是用户要读的内容；
    /// - 提示行不得低于 15（工具栏第二行文字就是这个骨）——备注文字不是「看不见也无所谓」的文字。
    #[test]
    fn fonts_are_not_tiny() {
        // 用 `const` 块而不是 `assert!` 直接比较字面量：这是**编译期**约束，
        // 把下限改小连编译都过不了，比跑到测试才发现更早。
        const { assert!(VALUE_FONT_BASE >= 18.0) };
        const { assert!(HINT_FONT_BASE >= 15.0) };
    }

    /// 字号涨了，浮层也得跟着长——否则文字会溢出背景框。
    #[test]
    fn box_grows_with_the_fonts() {
        let p = picker(400, 300);
        let r = layout(&p, 1920, 1080, base()).expect("应有浮层");
        // 色块 / 20px 色值行 + 一行 15px 提示 + 上下内边距 10：不低于 70
        assert!(r.h >= 70, "浮层高度 {} 装不下两行大字", r.h);
        // 宽度至少装得下放大镜最小宽（15 列 × 8px + 内边距）
        assert!(r.w >= 120, "浮层宽度 {} 装不下放大镜", r.w);
    }

    /// ADR 0055 §5：浮层落在光标旁侧，**右下优先、放不下翻到左上**，且绝不盖住光标。
    ///
    /// 旧实现只做钳位：准心在右下角时浮层被钳回屏内、直接压在准心上，
    /// 放大镜盖住光标，用户看到的是“没反应”（实测反馈）。
    #[test]
    fn layout_fits_around_cursor_and_never_covers_it() {
        for scale in [1.0f32, 1.5, 2.0, 3.0] {
            for (vw, vh) in [(1920, 1080), (1366, 768), (3840, 2160)] {
                let ui = Ui::from_scale(scale);
                // 四角 + 四边中点 + 中心
                let pts = [
                    (0, 0),
                    (vw - 1, 0),
                    (0, vh - 1),
                    (vw - 1, vh - 1),
                    (vw / 2, 0),
                    (vw / 2, vh - 1),
                    (0, vh / 2),
                    (vw - 1, vh / 2),
                    (vw / 2, vh / 2),
                ];
                for (rx, ry) in pts {
                    let r = layout(&picker(rx, ry), vw, vh, ui).expect("应有浮层");
                    let tag = format!("scale={scale} 屏={vw}×{vh} 准心=({rx},{ry})");
                    // 1) 完整落在屏内
                    assert!(
                        r.x >= 0 && r.y >= 0 && r.x + r.w <= vw && r.y + r.h <= vh,
                        "{tag} 未完整落在屏内：{r:?}"
                    );
                    // 2) **不包含准心**（否则放大镜会盖住光标，看着就像没出现）
                    assert!(
                        rx < r.x || rx >= r.x + r.w || ry < r.y || ry >= r.y + r.h,
                        "{tag} 浮层盖住了准心：{r:?}"
                    );
                }
            }
        }
    }

    /// 靠右 / 靠下时真的**翻到了反方向**（而不是靠钳位挤回来）。
    #[test]
    fn flips_to_the_other_side_near_the_edges() {
        let ui = base();
        let (vw, vh) = (1920, 1080);
        // 右下角：应落在准心的左侧 + 上方
        let r = layout(&picker(vw - 2, vh - 2), vw, vh, ui).expect("应有浮层");
        assert!(r.x + r.w <= vw - 2, "右下角应翻到左侧：{r:?}");
        assert!(r.y + r.h <= vh - 2, "右下角应翻到上方：{r:?}");
        // 左上角：仍走正向（右下）
        let r = layout(&picker(1, 1), vw, vh, ui).expect("应有浮层");
        assert!(r.x > 1 && r.y > 1, "左上角应落在右下：{r:?}");
        // 水平翻但垂直不翻：右侧近屏、垂直居中
        let r = layout(&picker(vw - 2, vh / 2), vw, vh, ui).expect("应有浮层");
        assert!(r.x + r.w <= vw - 2, "近右边缘应水平翻转：{r:?}");
        assert!(r.y >= vh / 2, "垂直方向空间够，不该翻：{r:?}");
    }

    /// 浮层比屏幕还大时（4K@300% 放在小屏上）退化为钳进屏内，仍保证从 0 / margin 起、不越界。
    ///
    /// 这条分支只在「两个方向都放不下」时走到：早期测试的分辨率全都远大于浮层，从未执行过。
    #[test]
    fn tiny_screen_falls_back_to_clamping() {
        // 浮层约 180×220（1080p@100%）；300% 时约 540×660
        let ui = Ui::from_scale(3.0);
        let r = layout(&picker(10, 10), 400, 300, ui).expect("应有浮层");
        assert!(r.w > 400 || r.h > 300, "这个用例需要浮层大于屏幕：{r:?}");
        assert!(r.x >= 0 && r.y >= 0, "钳位后不得为负：{r:?}");

        // 屏比浮层宽 / 高时仍应正常翻转（对照组，确认没把正常路径也焊死）
        let r = layout(&picker(350, 250), 400, 300, Ui::from_scale(1.0)).expect("应有浮层");
        assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= 400 && r.y + r.h <= 300, "{r:?}");
    }

    /// 光标贴着屏幕边缘时（光标就在屏内边缘那一格），浮层仍完整可见。
    #[test]
    fn edge_cursor_still_gets_a_fully_visible_panel() {
        let ui = base();
        for (vw, vh) in [(1920, 1080), (1366, 768)] {
            for (rx, ry) in [(0, 0), (vw - 1, vh - 1), (vw - 1, 0), (0, vh - 1)] {
                let r = layout(&picker(rx, ry), vw, vh, ui).expect("应有浮层");
                assert!(
                    r.x >= 0 && r.y >= 0 && r.x + r.w <= vw && r.y + r.h <= vh,
                    "({rx},{ry}) on {vw}×{vh} 浮层被切：{r:?}"
                );
            }
        }
    }

    /// 没有采样结果（画布外）时不画浮层。
    #[test]
    fn no_layout_without_color() {
        let mut p = picker(10, 10);
        p.color = None;
        assert!(layout(&p, 1920, 1080, base()).is_none());
    }

    /// 宽度按**当前格式的实际文本**量（不再预留最长格式串），
    /// 否则 HEX 浮层右侧会空出一大截（用户实测反馈）。
    /// 切换格式时矩形会变宽变窄，但浮层生在光标旁、不以它居中，不会跳。
    #[test]
    fn width_follows_the_current_format() {
        let width = |f: Format| {
            let mut p = picker(400, 300);
            p.format = f;
            layout(&p, 1920, 1080, base()).expect("应有浮层").w
        };
        // 同一颜色下 `rgb(212, 216, 223)` 必然比 `#D4D8DF` 宽
        let hex_w = width(Format::Hex);
        let rgb_w = width(Format::Rgb);
        assert!(
            rgb_w > hex_w,
            "RGB 应该比 HEX 宽（按实际文本量），实际 {rgb_w} vs {hex_w}"
        );
    }

    /// 宽度不能小于放大镜的最小宽（否则横向只剩几列、看不出相邻关系）。
    #[test]
    fn width_covers_the_magnifier_minimum() {
        let r = layout(&picker(400, 300), 1920, 1080, base()).expect("应有浮层");
        assert!(
            r.w >= magnifier::min_panel_width(base()),
            "浮层 {} 窄于放大镜最小宽 {}",
            r.w,
            magnifier::min_panel_width(base())
        );
    }

    /// 两行都在框内**水平居中**（左对齐时窄的那行右侧会空出一块）。
    ///
    /// 断言方式：数每行的「墨迹左右边界」，圆心应落在框内区中心附近。
    /// 用**白色采样色**：默认的深灰 `[31,33,35]` 与深色主题背景几乎同色，
    /// 测不到色块、只测到文字，那就变成「文字居中」而不是「色块 + 文字整体居中」了。
    #[test]
    fn both_lines_are_centered() {
        let ui = base();
        let mut p = picker(400, 300);
        p.color = Some([255, 255, 255, 255]);
        let r = layout(&p, 1920, 1080, ui).expect("应有浮层");
        p.rect = Some(r);
        let mut pm = Pixmap::new(1920, 1080).expect("尺寸合法");
        let src = Pixmap::new(1, 1).expect("尺寸合法");
        render(&mut pm, &p, &src, ui, &crate::theme::DARK);

        let (_, bx) = split(r, ui);
        let center = bx.x as f32 + bx.w as f32 / 2.0;
        let pad = ui.f(PAD_BASE);
        // 两行的竖向分区：色值行在框上半，提示行在框下半
        for (name, y0, y1) in [
            ("色值行", bx.y + 1, bx.y + bx.h / 2),
            ("提示行", bx.y + bx.h / 2, bx.y + bx.h),
        ] {
            let (mut lo, mut hi) = (i32::MAX, i32::MIN);
            for y in y0..y1 {
                for x in (bx.x + pad as i32)..(bx.x + bx.w - pad as i32) {
                    let off = (y as usize * pm.width() as usize + x as usize) * 4;
                    let px = &pm.data()[off..off + 4];
                    // 背景是深色主题的 bg[32]，墨迹明显比它亮
                    if px[0] > 90 || px[1] > 90 || px[2] > 90 {
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
            }
            assert!(lo <= hi, "{name} 没找到墨迹");
            let mid = (lo + hi) as f32 / 2.0;
            assert!(
                (mid - center).abs() <= 3.0,
                "{name} 未居中：墨迹中心 {mid}，框中心 {center}"
            );
        }
    }

    /// 放大镜必须与色值框**同宽**、不重叠、合起来正好填满整块矩形。
    #[test]
    fn split_keeps_magnifier_inside_and_clear_of_the_box() {
        for scale in [1.0f32, 1.5, 2.0, 3.0] {
            let ui = Ui::from_scale(scale);
            let p = picker(400, 300);
            let r = layout(&p, 1920, 1080, ui).expect("应有浮层");
            let (mag, bx) = split(r, ui);
            assert_eq!(mag.x, r.x, "scale={scale} 放大镜应与色值框左对齐");
            assert_eq!(mag.w, r.w, "scale={scale} 放大镜应与色值框同宽");
            assert_eq!(bx.x, r.x, "scale={scale} 色值框应左对齐");
            assert_eq!(bx.w, r.w, "scale={scale} 色值框应占满整宽");
            assert!(
                mag.y + mag.h <= bx.y,
                "scale={scale} 放大镜压到色值框（{mag:?} / {bx:?}）"
            );
            assert!(
                (bx.x + bx.w) <= (r.x + r.w) && (bx.y + bx.h) <= (r.y + r.h),
                "scale={scale} 色值框溢出：{bx:?} / {r:?}"
            );
            // 两个元素合起来正好填满整块矩形（不留空白带）
            let top = mag.y.min(bx.y);
            let span = (mag.y + mag.h).max(bx.y + bx.h) - top;
            assert_eq!(span, r.h, "scale={scale} 两元素总高与整块不符");
        }
    }
}
