// SPDX-License-Identifier: GPL-3.0-only
//! 离线 WinRT OCR 与轻量翻译模块（OCR-1）：
//! - 零额外第三方依赖、待机 0% CPU；
//! - OCR：Windows 10/11 原生 `Windows.Media.Ocr.OcrEngine`；
//! - 翻译：支持 微软翻译（免 Key，默认）/ Google 翻译（免 Key）/ 自定义 OpenAI 兼容 API。

mod engine;
mod translate;
mod window;

use serde::{Deserialize, Serialize};
use tiny_skia::Pixmap;

/// 翻译服务提供方：Google（免 Key，默认）/ MyMemory（免 Key 备用，国内直连）/ 自定义 OpenAI 兼容 API。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslateProvider {
    #[default]
    Google,
    #[serde(alias = "microsoft")]
    MyMemory,
    OpenAi,
}

impl TranslateProvider {
    pub const ALL: [TranslateProvider; 3] = [
        TranslateProvider::Google,
        TranslateProvider::MyMemory,
        TranslateProvider::OpenAi,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TranslateProvider::Google => "Google",
            TranslateProvider::MyMemory => "MyMemory",
            TranslateProvider::OpenAi => "自定义 API",
        }
    }

    pub fn next(self) -> Self {
        match self {
            TranslateProvider::Google => TranslateProvider::MyMemory,
            TranslateProvider::MyMemory => TranslateProvider::OpenAi,
            TranslateProvider::OpenAi => TranslateProvider::Google,
        }
    }
}

/// OCR 与翻译配置（持久化于 `config.toml` 的 `[ocr]` 段）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OcrConfig {
    /// 翻译引擎：微软（免 Key 默认）/ Google（免 Key）/ OpenAI 兼容 API。
    pub provider: TranslateProvider,
    /// 可选：OpenAI 兼容接口地址（如 `https://api.deepseek.com/v1/chat/completions` 或 `http://localhost:11434/v1/chat/completions`）。
    pub api_url: String,
    /// 可选：接口密钥（本地 Ollama 可留空）。
    pub api_key: String,
    /// 可选：模型名称（如 `deepseek-chat`、`gpt-4o-mini`、`qwen2.5`）。
    pub model: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            provider: TranslateProvider::Google,
            api_url: String::new(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_string(),
        }
    }
}

/// 在独立线程中打开 OCR 与翻译结果浮窗，并在后台执行 WinRT 离线识别。
pub fn open_for_pixmap(pixmap: Pixmap) {
    let cfg = crate::settings::Config::load().ocr;
    std::thread::spawn(move || {
        window::run(pixmap, cfg);
    });
}

/// 从设置面板直接打开翻译引擎与 API 配置弹窗。
pub fn open_api_config(owner: windows::Win32::Foundation::HWND, scale: f32) -> Option<OcrConfig> {
    let cur = crate::settings::Config::load().ocr;
    window::edit_api_config(owner, &cur, scale)
}
