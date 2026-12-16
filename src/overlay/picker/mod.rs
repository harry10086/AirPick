// SPDX-License-Identifier: GPL-3.0-only
//! 屏幕吸色（取色器）状态（issue #255 / ADR 0055）。
//!
//! 显示判据只有一条：**`Mode::Move` 且不在拖拽 / 文本输入 / 贴图编辑中**。
//! `Mode` 只有 `Move` 与 `Draw(Tool)` 两个变体（ADR 0036），框选完成后缺省就是 `Move`，
//! **无选区也属于 `Move`** —— 所以「无选区时常显」与「移动态一直显示」是同一个条件，
//! 与 PixPin 的行为一致：切到矩形 / 箭头等绘制工具后色值提示消失。
//!
//! 挂在既有模式上而不是新增工具栏格子：工具栏在 1280×720@200% 已经比屏幕宽
//! （`toolbar::tests::bar_wider_than_screen_is_left_aligned`），可见性元素已 25 个、
//! `Tool` 枚举已 11 个、快捷键页键帽行已 21 项，再加一个元素是负收益。

use super::geometry::{SelRect, union_rect};

pub(super) mod color;
pub(super) mod draw;
mod input;
pub(super) mod magnifier;

pub(in crate::overlay) use color::Rgba;
pub(crate) use color::{Format, format_take};

/// 取色器运行态。
///
/// 采样点与鼠标位置**半解耦**：平时跟着准心走，方向键微调后暂时偏离光标
/// （`nudge_picker`），鼠标一旦真的移动（`WM_MOUSEMOVE` → `refresh_picker` →
/// `set_point`）就立刻吸回来。鼠标不动时系统不发 `WM_MOUSEMOVE`，所以微调结果能稳住；
/// 从用户视角看就是「不动鼠标时方向键管用」。
#[derive(Clone, Copy, Debug)]
pub(super) struct Picker {
    /// 采样点（画布坐标，= 准心位置）。
    pub(super) rx: i32,
    pub(super) ry: i32,
    /// 当前显示格式。
    pub(super) format: Format,
    /// 采到的颜色（越界 / 画布外时为 `None`，此时不画浮层）。
    pub(super) color: Option<Rgba>,
    /// 浮层矩形（放大镜 + 色值框整体，`draw::layout` 算出）。
    pub(super) rect: Option<SelRect>,
}

impl Default for Picker {
    fn default() -> Self {
        Self {
            rx: 0,
            ry: 0,
            format: Format::Hex,
            color: None,
            rect: None,
        }
    }
}

impl Picker {
    /// 按配置的初始格式构造（跨截图记忆，issue #255 反馈）。
    pub(super) fn with_format(format: Format) -> Self {
        Self {
            format,
            ..Self::default()
        }
    }
    /// 采样点移动（`WM_MOUSEMOVE`）。返回**是否需要重绘**：
    /// 采样点变了才需要，同一像素内移动直接跳过（逐帧重画整块浮层很贵）。
    pub(super) fn set_point(&mut self, rx: i32, ry: i32) -> bool {
        if self.rx == rx && self.ry == ry {
            return false;
        }
        self.rx = rx;
        self.ry = ry;
        true
    }

    /// 切换格式（`Shift`），返回是否真的变了，并把新格式记到静态槽（跨截图记忆）。
    pub(super) fn cycle_format(&mut self) -> bool {
        self.format = self.format.next();
        // 每次切都写：本次截图若直接取消（没走 WM_OVERLAY_DONE），下一个截图仍能沿用
        color::format_store(self.format);
        true
    }

    /// 当前格式下的色值文本（没有采样结果时给占位）。
    pub(super) fn text(&self) -> Option<String> {
        self.color.map(|c| self.format.render(c))
    }
}

impl super::Overlay {
    /// 取色器是否显示（ADR 0055 §3）：移动态 + 不在拖拽 / 文本输入 / 贴图编辑中。
    ///
    /// 拖拽期间不画：光标正在框选 / 拖手柄 / 平移选区，浮层会跟着抖且挡视线，
    /// 与 ADR 0054「框选拖拽时隐藏工具栏」同一口径。
    pub(super) fn picker_shown(&self) -> bool {
        self.color_picker
            && self.mode.tool().is_none()
            && self.drag.is_none()
            && self.text_edit.is_none()
            && !self.locked_selection
    }

    /// 可见性可能变了（切工具 / 回到移动态 / 进拖拽 / 进文本输入）：
    /// 同步浮层并重绘旧矩形。
    ///
    /// **必须在模式切换时调**：`refresh_picker` 平时只在 `WM_MOUSEMOVE` 里跑，
    /// 按 V / 数字键切工具时光标不动，没人收掉浮层，它会一直留在屏上直到下一次移动鼠标。
    /// 与 issue #254「松手必须显式重算工具栏」是同一个坑。
    pub(in crate::overlay) fn sync_picker_visibility(&mut self) {
        let old = self.picker.rect;
        if !self.picker_shown() {
            self.picker.color = None;
            self.picker.rect = None;
        } else if self.picker.rect.is_none() {
            // 回到移动态：按当前采样点重建浮层（不等下一次鼠标移动）
            self.refresh_picker(self.picker.rx, self.picker.ry);
        }
        if let Some(r) = union_rect(old, self.picker.rect) {
            self.repaint(r);
        }
    }

    /// 方向键是否该微调**采样点**（ADR 0055 §6）。
    ///
    /// 比 `picker_shown()` 多一条「**没有选区也没有选中对象**」：按方向键平移选区
    /// （ADR 0036）与移动选中对象（EDT-7）是已有语义，不能被取色抢掉。
    /// 光标旁的准心取色不依赖方向键，框选完需要逐像素对准时用鼠标就行。
    pub(super) fn picker_nudges(&self) -> bool {
        self.picker_shown() && self.selection.is_none() && self.selected.is_none()
    }

    /// 采样点微调（方向键，ADR 0055 §6）。
    ///
    /// 采样点与鼠标位置**解耦**：微调后 `rx/ry` 与准心不再相等，
    /// 这样用户可以不靠手抖去对准单个像素。
    ///
    /// 步进恒 1px（调用方传 ±1）：取色态 `Shift` 的职责只有切格式，
    /// 若这里也接 `Shift` 的 5px，按住 Shift 调完像素一松手格式就跟着跳。
    ///
    /// **不返回是否需要重绘**：调用点（方向键分支）无论移没移动都要吃掉这个按键，
    /// 返回值没人消费。内部分支自己处理重绘。
    pub(in crate::overlay) fn nudge_picker(&mut self, dx: i32, dy: i32) {
        if !self.picker_nudges() {
            return;
        }
        let (w, h) = (self.original.width() as i32, self.original.height() as i32);
        let nx = (self.picker.rx + dx).clamp(0, (w - 1).max(0));
        let ny = (self.picker.ry + dy).clamp(0, (h - 1).max(0));
        if nx == self.picker.rx && ny == self.picker.ry {
            return;
        }
        let old = self.picker.rect;
        self.picker.rx = nx;
        self.picker.ry = ny;
        self.picker.color = color::sample(&self.original, nx, ny);
        // 浮层落点跟着采样点走（`layout` 以 `rx/ry` 为锥），否则微调后框会停在原地，
        // 看起来像“按了没反应”——只有色值与放大镜内容变、位置不变。
        self.picker.rect = draw::layout(
            &self.picker,
            self.display.width() as i32,
            self.display.height() as i32,
            self.ui,
        );
        if let Some(r) = union_rect(old, self.picker.rect) {
            self.repaint(r);
        }
    }

    /// 重新采样（光标移动 / 格式切换后用）并算出浮层矩形。返回是否需要重绘。
    pub(super) fn refresh_picker(&mut self, x: i32, y: i32) -> bool {
        if !self.picker_shown() {
            // 不可见时清掉颜色，避免切回移动态时闪一下旧色值
            let had = self.picker.color.take().is_some() || self.picker.rect.take().is_some();
            return had;
        }
        let moved = self.picker.set_point(x, y);
        // 采样永远读冻结帧原图，不读上屏层（ADR 0055 §1）
        let color = color::sample(&self.original, self.picker.rx, self.picker.ry);
        let changed = self.picker.color != color;
        self.picker.color = color;
        let rect = draw::layout(
            &self.picker,
            self.display.width() as i32,
            self.display.height() as i32,
            self.ui,
        );
        let rect_changed = rect != self.picker.rect;
        self.picker.rect = rect;
        moved || changed || rect_changed
    }

    /// 取色器浮层上屏（在 `draw_floaters` 里调用）。
    ///
    /// **不做底图复位**：它已经是 `draw_region` 的最后一步，上面的 `1)` 底图复位分支
    /// （选区内回贴原图 / 无选区时 `shade_candidate` 三档亮度）已经把本次 `region`
    /// 刷成了正确亮度。自己再 `blit_region` 一次反而会把窗口吸附的半亮候选涂成全暗。
    pub(super) fn draw_picker(&mut self, region: SelRect) {
        let Some(rect) = self.picker.rect else {
            return;
        };
        if super::geometry::intersect_rect(rect, region).is_none() {
            return;
        }
        draw::render(&mut self.display, &self.picker, &self.original, self.ui, self.palette);
    }
}
