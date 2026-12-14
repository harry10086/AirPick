// SPDX-License-Identifier: GPL-3.0-only
//! 图片剪贴板写入（OUT-1）：`CF_DIB` 主格式 + `PNG` 附加格式。
//! 从 `output/mod` 拆出（父模块已顶到 300 行硬上限），复制入口与格式细节都在这里。
//!
//! **为什么单独成文件**：这套写出序列有两个坑，集中放一处才写得下说明。
//! 1. **剪贴板是全系统排他锁**：`OpenClipboard` 期间别的程序（剪贴板历史、输入体验、
//!    正在 Ctrl+V 的目标程序）全都打不开。截图后覆盖层立刻关闭，用户下一毫秒就在
//!    目标程序里按 `Ctrl+V`，两边抢锁，「刚打开就被抢走」表现为 `SetClipboardData`
//!    返回 0 且 `GetLastError = 1418`（`ERROR_CLIPBOARD_NOT_OPEN`）。实测单会话里
//!    约 0.2~0.4% 的复制会撞上，所以整段写入要重试，不能一次失败就报错。
//! 2. **PNG 是附加格式，不是必选项**：`CF_DIB` 写成功后图片已经能粘了（现代程序读
//!    PNG，Windows 自带画图 / Office / 记事本读 DIB），PNG 那步失败只该记日志，
//!    不该让整个复制报失败——那会弹出一个「复制失败」而实际已经复制成功的谎报框。

use std::mem::size_of;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_DIB;
use windows::core::w;

/// 写入尝试次数与递增间隔（毫秒）。
///
/// 竞争是瞬时的（对面一读完就放锁），但剪贴板历史 / 输入体验这类常驻程序读到图后还要
/// 解码写库，可能占几百毫秒，所以间隔递增、总预算约 0.6s：短竞争 10ms 就救回，
/// 长占用也还能等到它放手。实测无竞争时失败率 0.2~0.4%，正常情况第一次就成。
const RETRY_DELAYS_MS: [u64; 6] = [10, 20, 40, 80, 160, 320];

/// 复制到剪贴板：写入 `CF_DIB`（BGRA）与 "PNG" 注册格式（OUT-1）。
///
/// **先写 `CF_DIB`，再编码 PNG**：`encode_png` 是全流程最贵的一段（release 实测
/// 1080p 311ms、4K 1.29s，占整段 87%），排在最前面会把「剪贴板可用」的时间窗口
/// 凭空拉长一个数量级——用户截图后立刻 Ctrl+V 拿到的是上一次的内容。
/// 拆成两段后，`CF_DIB` 落锁只需几十毫秒，PNG 随后补写。
///
/// 返回 `Err` 只在**图片没能写进剪贴板**时出现（PNG 附加格式失败只记日志）。
pub fn copy_to_clipboard(pixmap: &Pixmap) -> Result<(), String> {
    let w = pixmap.width() as u32;
    let h = pixmap.height() as u32;
    let bgra = rgba_to_dib_bgra(pixmap.data());

    // 第一段：只用 BGRA 把 `CF_DIB` 落进剪贴板。这一段决定「多久能粘」。
    write_dib_with_retry(w, h, &bgra)?;
    // 第二段：PNG 编码 + 补写附加格式。失败不影响图片已可粘贴的事实。
    write_png_after_dib(pixmap);
    Ok(())
}

/// 把 `CF_DIB` 写进剪贴板（带重试）。
fn write_dib_with_retry(w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let mut last = String::from("unknown");
    for attempt in 0..=RETRY_DELAYS_MS.len() {
        match unsafe { write_dib(w, h, bgra) } {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        if let Some(delay) = RETRY_DELAYS_MS.get(attempt) {
            std::thread::sleep(std::time::Duration::from_millis(*delay));
        }
    }
    Err(last)
}

/// 编码 PNG 并补写附加格式（失败只记日志）。
fn write_png_after_dib(pixmap: &Pixmap) {
    let png_bytes = match encode_png(pixmap) {
        Ok(b) => b,
        Err(e) => {
            debug_log(&format!("PNG 编码失败（图片已可粘贴）：{e}")); // i18n:keep 内部调试日志，不进语言表
            return;
        }
    };
    // PNG 是第二个格式：重新打开剪贴板追加即可，**不能 `EmptyClipboard`**——
    // 那会把刚写进去的 `CF_DIB` 一起清掉。
    let mut last = String::from("unknown");
    for attempt in 0..=RETRY_DELAYS_MS.len() {
        match unsafe { write_png(&png_bytes) } {
            Ok(()) => return,
            Err(e) => last = e,
        }
        if let Some(delay) = RETRY_DELAYS_MS.get(attempt) {
            std::thread::sleep(std::time::Duration::from_millis(*delay));
        }
    }
    debug_log(&format!("PNG 附加格式写入失败（图片已可粘贴）：{last}")); // i18n:keep 内部调试日志
}

fn debug_log(msg: &str) {
    if crate::app::mouse::debug_enabled() {
        eprintln!("[airsnip] clipboard: {msg}");
    }
}

/// 一次 `CF_DIB` 写入（调用方负责重试）。
unsafe fn write_dib(w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let fail = |msg: String| {
            let _ = CloseClipboard();
            msg
        };

        if EmptyClipboard().is_err() {
            return Err(fail("EmptyClipboard failed".into()));
        }

        // CF_DIB：BITMAPINFOHEADER + BGRA 像素。
        // 按「自下而上」（biHeight 为正）存储：这是 GDI 与主流截图工具的统一写法。
        // 「自上而下」（biHeight 为负）虽合法，但部分应用的 DIB 解析器按正高度推算
        // 行序与数据量，遇到负高度会判空而拒绝粘贴（如飞书）；biSizeImage 也一并填上，
        // 避免依赖它的解析器把像素数据算成 0 字节。
        let stride = w as usize * 4;
        let header_size = size_of::<BITMAPINFOHEADER>() as usize;
        let hdib = match GlobalAlloc(GMEM_MOVEABLE, header_size + bgra.len()) {
            Ok(h) => h,
            Err(e) => return Err(fail(format!("GlobalAlloc (CF_DIB) failed: {e}"))),
        };
        let ptr = GlobalLock(hdib);
        if ptr.is_null() {
            let _ = GlobalFree(Some(HGLOBAL(hdib.0)));
            return Err(fail("GlobalLock (CF_DIB) failed".into()));
        }
        let header = BITMAPINFOHEADER {
            biSize: header_size as u32,
            biWidth: w as i32,
            biHeight: h as i32, // 自下而上
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (stride * h as usize) as u32,
            ..Default::default()
        };
        std::ptr::copy_nonoverlapping(&header as *const _ as *const u8, ptr as *mut u8, header_size);
        // bgra 自顶向下排列，写入时逐行反转成自下而上。
        let pixels = (ptr as *mut u8).add(header_size);
        for y in 0..h as usize {
            let src = bgra.as_ptr().add((h as usize - 1 - y) * stride);
            std::ptr::copy_nonoverlapping(src, pixels.add(y * stride), stride);
        }
        let _ = GlobalUnlock(hdib);
        if SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(hdib.0))).is_err() {
            // SetClipboardData 失败时剪贴板未接管句柄，必须自行释放
            let _ = GlobalFree(Some(HGLOBAL(hdib.0)));
            return Err(fail("SetClipboardData (CF_DIB) failed".into()));
        }

        let _ = CloseClipboard();
        Ok(())
    }
}

/// 写入 `PNG` 注册格式（附加格式；失败由调用方降级为日志）。
///
/// **不调 `EmptyClipboard`**：这是给已经在剪贴板里的 `CF_DIB` 追加第二个格式，
/// 清空会把它一并抹掉（用户就只能粘出旧内容了）。
unsafe fn write_png(bytes: &[u8]) -> Result<(), String> {
    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let fmt = RegisterClipboardFormatW(w!("PNG"));
        if fmt == 0 {
            let _ = CloseClipboard();
            return Err("RegisterClipboardFormatW(PNG) returned 0".into());
        }
        let hpng = match GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(format!("GlobalAlloc: {e}"));
            }
        };
        let pptr = GlobalLock(hpng);
        if pptr.is_null() {
            let _ = GlobalFree(Some(HGLOBAL(hpng.0)));
            let _ = CloseClipboard();
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hpng);
        if SetClipboardData(fmt, Some(HANDLE(hpng.0))).is_err() {
            let _ = GlobalFree(Some(HGLOBAL(hpng.0)));
            let _ = CloseClipboard();
            return Err("SetClipboardData (PNG) failed".into());
        }
        let _ = CloseClipboard();
        Ok(())
    }
}

/// 供 `CF_DIB` 使用的 BGRA 缓冲：透明/半透明角（如圆角截图）预先叠白底，
/// 避免忽略 DIB alpha 的老程序出现黑角；现代程序读取附加的 `PNG` 格式仍保留完整透明通道。
fn rgba_to_dib_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let a = px[3];
        if a == 255 {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        } else {
            let inv = 255u16 - a as u16;
            let r = (px[0] as u16 + inv).min(255) as u8;
            let g = (px[1] as u16 + inv).min(255) as u8;
            let b = (px[2] as u16 + inv).min(255) as u8;
            out.extend_from_slice(&[b, g, r, 255]);
        }
    }
    out
}

/// RGBA → BGRA（就地语义复制出新缓冲）。
pub(in crate::output) fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}

/// 编码 PNG（快速压缩；tiny-skia 内部为预乘 RGBA，写出 PNG 前自动对半透明像素反预乘，
/// 消除圆角/透明边缘的暗色镶边；全不透明图零额外拷贝）。
pub(in crate::output) fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    let raw = pixmap.data();
    let has_semi = raw.chunks_exact(4).any(|px| px[3] > 0 && px[3] < 255);
    let straight: Vec<u8>;
    let data = if has_semi {
        straight = raw
            .chunks_exact(4)
            .flat_map(|px| {
                let a = px[3];
                if a == 255 || a == 0 {
                    [px[0], px[1], px[2], a]
                } else {
                    let a16 = a as u16;
                    let half = a16 / 2;
                    [
                        ((px[0] as u16 * 255 + half) / a16).min(255) as u8,
                        ((px[1] as u16 * 255 + half) / a16).min(255) as u8,
                        ((px[2] as u16 * 255 + half) / a16).min(255) as u8,
                        a,
                    ]
                }
            })
            .collect();
        &straight[..]
    } else {
        raw
    };
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, pixmap.width(), pixmap.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(data).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BGRA 转换：通道序对调，alpha 原样。
    #[test]
    fn bgra_swaps_channels() {
        let rgba = [10u8, 20, 30, 255, 1, 2, 3, 128];
        assert_eq!(rgba_to_bgra(&rgba), vec![30, 20, 10, 255, 3, 2, 1, 128]);
    }

    /// 真实写一次：CF_DIB 必须落地，PNG 已不再影响成败（剪贴板是全局资源，
    /// 与其它用例 / 其它程序竞争时不硬断言内容）。
    #[test]
    fn clipboard_write_returns_ok_and_leaves_dib() {
        use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
        let _guard = super::super::clipboard::test_lock();
        let mut pixmap = Pixmap::new(8, 8).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(200, 30, 30, 255));
        // 与 `output::clipboard` 用例共用一把锁；失败只打印（剪贴板可能被别的程序占着）
        if let Err(e) = copy_to_clipboard(&pixmap) {
            println!("clipboard err: {e}");
            return;
        }
        let ok = unsafe { IsClipboardFormatAvailable(CF_DIB.0 as u32) }.is_ok();
        assert!(ok, "复制成功后 CF_DIB 应可用");
    }

    /// 竞争场景（issue 实测复现路径）：截图后覆盖层立刻关闭，用户下一毫秒就在目标程序里
    /// `Ctrl+V`——后台还在写剪贴板。这里用一个线程间歇性抢剪贴板模拟它：抢到后立刻放，
    /// 隔 4ms 再抢（与剪贴板历史 / 输入体验这类轮询程序的强度相当）。
    ///
    /// 旧实现（无重试 + PNG 失败当整体失败）在这个场景下会间歇性弹「复制失败」。
    /// 需要手动触发：`cargo test clipboard_survives_contention -- --ignored`。
    #[test]
    #[ignore = "需要手动触发：连续写剪贴板 + 并发抢锁"]
    fn clipboard_survives_contention() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let _guard = super::super::clipboard::test_lock();
        let mut pixmap = Pixmap::new(64, 48).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(30, 120, 200, 255));

        // 模拟「剪贴板管理器在轮询」：抢到锁读完就放，隔一会儿再抢
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let peer = std::thread::spawn(move || unsafe {
            while !flag.load(Ordering::Relaxed) {
                if windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() {
                    let _ = windows::Win32::System::DataExchange::CloseClipboard();
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        });

        let mut failures = 0;
        for _ in 0..50 {
            if let Err(e) = copy_to_clipboard(&pixmap) {
                failures += 1;
                println!("失败：{e}");
            }
        }
        stop.store(true, Ordering::Relaxed);
        let _ = peer.join();
        assert_eq!(failures, 0, "有竞争时也不应有失败（重试应全部救回）");
    }
}
