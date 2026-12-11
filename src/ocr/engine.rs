// SPDX-License-Identifier: GPL-3.0-only
//! Windows 原生离线 OCR 引擎（`Windows.Media.Ocr.OcrEngine`）。
//! 直接把 `tiny_skia::Pixmap`（预乘 RGBA）转换为 BGRA8 `SoftwareBitmap` 识别，零磁盘 I/O。

use tiny_skia::{BlendMode, Color, FilterQuality, Pixmap, PixmapPaint, Transform};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

/// 对 `pixmap` 执行离线 OCR，返回整理后的多行文本。
pub fn recognize(pixmap: &Pixmap) -> Result<String, String> {
    if pixmap.width() == 0 || pixmap.height() == 0 {
        return Err("图像尺寸为空".into());
    }
    let prepared = prepare_for_ocr(pixmap);
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let need_uninit = hr.is_ok();
    let res = recognize_inner(&prepared, prepared.width() as i32, prepared.height() as i32);
    if need_uninit {
        unsafe { CoUninitialize() };
    }
    res
}

/// WinRT OCR 预处理：窄条/小图自动 2×–3× 放大，并按底色外扩 24px 留白静区，
/// 彻底解决单行文字、小按钮、窄选区贴边时引擎返回空结果的问题。
pub fn prepare_for_ocr(src: &Pixmap) -> Pixmap {
    let (sw, sh) = (src.width(), src.height());
    let scale: u32 = if sw.min(sh) < 48 {
        3
    } else if sw < 360 || sh < 120 {
        2
    } else {
        1
    };
    let pad: u32 = 24;
    let max_dim = 2560u32;
    let scaled_w = (sw * scale).min(max_dim - pad * 2).max(1);
    let scaled_h = (sh * scale).min(max_dim - pad * 2).max(1);
    let nw = scaled_w + pad * 2;
    let nh = scaled_h + pad * 2;
    let Some(mut dst) = Pixmap::new(nw, nh) else {
        return src.clone();
    };
    // 采样左上角像素作为留白底色（深色截图配深底、浅色截图配浅底，不产生人为边框噪点）
    let bg = src
        .pixel(0, 0)
        .map(|p| {
            let d = p.demultiply();
            Color::from_rgba8(d.red(), d.green(), d.blue(), 255)
        })
        .unwrap_or(Color::WHITE);
    dst.fill(bg);
    let sx = scaled_w as f32 / sw.max(1) as f32;
    let sy = scaled_h as f32 / sh.max(1) as f32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    dst.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_translate(pad as f32, pad as f32).pre_scale(sx, sy),
        None,
    );
    dst
}

fn recognize_inner(pixmap: &Pixmap, w: i32, h: i32) -> Result<String, String> {
    // 1) tiny_skia 为预乘 RGBA，交换 R/B 即得预乘 BGRA8
    let src = pixmap.data();
    let mut bgra = vec![0u8; src.len()];
    for (s, d) in src.chunks_exact(4).zip(bgra.chunks_exact_mut(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
    let writer = DataWriter::new().map_err(|e| format!("DataWriter 创建失败: {e}"))?;
    writer.WriteBytes(&bgra).map_err(|e| format!("写入像素失败: {e}"))?;
    let buf = writer.DetachBuffer().map_err(|e| format!("构造 IBuffer 失败: {e}"))?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w, h)
        .map_err(|e| format!("创建 SoftwareBitmap 失败: {e}"))?;

    // 2) 优先按系统用户语言创建 OCR 引擎，失败时回退到 zh-Hans-CN / en-US
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .or_else(|_| {
            Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")).and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
        })
        .or_else(|_| {
            Language::CreateLanguage(&HSTRING::from("en-US")).and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
        })
        .map_err(|e| format!("系统未安装可用 OCR 语言包: {e}"))?;

    let async_op = engine.RecognizeAsync(&bmp).map_err(|e| format!("启动 OCR 失败: {e}"))?;
    let result = async_op.join().map_err(|e| format!("OCR 识别失败: {e}"))?;
    let lines = result.Lines().map_err(|e| format!("读取识别结果失败: {e}"))?;
    let count = lines.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(line) = lines.GetAt(i)
            && let Ok(t) = line.Text()
        {
            out.push(clean_cjk_spaces(&t.to_string_lossy()));
        }
    }
    Ok(out.join("\r\n"))
}

/// 去除 WinRT OCR 在中文/日文字符之间插入的多余空格，保留英文单词间空格。
pub fn clean_cjk_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for i in 0..chars.len() {
        if chars[i] == ' ' && i > 0 && i + 1 < chars.len() && is_cjk(chars[i - 1]) && is_cjk(chars[i + 1]) {
            continue;
        }
        out.push(chars[i]);
    }
    out
}

pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0x3000..=0x303F | 0xFF00..=0xFFEF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_cjk_spaces_keeps_english_and_strips_cjk_gaps() {
        assert_eq!(clean_cjk_spaces("你 好 世 界"), "你好世界");
        assert_eq!(clean_cjk_spaces("Hello World"), "Hello World");
        assert_eq!(clean_cjk_spaces("测 试 Rust 代 码"), "测试 Rust 代码");
    }

    #[test]
    fn prepare_for_ocr_upscales_narrow_strip_and_adds_quiet_zone() {
        let mut p = Pixmap::new(120, 28).unwrap();
        p.fill(Color::from_rgba8(30, 30, 30, 255));
        let out = prepare_for_ocr(&p);
        assert_eq!((out.width(), out.height()), (120 * 3 + 48, 28 * 3 + 48));
    }
}
