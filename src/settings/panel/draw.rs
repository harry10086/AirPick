// SPDX-License-Identifier: GPL-3.0-only
//! 设置面板自绘（M3）：tiny-skia 绘制控件，文字经 DirectWrite 栅格化（PRD §6.4）。
//! 布局：左侧分类导航 + 右侧内容区。

use tiny_skia::{Pixmap, Rect, Transform};

use crate::editor::Point;
use crate::overlay::geometry::SelRect;
use crate::overlay::shape::{paint_of, rounded_rect};
use crate::render::text as dwrite;

use super::Panel;
use super::controls::{Item, Layout, NAV_W, RowId, RowKind, Section};

/// 绘制整个面板：双色调底面 → 卡片容器 → 页签容器 → 导航栏 → 节标题 → 内容行。
pub(super) fn render(pixmap: &mut Pixmap, panel: &Panel, layout: &Layout) {
    let p = panel.palette;
    let s = panel.scale;
    let dark = p.bg[0] < 128;
    let canvas_bg = if dark { [30, 31, 35, 255] } else { [247, 248, 250, 255] };
    let nav_bg = if dark { [24, 25, 28, 255] } else { [239, 241, 245, 255] };
    let nav_w = (NAV_W as f32 * s) as f32;
    pixmap.fill(tiny_skia::Color::from_rgba8(
        canvas_bg[0],
        canvas_bg[1],
        canvas_bg[2],
        255,
    ));
    if let Some(nr) = Rect::from_xywh(0.0, 0.0, nav_w, layout.height as f32) {
        pixmap.fill_rect(nr, &paint_of(nav_bg), Transform::identity(), None);
    }
    // 内容卡片容器（通用 / 外观 / 保存 / 关于页）：白/深灰圆角卡片 + 行间细分割线
    draw_section_cards(pixmap, panel, layout, dark);
    // 快捷键页子页签的容器（ADR 0041）：**必须先于** `Tab` 项画，否则这层不透明的
    // 底会把页签文字盖掉（曾经就错在这里：标签看不见）。
    if let Some(bar) = layout.tab_bar {
        rounded_rect(
            pixmap,
            bar,
            (8.0 * s) as f32,
            if dark { [40, 42, 46, 255] } else { [255, 255, 255, 255] },
            Some(p.border),
        );
    }
    let mut nav_idx = 0usize;
    let mut row_idx = 0usize;
    for item in &layout.items {
        match item {
            Item::Nav(sec) => {
                draw_nav_item(pixmap, panel, *sec, nav_idx);
                nav_idx += 1;
            }
            Item::Tab(tab) => draw_tab(pixmap, panel, tab),
            Item::Row(row) => {
                draw_row(pixmap, panel, row, row_idx);
                row_idx += 1;
            }
        }
    }
    draw_content_header(pixmap, panel);
    // 「变量说明」浮层（OUT-2 / ADR 0041）：画在所有行之上，避免被后面的行盖掉
    super::savepage::draw_help(pixmap, panel);
    // 展开的下拉列表（OUT-2 / ADR 0041）：比行更晚画，才能盖住下面的内容
    super::savepage::draw_list(pixmap, panel, layout);
    // 「工具栏」页脚注（文件组全隐时的提醒，EDT-16 R7）
    super::toolbar_page::draw_hint(pixmap, panel, layout);
    // 导航与内容分隔线
    let h = layout.height;
    let nav_w = (NAV_W as f32 * panel.scale) as f32;
    if let Some(rect) = Rect::from_xywh(nav_w - 1.0, 0.0, 1.0, h as f32) {
        pixmap.fill_rect(rect, &paint_of(p.divider), Transform::identity(), None);
    }
    // 「我要反馈」轻通知（SYS-8）：画在最上层
    super::copyinfo::draw_toast(pixmap, panel, layout.height);
}

/// 左侧导航项：圆角胶囊高亮 + 内部圆角强调指示条（Win11 Fluent 风格）。
fn draw_nav_item(pixmap: &mut Pixmap, panel: &Panel, sec: Section, idx: usize) {
    let p = panel.palette;
    let s = panel.scale;
    let h = (super::controls::NAV_H as f32 * s) as i32;
    let nw = (super::controls::NAV_W as f32 * s) as i32;
    let rect = SelRect {
        x: 0,
        y: idx as i32 * h,
        w: nw,
        h,
    };
    let selected = panel.section == sec;
    let hovered = panel.nav_hover == Some(sec);
    let mx = (8.0 * s) as i32;
    let my = (3.0 * s) as i32;
    let pill = SelRect {
        x: mx,
        y: rect.y + my,
        w: (nw - mx * 2).max(1),
        h: (h - my * 2).max(1),
    };
    if selected {
        rounded_rect(pixmap, pill, 6.0 * s, p.accent_soft, None);
        let bar_h = (16.0 * s).round() as i32;
        let bar = SelRect {
            x: pill.x + (2.0 * s) as i32,
            y: pill.y + (pill.h - bar_h) / 2,
            w: (3.0 * s).max(2.0) as i32,
            h: bar_h,
        };
        rounded_rect(pixmap, bar, 1.5 * s, p.accent, None);
    } else if hovered {
        rounded_rect(pixmap, pill, 6.0 * s, p.row_hover, None);
    }
    let size = 14.0 * s;
    let color = if selected { p.accent } else { p.text };
    let x = pill.x as f32 + 12.0 * s;
    let y = rect.y as f32 + (rect.h as f32 - size * 1.2) / 2.0;
    draw_text(pixmap, x, y, sec.title(), size, color);
}

/// 为通用 / 外观 / 保存 / 关于 / 工具栏 / 快捷键页绘制 Win11 风格圆角卡片容器。
fn draw_section_cards(pixmap: &mut Pixmap, panel: &Panel, layout: &Layout, dark: bool) {
    let p = panel.palette;
    let s = panel.scale;
    let card_bg = if dark { [41, 43, 47, 255] } else { [255, 255, 255, 255] };
    let pad = (super::controls::PAD as f32 * s) as i32;
    let cx = (super::controls::NAV_W as f32 * s) as i32 + (pad / 2);
    let cw = (super::controls::W as f32 * s) as i32 - cx - (pad / 2);

    if panel.section == Section::Toolbar {
        // 每组一张独立圆角卡片（工具 / 颜色 / 编辑 / 输出 / 文件），彻底告别满屏散落开关
        let mut group_top: Option<i32> = None;
        let mut group_bot = 0i32;
        let flush = |pixmap: &mut Pixmap, top: i32, bot: i32| {
            let cy = top;
            let ch = (bot - top).max(1) + (2.0 * s) as i32;
            rounded_rect(
                pixmap,
                SelRect {
                    x: cx,
                    y: cy,
                    w: cw,
                    h: ch,
                },
                7.0 * s,
                card_bg,
                Some(p.border),
            );
        };
        for it in &layout.items {
            let Item::Row(r) = it else { continue };
            if r.kind == RowKind::Group {
                if let Some(top) = group_top {
                    flush(pixmap, top, group_bot);
                }
                group_top = Some(r.rect.y);
                group_bot = r.rect.y + r.rect.h;
            } else {
                group_bot = group_bot.max(r.rect.y + r.rect.h);
            }
        }
        if let Some(top) = group_top {
            flush(pixmap, top, group_bot);
        }
        return;
    }

    if panel.section == Section::Hotkeys {
        let keys: Vec<&super::controls::Row> = layout
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Row(r) if r.kind == RowKind::KeyCap => Some(r),
                _ => None,
            })
            .collect();
        if let (Some(first), Some(last)) = (keys.first(), keys.last()) {
            let cy = first.rect.y;
            let ch = (last.rect.y + last.rect.h) - first.rect.y + (2.0 * s) as i32;
            rounded_rect(
                pixmap,
                SelRect {
                    x: cx,
                    y: cy,
                    w: cw,
                    h: ch,
                },
                8.0 * s,
                card_bg,
                Some(p.border),
            );
        }
        return;
    }

    let rows: Vec<&super::controls::Row> = layout
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Row(r) if r.kind != RowKind::Readonly || r.id == RowId::QuickDir || r.id == RowId::QuickPreview => {
                Some(r)
            }
            _ => None,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let first = rows[0];
    let last = rows[rows.len() - 1];
    let cy = first.rect.y;
    let ch = (last.rect.y + last.rect.h) - first.rect.y + (2.0 * s) as i32;
    rounded_rect(
        pixmap,
        SelRect {
            x: cx,
            y: cy,
            w: cw,
            h: ch,
        },
        8.0 * s,
        card_bg,
        Some(p.border),
    );
    // 行间柔和分割线
    let div_x = cx + (12.0 * s) as i32;
    let div_w = (cw - (24.0 * s) as i32).max(1);
    for r in &rows[..rows.len() - 1] {
        let ly = (r.rect.y + r.rect.h) as f32;
        if let Some(line) = Rect::from_xywh(div_x as f32, ly, div_w as f32, 1.0) {
            pixmap.fill_rect(line, &paint_of(p.divider), Transform::identity(), None);
        }
    }
}

/// 快捷键页的子页签（ADR 0041）：分段控件——未选中透明（只靠外框让人知道这排可点），
/// 选中项内缩成一个强调色胶囊，悬停项给浅底。三个页签等宽，因此选中态不会让文字跳位。
fn draw_tab(pixmap: &mut Pixmap, panel: &Panel, tab: &super::controls::Tab) {
    let p = panel.palette;
    let s = panel.scale;
    let selected = panel.hotkey_group == tab.group;
    let hovered = panel.tab_hover == Some(tab.group);
    let inset = (super::controls::TAB_INSET as f32 * s) as i32;
    let pill = SelRect {
        x: tab.rect.x + inset,
        y: tab.rect.y + inset,
        w: tab.rect.w - inset * 2,
        h: tab.rect.h - inset * 2,
    };
    if selected {
        rounded_rect(pixmap, pill, (6.0 * s) as f32, p.accent_soft, Some(p.accent));
    } else if hovered {
        rounded_rect(pixmap, pill, (6.0 * s) as f32, p.row_hover, None);
    }
    let size = 15.0 * s;
    let title = tab.group.title();
    let (tw, _) = dwrite::measure(title, &dwrite::FontSpec::new(size));
    let x = tab.rect.x as f32 + (tab.rect.w as f32 - tw) / 2.0;
    let y = tab.rect.y as f32 + (tab.rect.h as f32 - size * 1.2) / 2.0;
    let color = if selected {
        p.accent
    } else if hovered {
        p.text
    } else {
        p.text_dim
    };
    draw_text(pixmap, x, y, title, size, color);
}

/// 右侧内容区顶部节标题。
fn draw_content_header(pixmap: &mut Pixmap, panel: &Panel) {
    let p = panel.palette;
    let s = panel.scale;
    let size = 18.0 * s;
    let x = (super::controls::NAV_W as f32 + super::controls::PAD as f32) * s;
    draw_text(
        pixmap,
        x,
        (10.0 * s).max(4.0),
        panel.section.header_title(),
        size,
        p.text,
    );
}

/// 绘制一行：悬停底色 + 标签 + 右侧控件。
fn draw_row(pixmap: &mut Pixmap, panel: &Panel, row: &super::controls::Row, idx: usize) {
    let p = panel.palette;
    let s = panel.scale;
    let hovered = panel.hover == Some(idx);
    if matches!(row.id, RowId::Toolbar(_)) {
        super::toolbar_page::draw_slot_chip(pixmap, panel, row, hovered);
        return;
    }
    // 悬停底色：圆角矩形，比内容外扩 `HOVER_PAD`，四周留出余量（不再紧贴控件）。
    // 按钮行不高亮整行（否则是一条长条），改由按钮自身高亮（见 `link::draw_button`）；
    // 「关于」行亦然——整行只有一个「我要反馈」按钮可点。
    if hovered && !matches!(row.kind, RowKind::Button | RowKind::About) {
        rounded_rect(pixmap, row.hover, (6.0 * s) as f32, p.row_hover, None);
    }
    let size = 14.5 * s;
    let lx = row.rect.x as f32 + row.label_pad as f32;
    // 支持项目块与组头的标签由各自的绘制函数负责，此处不重复绘制
    if !matches!(row.kind, RowKind::Qr | RowKind::Group) {
        // 快捷键单元格（ADR 0041）：标签左、键帽右并排，垂直居中
        let ly = row.rect.y as f32 + (row.rect.h as f32 - size * 1.2) / 2.0;
        // 开关行文案跟状态走（ADR 0036）：关闭态写默认行为，开启态写被打开的那个行为，
        // 否则用户看不出「开」到底是哪个含义。
        let label = toggle_label(row.id, &panel.config).unwrap_or(row.label);
        draw_text(pixmap, lx, ly, label, size, p.text);
    }
    match row.kind {
        RowKind::Toggle => super::widgets::draw_toggle(pixmap, panel, row),
        RowKind::Group => super::toolbar_page::draw_group(pixmap, panel, row, hovered),
        RowKind::KeyCap => super::keycap::draw(pixmap, panel, row, hovered),
        RowKind::Radio => super::widgets::draw_radio(pixmap, panel, row),
        RowKind::Readonly => super::widgets::draw_readonly(pixmap, panel, row),
        RowKind::About => draw_about(pixmap, panel, row, hovered),
        RowKind::Link => super::link::draw_link(pixmap, panel, row),
        RowKind::Button => super::link::draw_button(pixmap, panel, row, hovered),
        RowKind::Qr => super::reward::draw_block(pixmap, panel, row),
        // OUT-2 / ADR 0041：路径模板输入框、格式 / 同名下拉、预览行
        RowKind::TextInput => super::textbox::draw(pixmap, panel),
        RowKind::Select => super::savepage::draw(pixmap, panel, row),
    }
}

/// 开关行的动态标签：贴图位置与双击选区已升级为真下拉，所有行现均使用静态标签。
pub(super) fn toggle_label(_id: RowId, _cfg: &crate::settings::Config) -> Option<&'static str> {
    None
}

/// 关于行：右侧以精致圆角徽标显示版本号。
fn draw_about(pixmap: &mut Pixmap, panel: &Panel, row: &super::controls::Row, _hovered: bool) {
    let p = panel.palette;
    let s = panel.scale;
    let text = format!("v{}", env!("CARGO_PKG_VERSION"));
    let size = 13.0 * s;
    let (tw, _) = dwrite::measure(&text, &dwrite::FontSpec::new(size));
    let bw = (tw + 16.0 * s).round() as i32;
    let bh = (22.0 * s).round() as i32;
    let bx = row.control.x + row.control.w - bw;
    let by = row.control.y + (row.control.h - bh) / 2;
    rounded_rect(
        pixmap,
        SelRect {
            x: bx,
            y: by,
            w: bw,
            h: bh,
        },
        11.0 * s,
        p.accent_soft,
        None,
    );
    let tx = bx as f32 + (bw as f32 - tw) * 0.5;
    let ty = by as f32 + (bh as f32 - size * 1.2) * 0.5;
    draw_text(pixmap, tx, ty, &text, size, p.accent);
}

/// 右侧对齐的说明文本（只读行 / 关于行共用）。
pub(super) fn draw_right_text(pixmap: &mut Pixmap, panel: &Panel, row: &super::controls::Row, text: &str) {
    let size = 14.5 * panel.scale;
    let (w, _) = dwrite::measure(text, &dwrite::FontSpec::new(size));
    let x = row.control.x + row.control.w as i32 - w as i32;
    let y = row.rect.y as f32 + (row.rect.h as f32 - size * 1.2) / 2.0;
    draw_text(pixmap, x as f32, y, text, size, panel.palette.text_dim);
}

/// 经 DirectWrite 栅格化文本（位置为左上角物理像素）；其他绘制模块共用。
pub(super) fn draw_text(pixmap: &mut Pixmap, x: f32, y: f32, text: &str, size: f32, color: [u8; 4]) {
    let spec = dwrite::FontSpec::new(size);
    dwrite::draw(pixmap, Point::new(x, y), text, &spec, color, Transform::identity());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Config;

    #[test]
    fn toggle_labels_are_static() {
        for id in [
            RowId::Autostart,
            RowId::ConfirmCancel,
            RowId::AutoCheckUpdate,
            RowId::WindowSnap,
            RowId::AutoOpenStudio,
        ] {
            assert_eq!(toggle_label(id, &Config::default()), None, "{id:?} 不应有动态文案");
        }
    }
}
