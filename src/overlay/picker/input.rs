// SPDX-License-Identifier: GPL-3.0-only
//! 取色的输入接线（issue #255 / ADR 0055）：鼠标移动采样、Shift 切格式、`C` 复制并退出。
//!
//! 按键分流只覆盖 `Mode::Move` 态（`picker_shown()` 为真），绘制态完全不受影响：
//! - `Shift` 在移动态没有别的职责（绘制约束键只在 `Draw` 态画草稿时生效），
//!   所以 issue 建议的「Shift 切格式」不会与 45° 吸附 / 正圆冲突；
//! - `C`（无修饰键）当前空闲；`Ctrl+C` 仍是「复制截图并退出」，两者因修饰键不同而共存。
//!   不进设置面板键帽表（否则键帽行从 21 项继续膨胀），与 ADR 0032 的 `Del` / `Backspace` 同取舍：
//!   绘制态按 `C` 仍是工具切换（用户可把工具键改成 C）。
//!
//! 复制后 `close()` 退出——用户明确要求「取值就退出」，因此也不弹 toast（窗口那一刻就没了）。

use super::super::Overlay;
use super::super::geometry::union_rect;
use super::draw;

impl Overlay {
    /// 鼠标移动（`WM_MOUSEMOVE`）后刷新取色浮层。
    ///
    /// 采样点 = 准心位置（画布坐标），永远读冻结帧原图（ADR 0055 §1）。
    /// 浮层旧矩形与新矩形的并集一起重绘，否则移动时光标旁会拖出一条残影。
    pub(in crate::overlay) fn on_picker_move(&mut self, x: i32, y: i32) {
        let old = self.picker.rect;
        if !self.refresh_picker(x, y) {
            return;
        }
        if let Some(r) = union_rect(old, self.picker.rect) {
            self.repaint(r);
        }
    }

    /// 切格式并重绘（`WM_KEYUP` 里 Shift 松开时调用）。
    pub(in crate::overlay) fn cycle_picker_format(&mut self) {
        let old = self.picker.rect;
        self.picker.cycle_format();
        let w = self.display.width() as i32;
        let h = self.display.height() as i32;
        // 矩形宽度按**最长格式串**量（见 `draw::measure`），所以通常不变；
        // 仍重算一次，避免将来改成按实际文本量宽时这里忘同步。
        self.picker.rect = draw::layout(&self.picker, w, h, self.ui);
        if let Some(r) = union_rect(old, self.picker.rect) {
            self.repaint(r);
        }
    }

    /// 复制当前色值到剪贴板并关闭覆盖层。没有采样结果（画布外）时什么也不做。
    pub(in crate::overlay) fn copy_picker_color(&mut self) {
        let Some(text) = self.picker.text() else {
            return;
        };
        match crate::output::copy_text_to_clipboard(&text) {
            Ok(()) => self.close(),
            // 写剪贴板失败不改任何状态：留在原画面让用户再按一次，比静默退出好
            Err(e) => crate::app::message_box(
                None,
                &crate::i18n::fill(crate::i18n::OverlayKey::OutputCopyFailed.text(), &[("e", &e)]),
                windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            ),
        }
    }
}
