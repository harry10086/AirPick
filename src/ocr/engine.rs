// SPDX-License-Identifier: GPL-3.0-only
//! Windows 原生离线 OCR 引擎（`Windows.Media.Ocr.OcrEngine`）。
//! 直接把 `tiny_skia::Pixmap`（预乘 RGBA）转换为 BGRA8 `SoftwareBitmap` 识别，零磁盘 I/O。
//!
//! 识别准确度增强策略：
//! 1) 四边中位底色采样 + 32px 静区留白（避免左上角恰巧是边框/图标造成脏边界）；
//! 2) 智能 2×–3× Bicubic 放大（让常见 12–16px 屏幕小字落入 WinRT OCR 最擅长的 24–36px 区间）；
//! 3) 深色背景自动反相（WinRT OCR 对白底黑字的识别率远高于黑底白字）；
//! 4) 低对比度自适应拉伸 + 轻度锐化（放大后保住细笔画汉字与 `0/O`、`1/l/I` 区分度）；
//! 5) 首轮结果为空时自动尝试反相二次识别（兜底浅底上的深色/彩色文字按钮）。

use tiny_skia::{BlendMode, Color, FilterQuality, Pixmap, PixmapPaint, Transform};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

/// 预处理留白静区宽度（像素）。
const OCR_PAD: u32 = 32;
/// 预处理最大边长（留足空间给 WinRT OCR，避免 4K 原图放大过度拖慢速度）。
const OCR_MAX_DIM: u32 = 2800;

/// 对 `pixmap` 执行离线 OCR，返回整理后的多行文本。
pub fn recognize(pixmap: &Pixmap) -> Result<String, String> {
    if pixmap.width() == 0 || pixmap.height() == 0 {
        return Err("图像尺寸为空".into());
    }
    let prepared = prepare_for_ocr(pixmap);
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let need_uninit = hr.is_ok();
    let res = (|| {
        let engine = create_engine()?;
        let first = recognize_with_engine(&engine, &prepared)?;
        // 首轮为空（常见于浅色选区内部嵌着深底白字按钮/徽章）→ 反相兜底重跑一次
        if first.trim().is_empty() {
            let mut inverted = prepared.clone();
            invert_rgb(&mut inverted);
            if let Ok(second) = recognize_with_engine(&engine, &inverted)
                && second.chars().filter(|c| !c.is_whitespace()).count() > 0
            {
                return Ok(second);
            }
        }
        Ok(first)
    })();
    if need_uninit {
        unsafe { CoUninitialize() };
    }
    res
}

/// 计算目标缩放倍率：尽量让普通屏幕文字（12–16px）放大到 WinRT OCR 最佳识别区间。
pub fn ocr_scale_factor(sw: u32, sh: u32) -> u32 {
    if sw.min(sh) < 48 {
        3
    } else if sw < 1200 || sh < 800 {
        2
    } else {
        1
    }
}

/// 沿图像四边均匀采样并取各通道中位数作为背景色（抗边框线、圆角、噪点干扰）。
pub fn sample_border_bg(src: &Pixmap) -> Color {
    let (w, h) = (src.width(), src.height());
    if w == 0 || h == 0 {
        return Color::WHITE;
    }
    let mut rs = Vec::with_capacity(64);
    let mut gs = Vec::with_capacity(64);
    let mut bs = Vec::with_capacity(64);
    let mut push = |x: u32, y: u32| {
        if let Some(p) = src.pixel(x, y) {
            let d = p.demultiply();
            rs.push(d.red());
            gs.push(d.green());
            bs.push(d.blue());
        }
    };
    let step_x = (w / 16).max(1);
    let step_y = (h / 16).max(1);
    for x in (0..w).step_by(step_x as usize) {
        push(x, 0);
        if h > 1 {
            push(x, h - 1);
        }
    }
    for y in (0..h).step_by(step_y as usize) {
        push(0, y);
        if w > 1 {
            push(w - 1, y);
        }
    }
    if rs.is_empty() {
        return Color::WHITE;
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    Color::from_rgba8(rs[mid], gs[mid], bs[mid], 255)
}

/// WinRT OCR 预处理：智能放大 + 四边中位底色留白 + 深色底自动反相 + 低对比度拉伸 + 轻度锐化。
pub fn prepare_for_ocr(src: &Pixmap) -> Pixmap {
    let (sw, sh) = (src.width(), src.height());
    let scale = ocr_scale_factor(sw, sh);
    let max_inner = OCR_MAX_DIM - OCR_PAD * 2;
    let (scaled_w, scaled_h) = if sw * scale > max_inner || sh * scale > max_inner {
        let ratio = (max_inner as f32 / sw.max(1) as f32).min(max_inner as f32 / sh.max(1) as f32);
        (
            (sw as f32 * ratio).round().max(1.0) as u32,
            (sh as f32 * ratio).round().max(1.0) as u32,
        )
    } else {
        ((sw * scale).max(1), (sh * scale).max(1))
    };
    let nw = scaled_w + OCR_PAD * 2;
    let nh = scaled_h + OCR_PAD * 2;
    let Some(mut dst) = Pixmap::new(nw, nh) else {
        return src.clone();
    };
    let bg = sample_border_bg(src);
    dst.fill(bg);
    let sx = scaled_w as f32 / sw.max(1) as f32;
    let sy = scaled_h as f32 / sh.max(1) as f32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bicubic,
    };
    dst.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_translate(OCR_PAD as f32, OCR_PAD as f32).pre_scale(sx, sy),
        None,
    );

    // 深色背景（暗黑模式 / 终端 / 深色按钮）自动反相为「白底黑字」
    let bg_luma = luma(
        (bg.red() * 255.0).round() as u8,
        (bg.green() * 255.0).round() as u8,
        (bg.blue() * 255.0).round() as u8,
    );
    if bg_luma < 128.0 {
        invert_rgb(&mut dst);
    }

    // 转成高清晰度灰度并按需做低对比度拉伸 + 放大后轻度锐化
    enhance_contrast_and_sharpen(&mut dst, sx > 1.05 || sy > 1.05);
    dst
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

fn invert_rgb(pm: &mut Pixmap) {
    for px in pm.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        px[0] = a.saturating_sub(px[0]);
        px[1] = a.saturating_sub(px[1]);
        px[2] = a.saturating_sub(px[2]);
    }
}

/// 低对比度拉伸（按 2%–98% 分位点，仅在动态范围明显偏窄时介入）+ 轻度锐化保住小字笔画。
fn enhance_contrast_and_sharpen(pm: &mut Pixmap, sharpen: bool) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    if w < 3 || h < 3 {
        return;
    }
    let data = pm.data_mut();
    let mut hist = [0u32; 256];
    let mut gray = vec![0u8; w * h];
    for (i, px) in data.chunks_exact(4).enumerate() {
        let y = luma(px[0], px[1], px[2]).round().clamp(0.0, 255.0) as u8;
        gray[i] = y;
        hist[y as usize] += 1;
    }

    // 仅在动态范围偏窄（如灰底灰字、弱对比度 UI 文案）时做线性对比度拉伸
    let total = (w * h) as u32;
    let lo_target = (total / 50).max(1);
    let hi_target = total.saturating_sub(lo_target);
    let (mut acc, mut lo, mut hi) = (0u32, 0u8, 255u8);
    let (mut found_lo, mut found_hi) = (false, false);
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if !found_lo && acc >= lo_target {
            lo = v as u8;
            found_lo = true;
        }
        if !found_hi && acc >= hi_target {
            hi = v as u8;
            found_hi = true;
        }
    }
    let range = hi.saturating_sub(lo);
    if range >= 20 && range < 180 {
        let inv = 255.0 / range as f32;
        for y in &mut gray {
            *y = ((*y as f32 - lo as f32) * inv).round().clamp(0.0, 255.0) as u8;
        }
    }

    // 轻度非锐化掩膜（3×3 拉普拉斯，强度 0.35）：消除 Bicubic 放大带来的轻微模糊
    if sharpen {
        let mut sharp = gray.clone();
        for y in 1..(h - 1) {
            let row = y * w;
            for x in 1..(w - 1) {
                let idx = row + x;
                let center = gray[idx] as f32;
                let avg =
                    (gray[idx - 1] as f32 + gray[idx + 1] as f32 + gray[idx - w] as f32 + gray[idx + w] as f32) * 0.25;
                sharp[idx] = (center + (center - avg) * 0.35).round().clamp(0.0, 255.0) as u8;
            }
        }
        gray = sharp;
    }

    for (px, &y) in data.chunks_exact_mut(4).zip(gray.iter()) {
        px[0] = y;
        px[1] = y;
        px[2] = y;
        px[3] = 255;
    }
}

fn create_engine() -> Result<OcrEngine, String> {
    OcrEngine::TryCreateFromUserProfileLanguages()
        .or_else(|_| {
            Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")).and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
        })
        .or_else(|_| {
            Language::CreateLanguage(&HSTRING::from("en-US")).and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
        })
        .map_err(|e| format!("系统未安装可用 OCR 语言包: {e}"))
}

fn recognize_with_engine(engine: &OcrEngine, pixmap: &Pixmap) -> Result<String, String> {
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
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(
        &buf,
        BitmapPixelFormat::Bgra8,
        pixmap.width() as i32,
        pixmap.height() as i32,
    )
    .map_err(|e| format!("创建 SoftwareBitmap 失败: {e}"))?;

    let async_op = engine.RecognizeAsync(&bmp).map_err(|e| format!("启动 OCR 失败: {e}"))?;
    let result = async_op.join().map_err(|e| format!("OCR 识别失败: {e}"))?;
    let lines = result.Lines().map_err(|e| format!("读取识别结果失败: {e}"))?;
    let count = lines.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(line) = lines.GetAt(i)
            && let Ok(t) = line.Text()
        {
            let cleaned = clean_cjk_spaces(t.to_string_lossy().trim());
            if !cleaned.is_empty() {
                out.push(cleaned);
            }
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
        p.fill(Color::from_rgba8(245, 245, 245, 255));
        let out = prepare_for_ocr(&p);
        assert_eq!((out.width(), out.height()), (120 * 3 + 64, 28 * 3 + 64));
    }

    #[test]
    fn prepare_for_ocr_inverts_dark_background_to_light() {
        let mut p = Pixmap::new(120, 60).unwrap();
        p.fill(Color::from_rgba8(24, 24, 28, 255));
        let out = prepare_for_ocr(&p);
        let px = out.pixel(out.width() / 2, out.height() / 2).unwrap();
        assert!(px.red() > 200, "深色背景应反相为亮底，实际 {}", px.red());
    }

    #[test]
    fn sample_border_bg_ignores_single_corner_outlier() {
        let mut p = Pixmap::new(64, 64).unwrap();
        p.fill(Color::from_rgba8(250, 250, 250, 255));
        // 左上角模拟一个深色边框/圆角杂点
        p.data_mut()[0..4].copy_from_slice(&[0, 0, 0, 255]);
        let bg = sample_border_bg(&p);
        assert!(bg.red() > 0.94 && bg.green() > 0.94 && bg.blue() > 0.94);
    }

    #[test]
    fn ocr_scale_factor_upscales_normal_ui_screenshots() {
        assert_eq!(ocr_scale_factor(120, 28), 3);
        assert_eq!(ocr_scale_factor(600, 300), 2);
        assert_eq!(ocr_scale_factor(1920, 1080), 1);
    }
}
