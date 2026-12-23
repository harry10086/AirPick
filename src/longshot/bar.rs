// SPDX-License-Identifier: GPL-3.0-only
//! 长截图状态条绘制（M4）：与截图工具栏同风格 —— tiny-skia 圆角矩形 + 主题调色板 +
//! DirectWrite 文字。分层窗口提交（见 `window`）。
//!
//! 布局：[进度文字 ......] [撤销] [完成] [取消]
//! 尺寸基准为 100% DPI，经 `Ui` 按显示器 DPI 缩放（CAP-5）。

use tiny_skia::{Pixmap, Transform};

use crate::editor::Point;
use crate::i18n::LongshotKey as L;
use crate::overlay::geometry::SelRect;
use crate::overlay::shape::{paint_of, rounded_path, rounded_rect};
use crate::overlay::ui::Ui;
use crate::render::icon::{self, Icon};
use crate::render::text as dwrite;
use crate::theme::Palette;

use super::session::Hint;

/// 状态条高度基准值（物理像素）。
const BAR_H_BASE: f32 = 40.0;
/// 状态条最小宽度基准值（五个按钮 + 一行完整提示文字）。
const BAR_MIN_W_BASE: f32 = 510.0;
/// 状态条最大宽度基准值。
const BAR_MAX_W_BASE: f32 = 760.0;
/// 按钮边长基准值。
const BTN_BASE: f32 = 28.0;
/// 内边距基准值。
const PAD_BASE: f32 = 6.0;
/// 圆角半径基准值。
const RADIUS_BASE: f32 = 8.0;
/// 按钮悬停底色的圆角（与覆盖层工具栏按钮同一档）。
const BTN_RADIUS_BASE: f32 = 5.0;
/// 文字字号基准值。
const FONT_BASE: f32 = 14.0;

/// 状态条上的按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// 撤销最后一段。
    Undo,
    /// 送入图形编辑器继续裁剪/标注。
    Studio,
    /// 另存为（弹出系统对话框，自选路径与格式）。
    SaveAs,
    /// 完成。
    Done,
    /// 取消。
    Cancel,
}

impl Button {
    /// 全部按钮（气泡缓冲区按最长文案预留尺寸用）。
    pub(super) const ALL: [Button; 5] = [
        Button::Undo,
        Button::Studio,
        Button::SaveAs,
        Button::Done,
        Button::Cancel,
    ];

    /// 悬浮提示文案「名称 · 快捷键」，与普通截图工具栏的气泡同格式（EDT-10）。
    /// 快捷键是执行窗口注册的**硬编码**全局热键（见 `window::register_hotkeys`），
    /// 改键时两处要一起改，否则气泡会谎报。
    pub(super) fn tip_text(self) -> String {
        let (label, key) = match self {
            Button::Undo => (L::BarTipUndo.text(), "Ctrl+Z"),
            Button::Studio => (L::BarTipStudio.text(), "E"),
            Button::SaveAs => (L::BarTipSaveAs.text(), "Ctrl+S"),
            // 图标统一成复制（见 `render`）：文案里说明“复制 + 落盘 + 结束”，
            // 否则容易被读成“只复制不结束”（与普通截图的复制按钮不同，那个才是只复制）
            Button::Done => (L::BarTipDone.text(), "Enter"),
            Button::Cancel => (L::BarTipCancel.text(), "Esc"),
        };
        format!("{label} · {key}")
    }
}

/// 按钮的可视方框（客户区坐标）：命中区高度取整条状态条（点偏上下也能命中），
/// 悬停底色与气泡锚点都按居中的正方形算，与覆盖层工具栏的按钮尺寸一致。
fn btn_box(r: SelRect) -> SelRect {
    let side = r.w.min(r.h);
    SelRect {
        x: r.x + (r.w - side) / 2,
        y: r.y + (r.h - side) / 2,
        w: side,
        h: side,
    }
}

/// 状态条命中区信息。
pub struct Bar {
    /// 整条矩形（屏幕坐标）。
    pub rect: SelRect,
    /// 界面缩放（绘制时的圆角与字号按它缩放）。
    pub ui: Ui,
    /// 按钮命中区：(矩形, 按钮)。
    hits: Vec<(SelRect, Button)>,
}

impl Bar {
    /// 命中测试。`x`/`y` 为**客户区坐标**（相对状态条左上角）——
    /// `WM_LBUTTONDOWN` 的 lparam 就是这个坐标系，不能再减 `rect` 原点。
    pub fn hit(&self, x: i32, y: i32) -> Option<Button> {
        self.hits
            .iter()
            .find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
            .map(|(_, b)| *b)
    }

    /// 按钮的可视方框（**屏幕坐标**）：气泡定位用。与命中区不同——命中区高度取整条
    /// 状态条（点偏上下也能命中），且是客户区坐标（`hits` 由 `layout` 按窗口内部算）。
    pub(super) fn button_box(&self, button: Button) -> Option<SelRect> {
        self.hits.iter().find(|(_, b)| *b == button).map(|(r, _)| {
            let box_ = btn_box(*r);
            SelRect {
                x: box_.x + self.rect.x,
                y: box_.y + self.rect.y,
                ..box_
            }
        })
    }
}

/// 状态条要显示的状态。
pub struct State {
    /// 是否可撤销。
    pub can_undo: bool,
    /// 提示状态（文案在 `render` 里按当前语言查表，I18N-2）。
    pub hint: Hint,
    /// 悬停中的按钮：与普通截图工具栏一致，立即给底色、气泡延迟出现。
    pub hover: Option<Button>,
}

/// 计算状态条几何（条放视口下方，空间不足则上方）。
pub fn layout(vp_x: i32, vp_w: u32, vp_y: i32, vp_h: u32, screen_h: i32, ui: Ui) -> Bar {
    let bar_h = ui.px(BAR_H_BASE);
    let btn = ui.px(BTN_BASE);
    let (pad, gap, margin) = (ui.px(PAD_BASE), ui.px(4.0), ui.px(6.0));
    let bar_w = (vp_w as i32).clamp(ui.px(BAR_MIN_W_BASE), ui.px(BAR_MAX_W_BASE));
    let x = vp_x + ((vp_w as i32) - bar_w) / 2;
    let below = vp_y + vp_h as i32 + margin;
    let y = if below + bar_h <= screen_h {
        below
    } else {
        (vp_y - bar_h - margin).max(0)
    };
    // 按钮从右往左排：取消、完成、另存为、编辑器、撤销（命中区高度用整条高，点偏上下也能命中）
    let mut hits = Vec::new();
    let mut bx = bar_w - pad - btn;
    for b in [
        Button::Cancel,
        Button::Done,
        Button::SaveAs,
        Button::Studio,
        Button::Undo,
    ] {
        hits.push((
            SelRect {
                x: bx,
                y: 0,
                w: btn,
                h: bar_h,
            },
            b,
        ));
        bx -= btn + gap;
    }
    Bar {
        rect: SelRect {
            x,
            y,
            w: bar_w,
            h: bar_h,
        },
        ui,
        hits,
    }
}

/// 把状态条绘制到像素图（尺寸 = 条宽 × 条高）。
pub fn render(pixmap: &mut Pixmap, bar: &Bar, state: &State, p: &Palette) {
    let ui = bar.ui;
    let radius = ui.f(RADIUS_BASE);
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let full = SelRect { x: 0, y: 0, w, h };
    rounded_rect(pixmap, full, radius, p.bg, Some(p.border));
    // 顶部强调条（2px，与工具栏选中色呼应）
    let accent = SelRect {
        x: 0,
        y: 0,
        w,
        h: ui.px(3.0),
    };
    if let Some(path) = rounded_path(accent, radius) {
        pixmap.fill_path(
            &path,
            &paint_of(p.accent),
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // 右侧按钮：图标与覆盖层工具栏同源（`render::icon`），不再各画一套
    for (r, button) in &bar.hits {
        // 悬停底色（与普通截图工具栏同一档 `row_hover`）——长截图状态条原先没有任何
        // 鼠标反馈，滑过按钮看不出来能不能点
        if state.hover == Some(*button) {
            rounded_rect(pixmap, btn_box(*r), ui.f(BTN_RADIUS_BASE), p.row_hover, None);
        }
        let (glyph, color) = match button {
            Button::Undo => (Icon::Undo, if state.can_undo { p.icon } else { p.icon_dim }),
            Button::Studio => (Icon::Studio, p.icon),
            Button::SaveAs => (Icon::Save, p.icon),
            // 与普通截图工具栏的文件组统一：「完成」= 复制到剪贴板 + 保存，用复制图标
            // （✓ 只能表达“结束”，看不出结果去了剪贴板）
            Button::Done => (Icon::Copy, p.icon),
            Button::Cancel => (Icon::Cross, p.icon),
        };
        let cx = r.x as f32 + r.w as f32 / 2.0;
        let cy = r.y as f32 + r.h as f32 / 2.0;
        icon::draw(pixmap, glyph, cx, cy, r.w.min(r.h) as f32, color);
    }

    // 中间提示文字（像素数不再显示：右侧预览窗已给出拼接结果，LNG-3）
    let text = match state.hint {
        Hint::None => L::BarIdle.text(),
        Hint::Cancelled => L::HintCancelled.text(),
        Hint::Finished => L::HintFinished.text(),
        Hint::Failed => L::HintFailed.text(),
        Hint::Transparent => L::HintTransparent.text(),
    };
    let tx = ui.px(PAD_BASE) as f32;
    let spec = dwrite::FontSpec::new(ui.f(FONT_BASE));
    let (tw, th) = dwrite::measure(text, &spec);
    let ty = (h as f32 - th) / 2.0;
    // 文字不超出撤销按钮左侧
    let undo_x = bar
        .hits
        .iter()
        .find(|(_, b)| *b == Button::Undo)
        .map(|(r, _)| r.x)
        .unwrap_or(w);
    if tx + tw < undo_x as f32 - ui.f(4.0) {
        dwrite::draw(pixmap, Point::new(tx, ty), text, &spec, p.text, Transform::identity());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Ui {
        Ui::from_dpi(96)
    }

    /// 状态条一行文字的可量宽（最窄条的可用宽度）：从内边距右缘到「撤销」左侧留白。
    fn text_avail(bar: &Bar) -> f32 {
        let undo_x = bar
            .hits
            .iter()
            .find(|(_, b)| *b == Button::Undo)
            .map(|(r, _)| r.x)
            .unwrap_or(bar.rect.w);
        undo_x as f32 - ui_pad(bar.ui) - bar.ui.f(4.0)
    }

    fn ui_pad(ui: Ui) -> f32 {
        ui.px(PAD_BASE) as f32
    }

    /// 四门语言的状态条文案在最窄条（470 基准像素）下都能完整画出。
    /// 放不下时 `render` 会**整段不画**（不是截断），所以这里必须按语言逐个量（ADR 0047 B3）。
    #[test]
    fn every_language_text_fits_minimal_bar() {
        use crate::i18n::Lang;
        let ui = base();
        let bar = layout(100, 300, 100, 600, 1080, ui);
        let avail = text_avail(&bar);
        for lang in Lang::ALL {
            let spec =
                dwrite::FontSpec::from_parts(&std::sync::Arc::from(lang.ui_family()), ui.f(FONT_BASE), false, false);
            for key in [
                L::BarIdle,
                L::HintCancelled,
                L::HintFinished,
                L::HintFailed,
                L::HintTransparent,
            ] {
                let text = crate::i18n::text(lang, crate::i18n::Key::Longshot(key));
                let (tw, _) = dwrite::measure(text, &spec);
                assert!(
                    tw <= avail,
                    "{lang:?} 的 {key:?} 宽 {tw:.1}px 超过最窄条的可用宽度 {avail:.1}px（状态条会整段不画）"
                );
            }
        }
    }

    #[test]
    fn layout_hits_all_buttons() {
        let ui = base();
        let bar = layout(100, 800, 100, 600, 1080, ui);
        let (bar_h, btn, pad, gap) = (ui.px(BAR_H_BASE), ui.px(BTN_BASE), ui.px(PAD_BASE), ui.px(4.0));
        let cy = bar_h / 2; // 客户区坐标（窗口 = 状态条矩形）
        let at = |i: i32| bar.rect.w - pad - i * (btn + gap) - btn / 2;
        // 右侧五个按钮：取消在最右，向左依次完成、另存为、编辑器、撤销
        assert_eq!(bar.hit(at(0), cy), Some(Button::Cancel));
        assert_eq!(bar.hit(at(1), cy), Some(Button::Done));
        assert_eq!(bar.hit(at(2), cy), Some(Button::SaveAs));
        assert_eq!(bar.hit(at(3), cy), Some(Button::Studio));
        assert_eq!(bar.hit(at(4), cy), Some(Button::Undo));
        // 左侧空白（原模式按钮位置）无命中
        assert_eq!(bar.hit(pad + btn / 2, cy), None);
        // 中间空白无命中
        assert_eq!(bar.hit(bar.rect.w / 2, cy), None);
    }

    #[test]
    fn bar_falls_back_above_when_no_room_below() {
        let bar = layout(100, 800, 900, 160, 1080, base());
        assert!(bar.rect.y + bar.rect.h <= 900, "视口下方无空间时应放上方");
    }

    #[test]
    fn render_produces_opaque_panel() {
        let bar = layout(0, 600, 0, 400, 1080, base());
        let mut px = Pixmap::new(bar.rect.w as u32, bar.rect.h as u32).unwrap();
        let state = State {
            can_undo: true,
            hint: Hint::None,
            hover: None,
        };
        render(&mut px, &bar, &state, &crate::theme::LIGHT);
        // 中心像素应为不透明背景
        let idx = ((bar.rect.h / 2) as u32 * px.width() + (px.width() / 2)) as usize * 4;
        assert!(px.data()[idx + 3] > 0, "状态条中心应有不透明像素");
    }

    /// 悬停给底色（与普通截图工具栏一致）：只改被悬停按钮的方框内像素。
    #[test]
    fn render_hover_highlights_button() {
        let bar = layout(0, 600, 0, 400, 1080, base());
        let draw_with = |hover: Option<Button>| {
            let mut px = Pixmap::new(bar.rect.w as u32, bar.rect.h as u32).unwrap();
            let state = State {
                can_undo: true,
                hint: Hint::None,
                hover,
            };
            render(&mut px, &bar, &state, &crate::theme::LIGHT);
            px
        };
        let plain = draw_with(None);
        let hovered = draw_with(Some(Button::Done));
        let (w, h) = (plain.width() as i32, plain.height() as i32);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
        for y in 0..h {
            for x in 0..w {
                let i = (y as usize * w as usize + x as usize) * 4;
                if plain.data()[i..i + 4] != hovered.data()[i..i + 4] {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        assert!(x1 > 0, "悬停应改变像素");
        // 悬停底色画在客户区坐标，气泡锚点用屏幕坐标：两者只差状态条原点
        let screen_box = bar.button_box(Button::Done).expect("应有完成按钮");
        let box_ = SelRect {
            x: screen_box.x - bar.rect.x,
            y: screen_box.y - bar.rect.y,
            ..screen_box
        };
        assert!(
            x0 >= box_.x && y0 >= box_.y && x1 <= box_.x + box_.w && y1 <= box_.y + box_.h,
            "悬停变化应限定在按钮方框 {box_:?} 内，实际 ({x0},{y0})-({x1},{y1})"
        );
    }

    /// 气泡文案：四个按钮都有「名称 · 快捷键」（与普通截图工具栏同格式）。
    #[test]
    fn every_button_has_tip_text() {
        for b in Button::ALL {
            let t = b.tip_text();
            assert!(t.contains(" · "), "{b:?} 的提示应带快捷键：{t}");
        }
        // 文案走语言表，断言取同一个来源，不写死某一种语言的句子
        assert_eq!(Button::Done.tip_text(), format!("{} · Enter", L::BarTipDone.text()));
    }

    /// 高 DPI 下状态条整体放大，按钮命中区同步（CAP-5）。
    #[test]
    fn bar_scales_with_dpi() {
        let base_bar = layout(100, 1600, 100, 600, 1080, base());
        let hidpi = layout(100, 1600, 100, 600, 2160, Ui::from_dpi(192));
        assert_eq!(hidpi.rect.h, base_bar.rect.h * 2, "状态条高度应翻倍");
        assert_eq!(hidpi.rect.w, base_bar.rect.w * 2, "状态条宽度应翻倍");
        // 最右侧按钮中心仍可命中
        let x = hidpi.rect.w - hidpi.ui.px(PAD_BASE) - hidpi.ui.px(BTN_BASE) / 2;
        assert_eq!(hidpi.hit(x, hidpi.rect.h / 2), Some(Button::Cancel));
    }

    /// 人工核对用：`cargo test bar_lang_dump -- --ignored --nocapture` 按语言各落两张 PNG
    /// （常驻提示 + 最长的那条失败提示），确认译文真的画得出来、也不截断。
    /// 量宽有单测守门，但「字体族缺字变豆腐块」这类只能靠眍着看。
    #[test]
    #[ignore]
    fn bar_lang_dump() {
        let bar = layout(0, 600, 0, 400, 1080, base());
        let prev = crate::i18n::current();
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set_current(lang);
            for (name, hint) in [("idle", Hint::None), ("failed", Hint::Failed)] {
                let mut px = Pixmap::new(bar.rect.w as u32, bar.rect.h as u32).unwrap();
                let state = State {
                    can_undo: true,
                    hint,
                    hover: None,
                };
                render(&mut px, &bar, &state, &crate::theme::LIGHT);
                let path = std::env::temp_dir().join(format!("airsnip-bar-{lang:?}-{name}.png"));
                std::fs::write(&path, px.encode_png().expect("png")).expect("写入 dump");
                eprintln!("已输出 {path:?}");
            }
        }
        crate::i18n::set_current(prev);
    }

    /// 人工核对用：`cargo test bar_visual_dump -- --ignored --nocapture` 落一张悬停态 PNG，
    /// 确认悬停底色是居中的正方形、浅 / 深主题下都能看出区别（几何断言看不出「太淡」）。
    #[test]
    #[ignore]
    fn bar_visual_dump() {
        let bar = layout(0, 600, 0, 400, 1080, base());
        for (name, palette) in [
            ("light", &crate::theme::LIGHT),
            ("dark", &crate::theme::palette(crate::theme::Theme::Dark)),
        ] {
            let mut px = Pixmap::new(bar.rect.w as u32, bar.rect.h as u32).unwrap();
            let state = State {
                can_undo: true,
                hint: Hint::None,
                hover: Some(Button::Done),
            };
            render(&mut px, &bar, &state, palette);
            let path = std::env::temp_dir().join(format!("airsnip-longshot-bar-{name}.png"));
            std::fs::write(&path, px.encode_png().expect("png")).expect("写入 dump");
            eprintln!("已输出 {path:?}");
        }
    }
}
