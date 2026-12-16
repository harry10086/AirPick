// SPDX-License-Identifier: GPL-3.0-only
//! 配置（SYS-5）：`%APPDATA%\airsnip\config.toml`，缺失或损坏时回退默认值。

pub mod hotkey;
pub mod panel;
pub mod quick_save;
pub mod toolbar;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::i18n::{LangPref, SettingsKey as K};

pub use hotkey::{HotkeyConfig, ToolKeys, UNBOUND};
pub use quick_save::{ExistingFile, QuickSaveConfig, SaveFormat};
pub use toolbar::{GroupState, ToolbarConfig, ToolbarGroup, ToolbarSlot};

/// 双击选区空白的动作（ADR 0036，设置面板「通用」页）。
/// 默认复制（= 加这个开关之前的行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DoubleClickAction {
    /// 复制选区并关闭覆盖层（`DoubleClickAction::default()`）。
    #[default]
    #[serde(rename = "copy")]
    Copy,
    /// 把选区贴到屏幕（与贴图键 `F3` 同一条路径）。
    #[serde(rename = "pin")]
    Pin,
    /// 送入独立图形编辑器（STUDIO-2，与 `E` 键同一条路径）。
    #[serde(rename = "studio")]
    Studio,
}

/// 主题设置：跟随系统 / 浅色 / 深色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeSetting {
    #[default]
    #[serde(rename = "follow")]
    Follow,
    #[serde(rename = "light")]
    Light,
    #[serde(rename = "dark")]
    Dark,
}

/// 贴图初始位置（M2b）：编辑器内贴选区（PIN-1）时显示在截图原位置或屏幕中央；
/// 剪贴板贴图（PIN-2）无「原位置」，始终居中。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PinPosition {
    /// 在截图选区原位置显示（默认）。
    #[default]
    #[serde(rename = "original")]
    Original,
    /// 在虚拟屏中央显示。
    #[serde(rename = "center")]
    Center,
}

/// 保存文件名模板（OUT-2）：保存对话框预填的文件名，可在设置面板选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NameStyle {
    /// `airsnip-20241231-235959`（日期 + 时间，默认）。
    #[default]
    #[serde(rename = "datetime")]
    DateTime,
    /// `1735689599123`（Unix 毫秒时间戳）。
    #[serde(rename = "timestamp")]
    Timestamp,
    /// `airsnip-20241231`（仅日期）。
    #[serde(rename = "date")]
    Date,
}

impl NameStyle {
    /// **已退役**（ADR 0041 起快速保存的名字由 `[quick_save] name` 模板决定）——无调用点，
    /// 仅保留作迁移追溯。三条文案刻意不迁入语言表（不会显示给任何用户），
    /// 行尾 `i18n:keep` 就是给 `scripts/check-i18n.ps1` 看的。
    pub fn title(self) -> &'static str {
        match self {
            NameStyle::DateTime => "日期 + 时间",          // i18n:keep
            NameStyle::Timestamp => "时间戳（Unix 毫秒）", // i18n:keep
            NameStyle::Date => "仅日期",                   // i18n:keep
        }
    }
}

/// 覆盖层界面缩放（CAP-5）：自动 / 固定百分比。
/// 只影响截图工具栏、手柄、尺寸提示与光标，不影响标注内容（线宽、字号）与导出结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UiScale {
    /// 按显示器 DPI 与物理分辨率自动（默认）。
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "100")]
    P100,
    #[serde(rename = "125")]
    P125,
    #[serde(rename = "150")]
    P150,
    #[serde(rename = "175")]
    P175,
    #[serde(rename = "200")]
    P200,
}

impl UiScale {
    pub const ALL: [UiScale; 6] = [
        UiScale::Auto,
        UiScale::P100,
        UiScale::P125,
        UiScale::P150,
        UiScale::P175,
        UiScale::P200,
    ];

    /// 设置面板行标签。
    pub fn title(self) -> &'static str {
        match self {
            UiScale::Auto => K::ScaleAuto.text(),
            UiScale::P100 => K::Scale100.text(),
            UiScale::P125 => K::Scale125.text(),
            UiScale::P150 => K::Scale150.text(),
            UiScale::P175 => K::Scale175.text(),
            UiScale::P200 => K::Scale200.text(),
        }
    }

    /// 纯倍率文字（不带「界面缩放·」前缀）。诊断文本用它：
    /// 那是另一条文案链，不该从面板标签里 `trim_start_matches` 抠值（一改语言就失效）。
    pub fn value_label(self) -> String {
        match self.factor() {
            Some(f) => format!("{}%", (f * 100.0) as i32),
            None => K::ScaleAutoValue.text().to_string(),
        }
    }

    /// 固定倍率；`Auto` 返回 None（由 `Ui::resolve` 按显示器算）。
    pub fn factor(self) -> Option<f32> {
        match self {
            UiScale::Auto => None,
            UiScale::P100 => Some(1.0),
            UiScale::P125 => Some(1.25),
            UiScale::P150 => Some(1.5),
            UiScale::P175 => Some(1.75),
            UiScale::P200 => Some(2.0),
        }
    }
}

/// 保存相关运行时偏好（OUT-2）：文件名模板 + 上次格式 + 上次目录。
/// 截图开始时从配置快照后传入覆盖层线程（`HWND` 不可跨线程，值可以）。
#[derive(Debug, Clone, Default)]
pub struct SavePrefs {
    /// 保存文件名模板。
    pub name_style: NameStyle,
    /// 快速保存的文件名模板（OUT-2 / ADR 0041）：另存为对话框的文件名预填也从它取。
    pub name_template: Option<String>,
    /// 上次保存的格式扩展名（下次对话框默认选中该格式）。
    pub last_ext: Option<String>,
    /// 上次保存的目录（下次对话框初始位置；目录已不存在时回退默认目录）。
    pub last_dir: Option<String>,
}

/// 默认纯色块（红 / 橙黄）。
fn default_swatches() -> [[u8; 4]; crate::editor::SOLID_COUNT] {
    crate::editor::DEFAULT_COLORS
}

/// 兼容旧配置：旧格式是 5 个纯色，新格式是 2 个（EDT-19）。
fn de_swatches<'de, D>(d: D) -> Result<[[u8; 4]; crate::editor::SOLID_COUNT], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Vec<[u8; 4]> = Vec::deserialize(d)?;
    Ok(migrate_swatches(raw))
}

/// 纯色块迁移：旧 5 项（白 / 红 / 橙 / 绿 / 蓝）取第 2、3 项（红 / 橙黄），
/// 新格式原样取两项；样本不足时用默认值。
fn migrate_swatches(raw: Vec<[u8; 4]>) -> [[u8; 4]; crate::editor::SOLID_COUNT] {
    match raw.len() {
        2 => [raw[0], raw[1]],
        n if n >= 3 => [raw[1], raw[2]],
        _ => crate::editor::DEFAULT_COLORS,
    }
}

/// 根配置。所有字段带默认值，旧配置文件缺字段时自动补齐。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 界面语言（I18N-1，issue #151 / ADR 0047）：跟随系统 / 简体 / 繁體 / English / 日本語。
    /// **容错反序列化**（`LangPref`）：旧配置的 `zh-CN` 与未来未知值都不能让整份配置回退默认。
    pub language: LangPref,
    pub theme: ThemeSetting,
    pub hotkey: HotkeyConfig,
    /// 覆盖层工具切换键（M3）。
    pub tool_keys: ToolKeys,
    /// 是否已提示过无修饰键热键风险（避免每次启动弹窗）。
    pub hotkey_warned: bool,
    /// 贴图初始位置（M2b）。
    pub pin_position: PinPosition,
    /// 双击选区空白的动作（ADR 0036，默认复制）。
    pub double_click_action: DoubleClickAction,
    /// 框选完成后自动进入图形编辑器（STUDIO-4，类似 PicPick 工作流，默认关）。
    #[serde(default)]
    pub auto_open_studio: bool,
    /// 自动进入图形编辑器时是否最小化到任务栏（STUDIO-12，默认关）。
    #[serde(default)]
    pub auto_open_studio_minimized: bool,
    /// 离线 OCR 与翻译配置（OCR-1：留空走免 Key 默认接口，填写后走 OpenAI 兼容 API）。
    #[serde(default)]
    pub ocr: crate::ocr::OcrConfig,
    /// 窗口吸附（CAP-6，ADR 0037，默认开）：悬停高亮光标下的窗口矩形，单击即选中（issue #62）。
    /// 关掉后行为与未实现本项时完全一致。
    pub window_snap: bool,
    /// 控件级捕捉（CAP-6 二级，ADR 0039，默认开）：在整窗吸附上再下钻到 UIA 子控件，滚轮上下爬层级。
    /// UIA 不可用 / 目标无响应的窗口会自动降级到整窗，不报错也不卡。
    pub control_snap: bool,
    /// 贴图 1px 蓝色边框（M2b，默认开）。
    pub pin_border: bool,
    /// 覆盖层界面缩放（CAP-5，默认自动）：4K@100% 这类高密度屏需要手动放大。
    pub ui_scale: UiScale,
    /// 工具栏 2 个纯色块的颜色（EDT-7 / EDT-19）：双击色块取色改写，缺省为红 / 橙黄。
    /// 第 3 格是渐变色块，不存颜色（`Gradient` 不写配置，详见 ADR 0043）。
    /// 旧配置存的是 5 个纯色：`migrate_swatches` 取第 2、3 项迁移。
    #[serde(default = "default_swatches", deserialize_with = "de_swatches")]
    pub swatch_colors: [[u8; 4]; crate::editor::SOLID_COUNT],
    /// 上次选中的色块下标（0..`SWATCH_COUNT`，含渐变色块）：下次截图沿用。
    pub color_index: usize,
    /// 当前线型（EDT-18，issue #168）：跨截图记忆，缺省为实线。
    pub line_style: crate::editor::LineStyle,
    /// 新建徽标的形态（EDT-20，issue #186）：跨截图记忆，缺省为自动编号。
    #[serde(default)]
    pub badge_mark: crate::editor::BadgeMark,
    /// 截屏后自动复制到剪贴板（含自动进入编辑器 / 贴图等场景）。
    #[serde(default)]
    pub auto_copy_on_capture: bool,
    /// 截图包含鼠标光标（默认关）。
    #[serde(default)]
    pub capture_cursor: bool,
    /// 屏幕吸色与放大镜（issue #255 / ADR 0055，默认开）。
    pub color_picker: bool,
    /// 取色器的色值格式（issue #255）：跨截图记忆，缺省为 HEX。
    #[serde(default)]
    pub picker_format: crate::overlay::picker::Format,
    /// 有未保存标注时取消截图先弹确认框（OUT-3 / ADR 0027，默认开）；关闭后直接退出（issue #120）。
    pub confirm_cancel: bool,
    /// 工具栏可见性（EDT-16，issue #143）：纯视觉偏好，只存隐藏集合、默认全可见。
    pub toolbar: ToolbarConfig,
    /// 保存文件名模板（OUT-2）。**0.13 起只为老配置迁移服务**（`quick_save.template` 的
    /// 缺省来源）；另存为对话框的文件名预填也仍按它的等价模板取值。
    pub name_style: NameStyle,
    /// 快速保存（OUT-2 / ADR 0041）：路径模板、格式、同名策略与通知 / 剪贴板开关。
    pub quick_save: QuickSaveConfig,
    /// 上次保存用的格式扩展名（OUT-2，运行时记忆）：保存对话框下次默认选中该格式。
    pub last_save_ext: Option<String>,
    /// 上次保存的目录（OUT-2，运行时记忆）：保存对话框下次的初始位置。
    pub last_save_dir: Option<String>,
    /// 长截图拼接高度上限（像素，LNG-7，默认 30000）。
    pub longshot_max_height: u32,
    /// 启动后自动检查更新（SYS-7，默认开）。关闭后只能从关于页手动检查。
    pub auto_check_update: bool,
    /// 用户选择「跳过此版本」的版本号（SYS-7）。
    pub skipped_version: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: LangPref::Auto,
            theme: ThemeSetting::Follow,
            hotkey: HotkeyConfig::default(),
            tool_keys: ToolKeys::default(),
            hotkey_warned: false,
            pin_position: PinPosition::Original,
            double_click_action: DoubleClickAction::Copy,
            auto_open_studio: false,
            auto_open_studio_minimized: false,
            auto_copy_on_capture: false,
            capture_cursor: false,
            ocr: crate::ocr::OcrConfig::default(),
            window_snap: true,
            control_snap: true,
            color_picker: true,
            picker_format: crate::overlay::picker::Format::Hex,
            pin_border: true,
            ui_scale: UiScale::Auto,
            swatch_colors: crate::editor::DEFAULT_COLORS,
            color_index: 0,
            line_style: crate::editor::LineStyle::Solid,
            badge_mark: crate::editor::BadgeMark::Num,
            confirm_cancel: true,
            toolbar: ToolbarConfig::default(),
            name_style: NameStyle::DateTime,
            quick_save: QuickSaveConfig::default(),
            last_save_ext: None,
            last_save_dir: None,
            longshot_max_height: 30000,
            auto_check_update: true,
            skipped_version: None,
        }
    }
}

impl Config {
    /// 配置目录：`%APPDATA%\airsnip`。
    pub fn config_dir() -> PathBuf {
        let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(appdata).join("airsnip")
    }

    /// 配置文件路径。
    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    /// 加载配置：文件缺失或解析失败时回退默认值（SYS-5）。
    pub fn load() -> Self {
        let mut cfg: Config = match std::fs::read_to_string(Self::config_path()) {
            Ok(text) => toml::from_str(&text).unwrap_or_default(),
            Err(_) => Config::default(),
        };
        // 迁移：旧版共享 modifiers（同时作用于两键）→ 拆分到各键
        let h = &mut cfg.hotkey;
        if h.legacy_modifiers != 0 && h.screenshot_modifiers == 0 && h.pin_modifiers == 0 {
            h.screenshot_modifiers = h.legacy_modifiers;
            h.pin_modifiers = h.legacy_modifiers;
        }
        // 迁移：0.13 开发期的整条路径模板 → 目录 + 文件名（ADR 0041）
        cfg.quick_save.migrate();
        // 迁移（EDT-19）：颜色组缩到 2 纯色 + 1 渐变，清掉指向旧色块的隐藏键
        cfg.toolbar.migrate_swatch_keys();
        cfg
    }

    /// 保存配置：自动创建目录，写入失败静默忽略。
    pub fn save(&self) {
        let text = toml::to_string_pretty(self).unwrap_or_default();
        let _ = std::fs::create_dir_all(Self::config_dir());
        let _ = std::fs::write(Self::config_path(), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本批次最重要的一条回归：旧配置里的 `language = "zh-CN"` 与新版本写入的未知语言
    /// **都不能让 `toml::from_str` 失败**——一旦失败，`Config::load` 的 `unwrap_or_default()`
    /// 会把用户的热键 / 保存路径 / 工具栏隐藏项一起重置回默认值。
    #[test]
    fn legacy_language_does_not_reset_other_settings() {
        for raw in ["zh-CN", "zh-TW", "ko", ""] {
            let text = format!("language = \"{raw}\"\nauto_check_update = false\nlongshot_max_height = 12345\n");
            let cfg: Config = toml::from_str(&text).expect("旧 / 未知语言值不应解析失败");
            assert!(!cfg.auto_check_update, "{raw}：其它字段不应被语言字段拖累重置");
            assert_eq!(cfg.longshot_max_height, 12345, "{raw}");
        }
        // 旧写法落到简体中文（而不是「跟随系统」：当时的界面就是中文）
        let cfg: Config = toml::from_str("language = \"zh-CN\"").unwrap();
        assert_eq!(cfg.language, LangPref::ZhHans);
    }

    /// 缺字段时语言默认「跟随系统」。
    #[test]
    fn missing_language_defaults_to_auto() {
        let cfg: Config = toml::from_str("theme = \"dark\"").unwrap();
        assert_eq!(cfg.language, LangPref::Auto);
    }

    /// 旧配置（共享 modifiers）能正确迁移到各键独立修饰键。
    #[test]
    fn legacy_shared_modifiers_migrate() {
        let old = "[hotkey]\nscreenshot_key = 0x70\npin_key = 0x72\nmodifiers = 1\n";
        let cfg: Config = toml::from_str(old).unwrap();
        let (mut h, _) = (cfg.hotkey.clone(), ());
        assert_eq!(h.legacy_modifiers, 1, "旧 modifiers 应读入遗留字段");
        assert_eq!(h.screenshot_modifiers, 0);
        // 模拟 load() 的迁移逻辑
        if h.legacy_modifiers != 0 && h.screenshot_modifiers == 0 && h.pin_modifiers == 0 {
            h.screenshot_modifiers = h.legacy_modifiers;
            h.pin_modifiers = h.legacy_modifiers;
        }
        assert_eq!(h.screenshot_modifiers, 1);
        assert_eq!(h.pin_modifiers, 1);
    }

    /// 新格式各键独立修饰键，互不干扰。
    #[test]
    fn per_key_modifiers_roundtrip() {
        let cfg = Config {
            hotkey: HotkeyConfig {
                screenshot_key: 0x41,
                screenshot_modifiers: 1, // Alt
                pin_key: 0x72,
                pin_modifiers: 4, // Shift
                ..Default::default()
            },
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.hotkey.screenshot_modifiers, 1);
        assert_eq!(back.hotkey.pin_modifiers, 4);
        assert!(!text.contains("legacy_modifiers"), "遗留字段不应写入配置：{text}");
    }

    /// 再次截图键（issue #118）：默认 Shift+F1；旧配置缺字段时回退默认值，新值能往返。
    #[test]
    fn recapture_key_defaults_and_roundtrip() {
        let d = HotkeyConfig::default();
        assert_eq!(d.recapture_key, 0x70, "默认再次截图键应为 F1");
        assert_eq!(d.recapture_modifiers, 1 << 2, "默认应带 Shift（= Shift+F1）");
        assert_ne!(
            (d.screenshot_key, d.screenshot_modifiers),
            (d.recapture_key, d.recapture_modifiers),
            "默认值不应与截图热键撞成同一个组合"
        );

        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.hotkey.recapture_modifiers, 1 << 2, "旧配置应回退默认修饰键");

        let cfg = Config {
            hotkey: HotkeyConfig {
                recapture_key: 0x71, // F2
                recapture_modifiers: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!((back.hotkey.recapture_key, back.hotkey.recapture_modifiers), (0x71, 0));
    }

    /// 命名模板（OUT-2）：旧配置缺字段时回退默认值，新值能往返。
    #[test]
    fn name_style_roundtrip_and_defaults() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.name_style, NameStyle::DateTime, "旧配置应回退默认命名模板");
        assert_eq!(old.last_save_ext, None, "旧配置无上次格式记录");

        let cfg = Config {
            name_style: NameStyle::Date,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.name_style, NameStyle::Date);
        assert_eq!(back.name_style.title(), "仅日期");
    }

    /// 长截图键（M5）：默认 S；旧配置缺字段时回退默认值，新值能往返。
    #[test]
    fn longshot_key_defaults_and_roundtrip() {
        assert_eq!(HotkeyConfig::default().longshot_key, 0x53, "默认长截图键应为 S");
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.hotkey.longshot_key, 0x53, "旧配置应回退默认长截图键");

        let cfg = Config {
            hotkey: HotkeyConfig {
                longshot_key: 0x4C, // L
                ..Default::default()
            },
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.hotkey.longshot_key, 0x4C);
    }

    /// 快速选区键（ADR 0040）：旧配置缺字段时回退 F / R，新值能往返。
    #[test]
    fn quick_select_keys_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.hotkey.fullscreen_key, 0x46, "旧配置应回退全屏键 F");
        assert_eq!(old.hotkey.last_area_key, 0x52, "旧配置应回退上次区域键 R");

        let cfg = Config {
            hotkey: HotkeyConfig {
                fullscreen_key: 0x47, // G
                last_area_key: crate::settings::UNBOUND,
                ..Default::default()
            },
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.hotkey.fullscreen_key, 0x47);
        assert_eq!(
            back.hotkey.last_area_key,
            crate::settings::UNBOUND,
            "清空后应保持未绑定"
        );
    }

    /// 上次保存目录（OUT-2）：旧配置缺字段回退 None，新值能往返。
    #[test]
    fn last_save_dir_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.last_save_dir, None, "旧配置应无上次保存目录");

        let cfg = Config {
            last_save_dir: Some(r"D:\shots".to_string()),
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.last_save_dir.as_deref(), Some(r"D:\shots"));
    }

    /// 界面缩放（CAP-5）：旧配置回退自动，固定倍率能往返。
    #[test]
    fn ui_scale_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.ui_scale, UiScale::Auto, "旧配置应回退自动缩放");
        assert_eq!(UiScale::Auto.factor(), None, "自动模式不固定倍率");
        assert_eq!(UiScale::P150.factor(), Some(1.5));

        let cfg = Config {
            ui_scale: UiScale::P175,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.ui_scale, UiScale::P175);
        // 每个选项都有标签与（Auto 之外的）倍率
        for m in UiScale::ALL {
            assert!(!m.title().is_empty());
            if m != UiScale::Auto {
                assert!(m.factor().is_some(), "{m:?} 应有固定倍率");
            }
        }
    }

    /// 连按两次退出（OUT-3，issue #120）：旧配置缺字段回退开启（保持 ADR 0027 行为），关闭能往返。
    #[test]
    fn confirm_cancel_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert!(old.confirm_cancel, "旧配置应默认开启取消确认");

        let cfg = Config {
            confirm_cancel: false,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert!(!back.confirm_cancel);
    }

    /// 双击选区空白的动作（ADR 0036）：旧配置回退为复制；新值用稳定短值写入并可往返。
    #[test]
    fn double_click_action_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(
            old.double_click_action,
            DoubleClickAction::Copy,
            "旧配置应回退为双击复制"
        );

        let cfg = Config {
            double_click_action: DoubleClickAction::Pin,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            text.contains("double_click_action = \"pin\""),
            "配置里应写稳定短值：{text}"
        );
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.double_click_action, DoubleClickAction::Pin);
    }

    /// 窗口吸附（CAP-6 / ADR 0037，issue #62）：旧配置回退开启，关闭能往返。
    #[test]
    fn window_snap_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert!(old.window_snap, "旧配置应默认开启窗口吸附");

        let cfg = Config {
            window_snap: false,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert!(!back.window_snap);
    }

    /// 控件级捕捉（CAP-6 二级 / ADR 0039）：旧配置回退开启，关闭能往返。
    #[test]
    fn control_snap_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert!(old.control_snap, "旧配置应默认开启控件级捕捉");

        let cfg = Config {
            control_snap: false,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert!(!back.control_snap);
    }

    /// 色块颜色（EDT-7 / EDT-19）：默认红 / 橙黄；旧 5 项迁移到 2 项，新值能往返。
    #[test]
    fn swatch_colors_defaults_and_roundtrip() {
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.swatch_colors, crate::editor::DEFAULT_COLORS, "旧配置应回退预设色");

        // 旧格式（5 个纯色：白 / 红 / 橙 / 绿 / 蓝）→ 取红、橙黄
        let legacy: Config = toml::from_str(
            "swatch_colors = [[255,255,255,255],[229,57,53,255],[251,140,0,255],[67,160,71,255],[30,136,229,255]]\n",
        )
        .unwrap();
        assert_eq!(legacy.swatch_colors[0], [229, 57, 53, 255], "迁移应保留红");
        assert_eq!(legacy.swatch_colors[1], [251, 140, 0, 255], "迁移应保留橙黄");

        let mut colors = crate::editor::DEFAULT_COLORS;
        colors[1] = [142, 36, 170, 255];
        let cfg = Config {
            swatch_colors: colors,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.swatch_colors, colors);
    }

    /// 上次选中的色块（EDT-19）：默认 0（红）；旧配置缺字段回退 0；新值能往返。
    #[test]
    fn color_index_defaults_and_roundtrip() {
        assert_eq!(Config::default().color_index, 0);
        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.color_index, 0, "旧配置应回退第一个色块");

        let cfg = Config {
            color_index: crate::editor::GRADIENT_SWATCH,
            ..Default::default()
        };
        let back: Config = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.color_index, crate::editor::GRADIENT_SWATCH);
    }

    /// 线型（EDT-18）：默认实线；旧配置（缺字段）回退实线；新值能往返。
    #[test]
    fn line_style_defaults_and_roundtrip() {
        assert_eq!(Config::default().line_style, crate::editor::LineStyle::Solid);

        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.line_style, crate::editor::LineStyle::Solid, "旧配置应回退实线");

        let cfg = Config {
            line_style: crate::editor::LineStyle::DashDot,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.line_style, crate::editor::LineStyle::DashDot);
        // 配置值是稳定的小写串（改名等于改配置格式，ADR 0042）
        assert!(text.contains("line_style = \"dash_dot\""), "{text}");
    }

    /// 徽标形态（EDT-20）：默认自动编号；旧配置（缺字段）回退编号；新值能往返。
    #[test]
    fn badge_mark_defaults_and_roundtrip() {
        assert_eq!(Config::default().badge_mark, crate::editor::BadgeMark::Num);

        let old: Config = toml::from_str("[hotkey]\nscreenshot_key = 0x70\n").unwrap();
        assert_eq!(old.badge_mark, crate::editor::BadgeMark::Num, "旧配置应回退自动编号");

        let cfg = Config {
            badge_mark: crate::editor::BadgeMark::Cross,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.badge_mark, crate::editor::BadgeMark::Cross);
        assert!(text.contains("badge_mark = \"cross\""), "{text}");
    }
}
