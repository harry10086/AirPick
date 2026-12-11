// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器布局与命中测试（STUDIO-6）：
//! - 顶行：最左汉堡菜单 `[☰]` + Chrome 无标题栏多标签栏 + 右上角窗口控制；
//! - 第一行主工具栏：1:1 即时编辑工具/色板/填充/线型/历史 + `[图像]`/`[效果]` 就地展开入口 + 右侧 `[复制][保存][贴图]`；
//! - 第二行统一上下文二级条（Inline Sub-Bar）：图像 / 效果 / 裁剪 / 序号 / 线型 / 文本 / 水印 / 参数步进器；
//! - 底栏：状态栏（左：尺寸/坐标/轻提示，右：缩放控制）。

use crate::editor::{ArrowHead, ArrowTail, BadgeMark, LineStyle, Tool};
use crate::overlay::geometry::{SelRect, in_rect};

pub const TAB_H_BASE: f32 = 36.0;
pub const ROW1_H_BASE: f32 = 38.0;
pub const ROW2_H_BASE: f32 = 34.0;
pub const STATUS_H_BASE: f32 = 28.0;

/// 快捷纯色块数量（6 色：红/橙/荧光黄/绿/蓝/黑 + 1 渐变，方便荧光笔与各类标注一键换色）。
pub const PALETTE_COUNT: usize = 6;

/// 第二行统一上下文二级条形态（无选中/移动态时彻底隐藏）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ContextRow {
    #[default]
    None,
    Image,
    Effects,
    Crop,
    Rect,
    Arrow,
    Glow,
    Blur,
    Number,
    LineStyle,
    Text,
    Water,
    Param,
}

/// 工具栏 / 二级条 / 菜单命令。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    MenuFont,
    ToggleImageBar,
    ToggleEffectsBar,
    ToggleLineBar,
    NewBlank,
    OpenFile,
    PasteTab,
    NewCapture,
    QuickCapture,
    Save,
    SaveAs,
    Copy,
    Pin,
    Undo,
    Redo,
    DeleteObj,
    Move,
    Tool(Tool),
    Eyedropper,
    InsertImage,
    Ocr,
    Swatch(usize),
    Gradient,
    PickColor,
    ToggleFill,
    SetLineStyle(LineStyle),
    SetBadgeMark(BadgeMark),
    ToggleBadgeInvert,
    SetRectRounded(bool),
    SetArrowHead(ArrowHead),
    SetArrowTail(ArrowTail),
    SetGlowEllipse(bool),
    SetBlurMosaic(bool),
    SetWaterImage(bool),
    SetWaterTile(bool),
    EditWaterText,
    PickWaterImage,
    ToggleBold,
    ToggleItalic,
    ToggleVertical,
    ParamDec,
    ParamInc,
    Crop,
    CropApply,
    CropCancel,
    RotateCcw,
    RotateCw,
    FlipH,
    FlipV,
    ResizeApply,
    ResizeDec,
    ResizeInc,
    ExpandApply,
    ExpandDec,
    ExpandInc,
    ToggleCanvasTransparent,
    Beautify,
    SetBeautifyBg(usize),
    Grayscale,
    Invert,
    Sharpen,
    Brighten,
    RoundCorners,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    ZoomFit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    WinMenu,
    Tab(usize),
    TabClose(usize),
    TabNew,
    WinMin,
    WinMax,
    WinClose,
    Cmd(Cmd),
    Canvas,
}

pub struct Layout {
    pub tab_bar: SelRect,
    pub row1: SelRect,
    pub row2: Option<SelRect>,
    pub viewport: SelRect,
    pub status_bar: SelRect,
    pub win_menu: SelRect,
    pub tabs: Vec<(SelRect, SelRect)>,
    pub tab_new: SelRect,
    pub win_min: SelRect,
    pub win_max: SelRect,
    pub win_close: SelRect,
    pub items: Vec<(SelRect, Cmd)>,
    pub dividers: Vec<(i32, i32, i32)>,
    pub seg_box: Option<SelRect>,
    pub seg_box2: Option<SelRect>,
    pub stepper_box: Option<SelRect>,
    pub stepper_val: Option<SelRect>,
    pub stepper_label_x: i32,
    pub stepper2_box: Option<SelRect>,
    pub stepper2_val: Option<SelRect>,
}

impl Layout {
    pub fn compute(w: i32, h: i32, tab_count: usize, context: ContextRow, scale: f32) -> Self {
        let px = |v: f32| (v * scale).round() as i32;
        let tab_h = px(TAB_H_BASE);
        let row1_h = px(ROW1_H_BASE);
        let row2_h = if context == ContextRow::None {
            0
        } else {
            px(ROW2_H_BASE)
        };
        let status_h = px(STATUS_H_BASE);
        let view_y = tab_h + row1_h + row2_h;
        let view_h = (h - view_y - status_h).max(1);

        let tab_bar = SelRect {
            x: 0,
            y: 0,
            w,
            h: tab_h,
        };
        let row1 = SelRect {
            x: 0,
            y: tab_h,
            w,
            h: row1_h,
        };
        let row2 = (row2_h > 0).then_some(SelRect {
            x: 0,
            y: tab_h + row1_h,
            w,
            h: row2_h,
        });
        let viewport = SelRect {
            x: 0,
            y: view_y,
            w,
            h: view_h,
        };
        let status_bar = SelRect {
            x: 0,
            y: (h - status_h).max(view_y),
            w,
            h: status_h,
        };

        // 1) 顶行：最左汉堡菜单 + Chrome 标签栏 + 右上角窗口控制
        let pad = px(6.0);
        let gap = px(4.0);
        let menu_w = px(38.0);
        let win_menu = SelRect {
            x: 0,
            y: 0,
            w: menu_w,
            h: tab_h,
        };
        let tab_pad_l = menu_w + px(8.0);
        let cap_w = px(42.0);
        let win_close = SelRect {
            x: w - cap_w,
            y: 0,
            w: cap_w,
            h: tab_h,
        };
        let win_max = SelRect {
            x: w - cap_w * 2,
            y: 0,
            w: cap_w,
            h: tab_h,
        };
        let win_min = SelRect {
            x: w - cap_w * 3,
            y: 0,
            w: cap_w,
            h: tab_h,
        };
        let new_w = px(26.0);
        let close_w = px(18.0);
        let avail_tabs = (w - tab_pad_l - cap_w * 3 - new_w - px(20.0)).max(px(80.0));
        let tab_w = if tab_count == 0 {
            px(200.0)
        } else {
            (avail_tabs / tab_count as i32).clamp(px(80.0), px(200.0))
        };
        let mut tabs = Vec::with_capacity(tab_count);
        let (mut tx, ty, th) = (tab_pad_l, px(6.0), tab_h - px(6.0));
        for _ in 0..tab_count {
            let tr = SelRect {
                x: tx,
                y: ty,
                w: tab_w,
                h: th,
            };
            let cr = SelRect {
                x: tr.x + tr.w - close_w - px(8.0),
                y: tr.y + (tr.h - close_w) / 2,
                w: close_w,
                h: close_w,
            };
            tabs.push((tr, cr));
            tx += tab_w;
        }
        let tab_new = SelRect {
            x: tx + px(6.0),
            y: ty + (th - new_w) / 2,
            w: new_w,
            h: new_w,
        };

        // 2) 第一行主工具栏（1:1 即时编辑纯图标工具条 + [图像][效果] 展开按钮 + 右侧输出）
        let btn = px(26.0);
        let sw = px(20.0);
        let r1y = row1.y + (row1.h - btn) / 2;
        let swy = row1.y + (row1.h - sw) / 2;
        let mut items = Vec::with_capacity(44);
        let mut dividers = Vec::new();
        let mut x = pad;

        push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::Move);
        for t in Tool::ALL {
            push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::Tool(t));
        }
        push_sep(&mut dividers, &mut x, row1, px(2.0), px(6.0));
        for cmd in [Cmd::Eyedropper, Cmd::InsertImage, Cmd::Ocr] {
            push_item(&mut items, &mut x, gap, btn, r1y, btn, cmd);
        }
        push_sep(&mut dividers, &mut x, row1, px(2.0), px(6.0));
        for i in 0..PALETTE_COUNT {
            push_item(&mut items, &mut x, gap, sw, swy, sw, Cmd::Swatch(i));
        }
        push_item(&mut items, &mut x, gap, sw, swy, sw, Cmd::Gradient);
        push_item(&mut items, &mut x, gap, sw, swy, sw, Cmd::PickColor);
        push_sep(&mut dividers, &mut x, row1, px(2.0), px(6.0));
        push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::ToggleFill);
        push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::ToggleLineBar);
        push_sep(&mut dividers, &mut x, row1, px(2.0), px(6.0));
        push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::ToggleImageBar);
        push_item(&mut items, &mut x, gap, btn, r1y, btn, Cmd::ToggleEffectsBar);
        push_sep(&mut dividers, &mut x, row1, px(2.0), px(6.0));
        for cmd in [Cmd::Undo, Cmd::Redo, Cmd::DeleteObj] {
            push_item(&mut items, &mut x, gap, btn, r1y, btn, cmd);
        }

        let mut rx1 = w - pad;
        for cmd in [Cmd::QuickCapture, Cmd::Pin, Cmd::Save, Cmd::Copy] {
            rx1 -= btn;
            items.push((
                SelRect {
                    x: rx1,
                    y: r1y,
                    w: btn,
                    h: btn,
                },
                cmd,
            ));
            rx1 -= gap;
        }

        // 3) 第二行统一上下文二级条（分段胶囊 + 成组步进器）
        let (mut seg_box, mut seg_box2, mut stepper_box, mut stepper_val, mut stepper_label_x) =
            (None, None, None, None, 0);
        let (mut stepper2_box, mut stepper2_val) = (None, None);
        if let Some(r2) = row2 {
            let b2 = px(24.0);
            let r2y = r2.y + (r2.h - b2) / 2;
            let mut x2 = pad + px(2.0);
            match context {
                ContextRow::Image => {
                    let g2 = px(2.0);
                    push_item(&mut items, &mut x2, g2, px(38.0), r2y, b2, Cmd::Crop);
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    for (bw, cmd) in [
                        (44.0, Cmd::RotateCcw),
                        (44.0, Cmd::RotateCw),
                        (26.0, Cmd::FlipH),
                        (26.0, Cmd::FlipV),
                    ] {
                        push_item(&mut items, &mut x2, g2, px(bw), r2y, b2, cmd);
                    }
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    push_item(&mut items, &mut x2, g2, px(38.0), r2y, b2, Cmd::ResizeApply);
                    let (sb, sv) =
                        push_stepper_cmds(&mut items, &mut x2, r2y, b2, px(40.0), Cmd::ResizeDec, Cmd::ResizeInc);
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    push_item(&mut items, &mut x2, g2, px(38.0), r2y, b2, Cmd::ExpandApply);
                    let (sb2, sv2) =
                        push_stepper_cmds(&mut items, &mut x2, r2y, b2, px(42.0), Cmd::ExpandDec, Cmd::ExpandInc);
                    (stepper2_box, stepper2_val) = (Some(sb2), Some(sv2));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    push_item(&mut items, &mut x2, g2, px(48.0), r2y, b2, Cmd::ToggleCanvasTransparent);
                }
                ContextRow::Effects => {
                    let g2 = px(2.0);
                    push_item(&mut items, &mut x2, g2, px(64.0), r2y, b2, Cmd::Beautify);
                    let chip = px(16.0);
                    let chip_y = r2.y + (r2.h - chip) / 2;
                    for bi in 0..super::effects::BEAUTIFY_PRESETS.len() {
                        push_item(&mut items, &mut x2, px(3.0), chip, chip_y, chip, Cmd::SetBeautifyBg(bi));
                    }
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    for (bw, cmd) in [
                        (38.0, Cmd::Grayscale),
                        (38.0, Cmd::Invert),
                        (38.0, Cmd::Sharpen),
                        (38.0, Cmd::Brighten),
                    ] {
                        push_item(&mut items, &mut x2, g2, px(bw), r2y, b2, cmd);
                    }
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    push_item(&mut items, &mut x2, g2, px(42.0), r2y, b2, Cmd::RoundCorners);
                    stepper_label_x = x2;
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Crop => {
                    push_item(&mut items, &mut x2, gap, px(116.0), r2y, b2, Cmd::CropApply);
                    push_item(&mut items, &mut x2, gap, px(76.0), r2y, b2, Cmd::CropCancel);
                }
                ContextRow::Rect => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(54.0),
                        &[Cmd::SetRectRounded(false), Cmd::SetRectRounded(true)],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(36.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Arrow => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(48.0),
                        &[
                            Cmd::SetArrowHead(ArrowHead::Solid),
                            Cmd::SetArrowHead(ArrowHead::Concave),
                            Cmd::SetArrowHead(ArrowHead::Open),
                        ],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    seg_box2 = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(48.0),
                        &[
                            Cmd::SetArrowTail(ArrowTail::None),
                            Cmd::SetArrowTail(ArrowTail::Arrow),
                            Cmd::SetArrowTail(ArrowTail::Dot),
                        ],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(36.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Glow => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(54.0),
                        &[Cmd::SetGlowEllipse(false), Cmd::SetGlowEllipse(true)],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(48.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(42.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Blur => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(64.0),
                        &[Cmd::SetBlurMosaic(false), Cmd::SetBlurMosaic(true)],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(44.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Number => {
                    let cmds = BadgeMark::STUDIO_ALL.map(Cmd::SetBadgeMark);
                    seg_box = Some(push_segmented(&mut items, &mut x2, r2y, b2, px(30.0), &cmds));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    push_item(&mut items, &mut x2, gap, px(44.0), r2y, b2, Cmd::ToggleBadgeInvert);
                }
                ContextRow::LineStyle => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(44.0),
                        &[
                            Cmd::SetLineStyle(LineStyle::Solid),
                            Cmd::SetLineStyle(LineStyle::Dashed),
                            Cmd::SetLineStyle(LineStyle::DashDot),
                        ],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(36.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Text => {
                    push_item(&mut items, &mut x2, gap, px(128.0), r2y, b2, Cmd::MenuFont);
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    push_item(&mut items, &mut x2, gap, b2, r2y, b2, Cmd::ToggleBold);
                    push_item(&mut items, &mut x2, gap, b2, r2y, b2, Cmd::ToggleItalic);
                    push_item(&mut items, &mut x2, gap, px(38.0), r2y, b2, Cmd::ToggleVertical);
                    push_sep(&mut dividers, &mut x2, r2, px(2.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(36.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(36.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::Water => {
                    seg_box = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(48.0),
                        &[Cmd::SetWaterImage(false), Cmd::SetWaterImage(true)],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    seg_box2 = Some(push_segmented(
                        &mut items,
                        &mut x2,
                        r2y,
                        b2,
                        px(48.0),
                        &[Cmd::SetWaterTile(false), Cmd::SetWaterTile(true)],
                    ));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    stepper_label_x = x2;
                    x2 += px(48.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                    push_sep(&mut dividers, &mut x2, r2, px(4.0), px(6.0));
                    push_item(&mut items, &mut x2, gap, px(54.0), r2y, b2, Cmd::EditWaterText);
                    push_item(&mut items, &mut x2, gap, px(54.0), r2y, b2, Cmd::PickWaterImage);
                }
                ContextRow::Param => {
                    stepper_label_x = x2;
                    x2 += px(44.0);
                    let (sb, sv) = push_stepper(&mut items, &mut x2, r2y, b2, px(40.0));
                    (stepper_box, stepper_val) = (Some(sb), Some(sv));
                }
                ContextRow::None => {}
            }
        }

        // 4) 状态栏右侧：缩放控制（- | 100% | + | 适应）
        let zb = px(20.0);
        let zy = status_bar.y + (status_bar.h - zb) / 2;
        let mut zx = w - pad;
        zx -= px(42.0);
        items.push((
            SelRect {
                x: zx,
                y: zy,
                w: px(42.0),
                h: zb,
            },
            Cmd::ZoomFit,
        ));
        zx -= gap + zb;
        items.push((
            SelRect {
                x: zx,
                y: zy,
                w: zb,
                h: zb,
            },
            Cmd::ZoomIn,
        ));
        zx -= px(42.0);
        items.push((
            SelRect {
                x: zx,
                y: zy,
                w: px(42.0),
                h: zb,
            },
            Cmd::ZoomReset,
        ));
        zx -= zb;
        items.push((
            SelRect {
                x: zx,
                y: zy,
                w: zb,
                h: zb,
            },
            Cmd::ZoomOut,
        ));

        Self {
            tab_bar,
            row1,
            row2,
            viewport,
            status_bar,
            win_menu,
            tabs,
            tab_new,
            win_min,
            win_max,
            win_close,
            items,
            dividers,
            seg_box,
            seg_box2,
            stepper_box,
            stepper_val,
            stepper_label_x,
            stepper2_box,
            stepper2_val,
        }
    }

    pub fn hit_test(&self, x: i32, y: i32) -> Option<Hit> {
        if in_rect(self.win_menu, x, y) {
            return Some(Hit::WinMenu);
        }
        if in_rect(self.win_close, x, y) {
            return Some(Hit::WinClose);
        }
        if in_rect(self.win_max, x, y) {
            return Some(Hit::WinMax);
        }
        if in_rect(self.win_min, x, y) {
            return Some(Hit::WinMin);
        }
        for (i, (tr, cr)) in self.tabs.iter().enumerate() {
            if in_rect(*cr, x, y) {
                return Some(Hit::TabClose(i));
            }
            if in_rect(*tr, x, y) {
                return Some(Hit::Tab(i));
            }
        }
        if in_rect(self.tab_new, x, y) {
            return Some(Hit::TabNew);
        }
        for &(r, cmd) in &self.items {
            if in_rect(r, x, y) {
                return Some(Hit::Cmd(cmd));
            }
        }
        if in_rect(self.viewport, x, y) {
            return Some(Hit::Canvas);
        }
        None
    }
}

fn push_item(items: &mut Vec<(SelRect, Cmd)>, x: &mut i32, gap: i32, bw: i32, y: i32, bh: i32, cmd: Cmd) {
    items.push((SelRect { x: *x, y, w: bw, h: bh }, cmd));
    *x += bw + gap;
}

fn push_sep(dividers: &mut Vec<(i32, i32, i32)>, x: &mut i32, row: SelRect, pre: i32, post: i32) {
    *x += pre;
    dividers.push((*x, row.y + post, row.h - post * 2));
    *x += post;
}

fn push_segmented(items: &mut Vec<(SelRect, Cmd)>, x: &mut i32, y: i32, h: i32, seg_w: i32, cmds: &[Cmd]) -> SelRect {
    let bx = *x;
    for &c in cmds {
        items.push((SelRect { x: *x, y, w: seg_w, h }, c));
        *x += seg_w;
    }
    SelRect {
        x: bx,
        y,
        w: seg_w * cmds.len() as i32,
        h,
    }
}

fn push_stepper(items: &mut Vec<(SelRect, Cmd)>, x: &mut i32, y: i32, h: i32, val_w: i32) -> (SelRect, SelRect) {
    push_stepper_cmds(items, x, y, h, val_w, Cmd::ParamDec, Cmd::ParamInc)
}

fn push_stepper_cmds(
    items: &mut Vec<(SelRect, Cmd)>,
    x: &mut i32,
    y: i32,
    h: i32,
    val_w: i32,
    dec: Cmd,
    inc: Cmd,
) -> (SelRect, SelRect) {
    let bx = *x;
    items.push((SelRect { x: *x, y, w: h, h }, dec));
    *x += h;
    let val = SelRect { x: *x, y, w: val_w, h };
    *x += val_w;
    items.push((SelRect { x: *x, y, w: h, h }, inc));
    *x += h;
    (
        SelRect {
            x: bx,
            y,
            w: h * 2 + val_w,
            h,
        },
        val,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_regions_cover_window_without_overlap() {
        let lay = Layout::compute(1200, 800, 3, ContextRow::Image, 1.0);
        let r2 = lay.row2.unwrap();
        assert_eq!(lay.tab_bar.y + lay.tab_bar.h, lay.row1.y);
        assert_eq!(lay.row1.y + lay.row1.h, r2.y);
        assert_eq!(r2.y + r2.h, lay.viewport.y);
        assert_eq!(lay.viewport.y + lay.viewport.h, lay.status_bar.y);
        assert_eq!(lay.status_bar.y + lay.status_bar.h, 800);
        assert_eq!(lay.hit_test(10, 10), Some(Hit::WinMenu));
    }

    #[test]
    fn context_none_hides_second_row() {
        let lay = Layout::compute(1200, 800, 2, ContextRow::None, 1.0);
        assert!(lay.row2.is_none());
        assert_eq!(lay.row1.y + lay.row1.h, lay.viewport.y);
    }

    #[test]
    fn hit_test_prioritizes_tab_close_over_tab_body() {
        let lay = Layout::compute(1200, 800, 2, ContextRow::None, 1.0);
        let (_, cr) = lay.tabs[1];
        assert_eq!(lay.hit_test(cr.x + 2, cr.y + 2), Some(Hit::TabClose(1)));
        let (tr, _) = lay.tabs[1];
        assert_eq!(lay.hit_test(tr.x + 4, tr.y + 4), Some(Hit::Tab(1)));
        assert_eq!(
            lay.hit_test(lay.viewport.x + 50, lay.viewport.y + 50),
            Some(Hit::Canvas)
        );
    }
}
