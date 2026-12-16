// SPDX-License-Identifier: GPL-3.0-only
//! 覆盖层启动参数（SYS-2 / CAP-5 / OUT-2 / ADR 0028）：均为配置快照，
//! 打包传入覆盖层线程，避开 `new` / `run` 的长参数列表。
//! 从 `overlay::mod` 拆出，控制单文件规模；`mod.rs` 原样转出，外部引用不变。

use tiny_skia::Pixmap;

use crate::theme::Palette;

/// 覆盖层启动参数。
pub struct OverlayOpts {
    pub palette: &'static Palette,
    pub tool_keys: crate::settings::ToolKeys,
    /// 长截图键（默认 S，设置面板可改）。
    pub longshot_key: u32,
    pub studio_key: u32,
    pub ocr_key: u32,
    /// 全屏键（ADR 0040，默认 F）：光标所在显示器的整屏作为选区。
    pub fullscreen_key: u32,
    /// 上次区域键（ADR 0040，默认 R）：复用上次框选区域。
    pub last_area_key: u32,
    /// 保存（另存为对话框）键（OUT-2 / ADR 0041，默认 Ctrl+S）。
    pub save_key: u32,
    /// 保存键修饰键位标志。
    pub save_modifiers: u32,
    /// 快速保存键（OUT-2 / ADR 0041，默认 Alt+S）。
    pub quick_save_key: u32,
    /// 快速保存键修饰键位标志。
    pub quick_save_modifiers: u32,
    /// 快速保存配置（OUT-2 / ADR 0041）：模板 / 格式 / 同名策略 / 通知与剪贴板开关。
    pub quick_save: crate::settings::QuickSaveConfig,
    /// 工具栏可见性（EDT-16，issue #143）：逐元素显隐，纯视觉偏好（隐藏 ≠ 禁用）。
    pub visibility: crate::settings::ToolbarConfig,
    /// 有未保存标注时取消先确认（OUT-3 / ADR 0027，设置项，issue #120）。
    pub confirm_cancel: bool,
    /// 贴图键（默认 F3，设置面板可改；ADR 0019：可为鼠标键）。
    pub pin_key: u32,
    /// 再次截图键（默认 Shift+F1，issue #118）：截图期间按下，当前画面作新底图重新框选。
    pub recapture_key: u32,
    /// 再次截图键修饰键位标志。
    pub recapture_modifiers: u32,
    /// 双击选区空白的动作（ADR 0036）：复制或贴图。截图会话内不变，改设置后再截图生效。
    pub double_click: crate::settings::DoubleClickAction,
    /// 框选完成后自动进入图形编辑器（STUDIO-4）。
    pub auto_open_studio: bool,
    /// 截图后自动复制到剪贴板。
    pub auto_copy: bool,
    /// 窗口吸附（CAP-6 / ADR 0037，issue #62）：悬停高亮光标下的窗口矩形，单击即选中。
    pub window_snap: bool,
    /// 控件级捕捉（CAP-6 二级 / ADR 0039）：在整窗吸附上再下钻到 UIA 子控件。
    pub control_snap: bool,
    /// 屏幕吸色（issue #255 / ADR 0055，issue #281 加开关）：移动态光标旁显示取色浮层。
    pub color_picker: bool,
    /// 色块颜色（EDT-7 / EDT-19）：2 个纯色，来自配置，缺省为红 / 橙黄。
    pub colors: [[u8; 4]; crate::editor::SOLID_COUNT],
    /// 上次选中的色块下标（含渐变色块，0..SWATCH_COUNT）：下次截图沿用。
    pub color_index: usize,
    /// 当前线型（EDT-18，issue #168）：来自配置，缺省为实线。
    pub line_style: crate::editor::LineStyle,
    /// 新建徽标的形态（EDT-20）：来自配置，缺省为自动编号。
    pub badge_mark: crate::editor::BadgeMark,
    /// 取色器的色值格式（issue #255）：来自配置，缺省为 HEX，切过后记住。
    pub picker_format: crate::overlay::picker::Format,
    /// 保存偏好（OUT-2）：文件名模板、上次格式与上次目录。
    pub save: crate::settings::SavePrefs,
    /// 界面缩放（CAP-5）。
    pub ui_scale: crate::settings::UiScale,
    /// 贴图编辑模式（ADR 0028）：以贴图显示像素为底图、选区锁定为内容矩形，完成写回贴图。
    pub pin_edit: Option<PinEdit>,
}

/// 贴图编辑模式的启动参数（ADR 0028）。
pub struct PinEdit {
    /// 贴图内容在覆盖层坐标中的矩形（= 屏幕矩形 − 抓屏原点）。
    pub rect: (i32, i32, u32, u32),
    /// 贴图当前显示像素（straight RGBA，`PinWindow::export_content` 产出）。
    pub pixels: Pixmap,
    /// 目标贴图窗口句柄（跨线程传原生值；完成消息回带给主线程）。
    pub target: usize,
}
