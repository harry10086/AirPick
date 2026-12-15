// SPDX-License-Identifier: GPL-3.0-only
//! 快捷键配置（SYS-2）：每项独立虚拟键码 + 修饰键位标志。
//! 从 `settings::mod` 拆出（原文件已接近单文件规模上限）；`mod.rs` 原样转出，
//! 外部引用 `crate::settings::HotkeyConfig` 等无需改动。

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};

use crate::i18n::SettingsKey as K;

/// 未绑定语义：虚拟键码为 0 表示「该项不绑定任何键」（SYS-2）。
/// 旧配置里不存在 0 值，只在用户显式清空时出现，回退默认逻辑不受影响。
pub const UNBOUND: u32 = 0;

/// 热键配置：每键独立虚拟键码 + 修饰键位标志（0 = 无修饰键，SYS-2 需提示风险）。
/// 截图与贴图各自持有修饰键，互不影响（M3 修复历史共享缺陷）。
/// 虚拟键码 `UNBOUND`（0）表示该项被用户清空，注册层跳过、显示为「未设置」。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    /// 快捷截图热键虚拟键码（默认 F1 = 0x70）
    pub screenshot_key: u32,
    /// 快捷截图热键修饰键位标志（MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN）
    pub screenshot_modifiers: u32,
    /// 编辑器截图热键虚拟键码（默认 F2 = 0x71，框选松手直接进入图形编辑器）
    pub studio_shot_key: u32,
    /// 编辑器截图热键修饰键位标志
    pub studio_shot_modifiers: u32,
    /// 贴图热键虚拟键码（默认 F3 = 0x72）
    pub pin_key: u32,
    /// 贴图热键修饰键位标志
    pub pin_modifiers: u32,
    /// 再次截图键（默认 Shift+F1 = 0x70 + Shift，issue #118）：**只在截图覆盖层内生效**，
    /// 把当前画面（含工具栏 / 选区 / 标注）当作新底图重新框选，用于截取本软件自己的界面。
    /// 由覆盖层线程临时注册（`overlay::recapture`），覆盖层关闭即失效；`UNBOUND` = 未启用。
    pub recapture_key: u32,
    /// 再次截图键修饰键位标志
    pub recapture_modifiers: u32,
    /// 贴图边框开关热键（默认 Ctrl+F3；`UNBOUND` = 未启用）
    pub border_key: u32,
    /// 贴图边框开关热键修饰键位标志
    pub border_modifiers: u32,
    /// 长截图键虚拟键码（截图覆盖层内按下，默认 S = 0x53；无修饰键，与工具切换键同组；
    /// `UNBOUND` = 未启用）
    pub longshot_key: u32,
    /// 打开图形编辑器键（覆盖层内按下，默认 E = 0x45；`UNBOUND` = 未启用）。
    pub studio_key: u32,
    /// 离线 OCR 文字识别键（覆盖层内按下，默认 O = 0x4F；`UNBOUND` = 未启用）。
    pub ocr_key: u32,
    /// 屏幕白板全局热键（默认 F4 = 0x73；`UNBOUND` = 未启用）。
    pub whiteboard_key: u32,
    /// 屏幕白板全局热键修饰键位标志。
    pub whiteboard_modifiers: u32,
    /// 保存（另存为对话框）键（OUT-2 / ADR 0041，默认 Ctrl+S）：覆盖层内按下，弹原生另存为对话框。
    /// 此前硬编码在 `overlay::wndproc`，0.13 起与其它键一同可配。
    pub save_key: u32,
    /// 保存键修饰键位标志（默认 `MOD_CTRL_BIT`）。
    pub save_modifiers: u32,
    /// 快速保存键（OUT-2 / ADR 0041，默认 Alt+S）：按模板路径直接落盘，不弹对话框。
    pub quick_save_key: u32,
    /// 快速保存键修饰键位标志（默认 `MOD_ALT_BIT`）。
    pub quick_save_modifiers: u32,
    /// 全屏键（覆盖层内按下，默认 F = 0x46；无修饰键，ADR 0040）：把光标所在显示器的
    /// 整屏（含任务栏）作为选区，且只在当前没有选区时生效；`UNBOUND` = 未启用。
    pub fullscreen_key: u32,
    /// 上次区域键（覆盖层内按下，默认 R = 0x52；无修饰键，ADR 0040）：复用本次运行里
    /// 上次框选 / 窗口吸附确定的区域，同样只在没有选区时生效；`UNBOUND` = 未启用。
    pub last_area_key: u32,
    /// 遗留字段（旧版本两键共享修饰键，TOML 键名仍为 `modifiers`）：仅加载迁移用，不再写入。
    #[serde(default, skip_serializing, rename = "modifiers")]
    pub legacy_modifiers: u32,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            screenshot_key: 0x70,
            screenshot_modifiers: 0,
            studio_shot_key: 0x71, // F2
            studio_shot_modifiers: 0,
            pin_key: 0x72,
            pin_modifiers: 0,
            recapture_key: 0x70,         // Shift+F1
            recapture_modifiers: 1 << 2, // Shift
            border_key: 0x72,            // Ctrl+F3
            border_modifiers: 2,         // MOD_CONTROL
            longshot_key: 0x53,          // S
            studio_key: 0x45,            // E
            ocr_key: 0x4F,               // O
            whiteboard_key: 0x73,        // F4
            whiteboard_modifiers: 0,
            save_key: 0x53,          // Ctrl+S
            save_modifiers: 2,       // MOD_CONTROL
            quick_save_key: 0x53,    // Alt+S
            quick_save_modifiers: 1, // MOD_ALT
            fullscreen_key: 0x46,    // F
            last_area_key: 0x52,     // R
            legacy_modifiers: 0,
        }
    }
}

/// 工具切换键（M3）：覆盖层内按数字键切换标注工具，每工具一个虚拟键码；
/// `UNBOUND`（0）= 该项不绑定（SYS-2）。
type ToolKey = u32;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolKeys {
    pub rect: ToolKey,
    pub arrow: ToolKey,
    pub text: ToolKey,
    pub blur: ToolKey,
    pub highlight: ToolKey,
    pub glow: ToolKey,
    /// EDT-12 序号标记。
    pub number: ToolKey,
    /// EDT-13 直线。
    pub line: ToolKey,
    /// EDT-14 椭圆。
    pub ellipse: ToolKey,
    /// EDT-15 手绘自由笔画。
    pub freehand: ToolKey,
    /// ADR 0036 移动选区（框选完成后的缺省态）：按下即回指针模式。
    pub move_key: ToolKey,
    /// EDT-23 水印：数字键 1-0 已被用到，用字母 W（与其他工具键一样可改、参与冲突检测）。
    pub watermark: ToolKey,
}

/// 修饰键位掩码（与 `HotkeyConfig` 的 `*_modifiers` 一致）。
pub const MOD_ALT_BIT: u32 = 1 << 0;
pub const MOD_CTRL_BIT: u32 = 1 << 1;
pub const MOD_SHIFT_BIT: u32 = 1 << 2;
pub const MOD_WIN_BIT: u32 = 1 << 3;

/// 虚拟键 → 显示名（如 F1、Ctrl+C）。未绑定（0）显示为「未设置」。
/// 定义放在配置模块与键码同源：设置面板键帽与截图控件悬浮提示（EDT-10）都要用，
/// 不该让覆盖层反向依赖设置面板的内部布局模块。
pub fn key_name(vk: u32, mods: u32) -> String {
    if vk == UNBOUND {
        return K::KeyUnbound.text().into();
    }
    let mut s = String::new();
    if mods & MOD_CTRL_BIT != 0 {
        s += "Ctrl+";
    }
    if mods & MOD_ALT_BIT != 0 {
        s += "Alt+";
    }
    if mods & MOD_SHIFT_BIT != 0 {
        s += "Shift+";
    }
    if mods & MOD_WIN_BIT != 0 {
        s += "Win+";
    }
    s += &vk_name(vk);
    s
}

/// 虚拟键 → 键名。
pub fn vk_name(vk: u32) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x2E => "Del".into(),
        0x08 => "Backspace".into(),
        0x14 => "CapsLock".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x2D => "Insert".into(),
        0x90 => "NumLock".into(),
        0x91 => "ScrollLock".into(),
        // 少数紧凑键盘把 PrtScn 位置上报为 VK_PAUSE（#67）
        0x13 => "Pause".into(),
        // 鼠标键（ADR 0019）：沿用 winuser.h 的 VK_MBUTTON / VK_XBUTTON* 编号
        0x04 => K::KeyMouseMiddle.text().into(),
        0x05 => K::KeyMouseSide1.text().into(),
        0x06 => K::KeyMouseSide2.text().into(),
        // PrintScreen：无对应字符，直接给键名（#67）
        0x2C => "PrtScn".into(),
        0x27 => "→".into(),
        0x25 => "←".into(),
        0x26 => "↑".into(),
        0x28 => "↓".into(),
        // 常规字符键：MapVirtualKeyW 取键名（组合键 Shift+ 时字符可能大写/符号）
        _ => {
            let ch = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0xFFFF;
            if ch != 0 && (ch as u8).is_ascii_graphic() {
                (ch as u8 as char).to_uppercase().to_string()
            } else {
                crate::i18n::fill(K::KeyUnknown.text(), &[("vk", &format!("{vk:#x}"))])
            }
        }
    }
}

impl Default for ToolKeys {
    fn default() -> Self {
        Self {
            rect: 0x31,      // 1
            arrow: 0x32,     // 2
            text: 0x33,      // 3
            blur: 0x34,      // 4
            highlight: 0x35, // 5
            glow: 0x36,      // 6
            number: 0x37,    // 7
            line: 0x38,      // 8
            ellipse: 0x39,   // 9
            freehand: 0x30,  // 0
            move_key: 0x56,  // V
            watermark: 0x57, // W
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 新增的三个工具默认键延续 1-7 数字序列：8（直线）/ 9（椭圆）/ 0（手绘）。
    #[test]
    fn new_tool_keys_default_to_8_9_0() {
        let k = ToolKeys::default();
        assert_eq!(k.line, 0x38, "直线默认键应为 8");
        assert_eq!(k.ellipse, 0x39, "椭圆默认键应为 9");
        assert_eq!(k.freehand, 0x30, "手绘默认键应为 0");
        // 与已有工具键互不重复
        let all = [
            k.rect,
            k.arrow,
            k.text,
            k.blur,
            k.highlight,
            k.glow,
            k.number,
            k.line,
            k.ellipse,
            k.freehand,
            k.move_key,
        ];
        let mut uniq = all.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), all.len(), "工具键默认值不应重复：{all:?}");
    }

    /// ADR 0036：移动键默认 V，且不与其他工具键 / 长截图键（S）撞车。
    #[test]
    fn move_key_defaults_to_v() {
        let k = ToolKeys::default();
        assert_eq!(k.move_key, 0x56, "移动键默认应为 V");
        assert_ne!(
            k.move_key,
            HotkeyConfig::default().longshot_key,
            "不应与长截图键（S）重复"
        );
    }

    /// 快速选区键（ADR 0040）：默认 F / R，与长截图键、工具键互不重复。
    /// 撞车会让「按 F 画全屏」变成「剪成自由笔画」，只能靠单测守。
    #[test]
    fn quick_select_keys_default_to_f_and_r() {
        let h = HotkeyConfig::default();
        let k = ToolKeys::default();
        assert_eq!(h.fullscreen_key, 0x46, "全屏键默认应为 F");
        assert_eq!(h.last_area_key, 0x52, "上次区域键默认应为 R");
        let others = [
            h.longshot_key,
            k.move_key,
            k.rect,
            k.arrow,
            k.text,
            k.blur,
            k.highlight,
            k.glow,
            k.number,
            k.line,
            k.ellipse,
            k.freehand,
        ];
        for vk in [h.fullscreen_key, h.last_area_key] {
            assert!(!others.contains(&vk), "快速选区键 {vk:#x} 与其它按键重复：{others:?}");
        }
        assert_ne!(h.fullscreen_key, h.last_area_key, "两个快速选区键不应相同");
    }

    /// 保存 / 快速保存（ADR 0041）：同一虚拟键 S、靠修饰键区分（Ctrl / Alt），
    /// 与无修饰的「长截图 S」互不冲突（三者分属不同消息路径与不同判定）。
    #[test]
    fn save_keys_share_vk_s_but_differ_by_modifiers() {
        let h = HotkeyConfig::default();
        assert_eq!((h.save_key, h.save_modifiers), (0x53, MOD_CTRL_BIT), "保存默认 Ctrl+S");
        assert_eq!(
            (h.quick_save_key, h.quick_save_modifiers),
            (0x53, MOD_ALT_BIT),
            "快速保存默认 Alt+S"
        );
        assert_ne!(h.save_modifiers, h.quick_save_modifiers, "两个键不能是同一组合");
        assert_eq!(key_name(h.save_key, h.save_modifiers), "Ctrl+S");
        assert_eq!(key_name(h.quick_save_key, h.quick_save_modifiers), "Alt+S");
        assert_eq!(h.longshot_key, 0x53, "长截图键仍是无修饰的 S");
    }
}
