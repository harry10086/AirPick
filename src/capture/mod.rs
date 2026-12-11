// SPDX-License-Identifier: GPL-3.0-only
//! 抓屏（CAP-1）：一次性抓取全部虚拟屏幕（含负坐标/混合 DPI 布局，CAP-5）。
//!
//! HDR 桌面下走 DXGI Desktop Duplication 取 FP16 帧再色调映射（`hdr`，issue #75）；
//! 纯 SDR 环境仍用 `BitBlt`（`CAPTUREBLT`），更快且行为已验证。
//! 两条路径输出同为 BGRA→RGBA 后的像素数据，供 tiny-skia 使用。

mod hdr;
pub(crate) mod hdr_display;
mod region;
mod tonemap;

pub use region::RegionCapture;

use std::mem::size_of;
use std::ptr::null_mut;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, GetSystemMetrics, ICONINFO,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// 一次抓屏结果：整个虚拟屏幕的像素与原点。
pub struct CapturedScreen {
    /// 虚拟屏幕宽度（像素）。
    pub width: u32,
    /// 虚拟屏幕高度（像素）。
    pub height: u32,
    /// 虚拟屏幕左上角物理坐标 X（可为负，多显示器负坐标布局）。
    pub origin_x: i32,
    /// 虚拟屏幕左上角物理坐标 Y。
    pub origin_y: i32,
    /// RGBA 像素（供 tiny-skia），长度 width * height * 4。
    pub rgba: Vec<u8>,
}

/// 按 u32 批量交换 R/B 通道（BGRA ↔ RGBA），比逐字节快数倍。
fn swap_rb(buf: &mut [u8]) {
    let n = buf.len() / 4;
    unsafe {
        let p = buf.as_mut_ptr() as *mut u32;
        for i in 0..n {
            let v = *p.add(i);
            *p.add(i) = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
        }
    }
}

/// 大缓冲区多线程交换 R/B（目标地址用 usize 传递，裸指针不满足 Send）。
fn swap_rb_parallel(buf: &mut [u8]) {
    let n = buf.len() / 4;
    let workers = if buf.len() >= 1 << 20 {
        std::thread::available_parallelism()
            .map(|v| v.get())
            .unwrap_or(4)
            .clamp(1, 8)
    } else {
        1
    };
    if workers <= 1 {
        swap_rb(buf);
        return;
    }
    let addr = buf.as_mut_ptr() as usize;
    let chunk = n.div_ceil(workers);
    std::thread::scope(|s| {
        for start in (0..n).step_by(chunk.max(1)) {
            let count = (n - start).min(chunk);
            s.spawn(move || {
                let p = addr as *mut u32;
                for i in start..start + count {
                    let v = unsafe { *p.add(i) };
                    unsafe {
                        *p.add(i) = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
                    }
                }
            });
        }
    });
}

/// 将当前系统鼠标光标绘制到抓屏结果上（支持彩色光标、半透明光标与单色 XOR I-beam 光标）。
pub fn overlay_cursor(screen: &mut CapturedScreen) {
    const PATCH: i32 = 64;
    unsafe {
        let mut ci = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err() || (ci.flags.0 & CURSOR_SHOWING.0) == 0 || ci.hCursor.is_invalid() {
            return;
        }
        let mut ii = ICONINFO::default();
        let (hx, hy) = if GetIconInfo(ci.hCursor.into(), &mut ii).is_ok() {
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask.into());
            }
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor.into());
            }
            (ii.xHotspot as i32, ii.yHotspot as i32)
        } else {
            (0, 0)
        };
        let cx = ci.ptScreenPos.x - screen.origin_x - hx;
        let cy = ci.ptScreenPos.y - screen.origin_y - hy;
        let (sw, sh) = (screen.width as i32, screen.height as i32);
        if cx + PATCH <= 0 || cy + PATCH <= 0 || cx >= sw || cy >= sh {
            return;
        }

        let hdc_mem = CreateCompatibleDC(None);
        if hdc_mem.0.is_null() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: PATCH,
                biHeight: -PATCH,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = null_mut();
        let Ok(hbmp) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc_mem);
            return;
        };
        if bits.is_null() {
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            return;
        }
        let old = SelectObject(hdc_mem, hbmp.into());
        let dib = std::slice::from_raw_parts_mut(bits as *mut u8, (PATCH * PATCH * 4) as usize);
        dib.fill(0);

        // 先把底图局部区域考入 32 位 DIB（RGBA → BGRA），使 DrawIconEx 能正确处理单色 XOR 光标与半透明阴影
        for py in 0..PATCH {
            let sy = cy + py;
            if sy < 0 || sy >= sh {
                continue;
            }
            for px in 0..PATCH {
                let sx = cx + px;
                if sx < 0 || sx >= sw {
                    continue;
                }
                let soff = ((sy as usize) * (sw as usize) + sx as usize) * 4;
                let doff = ((py as usize) * (PATCH as usize) + px as usize) * 4;
                dib[doff] = screen.rgba[soff + 2];
                dib[doff + 1] = screen.rgba[soff + 1];
                dib[doff + 2] = screen.rgba[soff];
                dib[doff + 3] = 255;
            }
        }

        let _ = DrawIconEx(hdc_mem, 0, 0, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL);

        // 写回抓屏缓冲（BGRA → RGBA，保持不透明）
        for py in 0..PATCH {
            let sy = cy + py;
            if sy < 0 || sy >= sh {
                continue;
            }
            for px in 0..PATCH {
                let sx = cx + px;
                if sx < 0 || sx >= sw {
                    continue;
                }
                let soff = ((sy as usize) * (sw as usize) + sx as usize) * 4;
                let doff = ((py as usize) * (PATCH as usize) + px as usize) * 4;
                screen.rgba[soff] = dib[doff + 2];
                screen.rgba[soff + 1] = dib[doff + 1];
                screen.rgba[soff + 2] = dib[doff];
                screen.rgba[soff + 3] = 255;
            }
        }

        let _ = SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc_mem);
    }
}

/// 抓取屏幕指定区域（长截图逐帧采集视口用，LNG-2/3）。
/// 屏幕坐标为物理像素；区域越界部分自动裁切（BitBlt 源在屏幕外返回黑像素）。
///
/// HDR 模式下走 DDA + 色调映射（否则长截图同样会过曝），纯 SDR 仍用 BitBlt。
pub fn capture_region(x: i32, y: i32, w: u32, h: u32) -> Result<CapturedScreen, String> {
    if w == 0 || h == 0 {
        return Err("Region has zero size".into());
    }
    if let Some(result) = hdr::capture_region(x, y, w, h) {
        return result;
    }
    // 长截图不需要 CAPTUREBLT：抓取普通窗口内容即可（分层窗口内容由目标页面自绘）。
    capture_region_bitblt(x, y, w, h, false)
}

/// GDI `BitBlt` 抓取指定区域。
///
/// `captureblt` 为 `true` 时带 `CAPTUREBLT`（把分层窗口一并抓入，整屏截图用）；
/// 长截图逐帧采集用 `false`（更快，且不需要额外的合成层）。
fn capture_region_bitblt(x: i32, y: i32, w: u32, h: u32, captureblt: bool) -> Result<CapturedScreen, String> {
    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.0.is_null() {
            return Err("GetDC failed".into());
        }
        let hdc_mem = CreateCompatibleDC(None);
        if hdc_mem.0.is_null() {
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".into());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default()],
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let hbmp = match CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(hbmp) => hbmp,
            Err(e) => {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                return Err(format!("CreateDIBSection failed: {e}"));
            }
        };

        let _ = SelectObject(hdc_mem, hbmp.into());
        let rop = if captureblt { SRCCOPY | CAPTUREBLT } else { SRCCOPY };
        if BitBlt(hdc_mem, 0, 0, w as i32, h as i32, Some(hdc_screen), x, y, rop).is_err() {
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("BitBlt failed".into());
        }

        let len = (w * h * 4) as usize;
        let mut rgba = vec![0u8; len];
        std::ptr::copy_nonoverlapping(bits as *const u8, rgba.as_mut_ptr(), len);
        swap_rb_parallel(&mut rgba);

        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        Ok(CapturedScreen {
            width: w,
            height: h,
            origin_x: x,
            origin_y: y,
            rgba,
        })
    }
}

/// 抓取整个虚拟屏幕（一次，冻结画面）。
///
/// 有显示器处于 HDR 模式时走 DDA + 色调映射，否则走 GDI `BitBlt`。
pub fn capture_virtual_screen() -> Result<CapturedScreen, String> {
    // HDR 路径返回 None 表示无需介入（纯 SDR 环境），继续走下面的 BitBlt。
    if let Some(result) = hdr::capture_virtual_screen() {
        return result;
    }
    capture_virtual_screen_bitblt()
}

/// GDI `BitBlt` 抓取整个虚拟屏幕（纯 SDR 环境的快路径）。
fn capture_virtual_screen_bitblt() -> Result<CapturedScreen, String> {
    let t0 = std::time::Instant::now();
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN) as u32;
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN) as u32;
        if vw == 0 || vh == 0 {
            return Err("Virtual screen has zero size".into());
        }

        let hdc_screen = GetDC(None);
        if hdc_screen.0.is_null() {
            return Err("GetDC failed".into());
        }
        let hdc_mem = CreateCompatibleDC(None);
        if hdc_mem.0.is_null() {
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".into());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: vw as i32,
                biHeight: -(vh as i32), // 自上而下
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default()],
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let hbmp = match CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(hbmp) => hbmp,
            Err(e) => {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                return Err(format!("CreateDIBSection failed: {e}"));
            }
        };

        let _ = SelectObject(hdc_mem, hbmp.into());
        let timing = std::env::var_os("AIRSNIP_TIMING").is_some();
        let t_blt = std::time::Instant::now();
        if BitBlt(
            hdc_mem,
            0,
            0,
            vw as i32,
            vh as i32,
            Some(hdc_screen),
            vx,
            vy,
            SRCCOPY | CAPTUREBLT,
        )
        .is_err()
        {
            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("BitBlt failed".into());
        }
        let blt = t_blt.elapsed();

        let t_copy = std::time::Instant::now();
        let len = (vw * vh * 4) as usize;
        let mut rgba = vec![0u8; len];
        std::ptr::copy_nonoverlapping(bits as *const u8, rgba.as_mut_ptr(), len);
        // BGRA（DIB）→ RGBA：批量交换 R/B（截图 alpha 不透明，预乘与直通相同）
        swap_rb_parallel(&mut rgba);
        let copy = t_copy.elapsed();
        if timing {
            eprintln!("[airsnip] BitBlt {blt:?}，拷贝+交换 {copy:?}");
        }

        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        let result = Ok(CapturedScreen {
            width: vw,
            height: vh,
            origin_x: vx,
            origin_y: vy,
            rgba,
        });
        if std::env::var_os("AIRSNIP_TIMING").is_some() {
            eprintln!("[airsnip] 抓屏耗时 {:?}", t0.elapsed());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_screen_works() {
        let screen = capture_virtual_screen().expect("抓屏失败");
        assert!(screen.width > 0 && screen.height > 0);
        assert_eq!(screen.rgba.len(), (screen.width * screen.height * 4) as usize);
    }

    #[test]
    fn swap_rb_swaps_channels() {
        let mut buf = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        swap_rb(&mut buf);
        assert_eq!(buf, vec![3u8, 2, 1, 4, 7, 6, 5, 8]);
    }

    /// 对比 SRCCOPY 与 SRCCOPY|CAPTUREBLT 的全屏抓取耗时，供权衡。
    #[test]
    fn bitblt_rop_timing() {
        use std::time::Instant;
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let hdc_screen = GetDC(None);
            let hdc_mem = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: vw,
                    biHeight: -vh,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                bmiColors: [Default::default()],
            };
            let mut bits: *mut core::ffi::c_void = null_mut();
            let hbmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let _ = SelectObject(hdc_mem, hbmp.into());

            for (name, rop) in [("SRCCOPY", SRCCOPY), ("SRCCOPY|CAPTUREBLT", SRCCOPY | CAPTUREBLT)] {
                let t = Instant::now();
                for _ in 0..5 {
                    let _ = BitBlt(hdc_mem, 0, 0, vw, vh, Some(hdc_screen), vx, vy, rop);
                }
                println!("BitBlt {name}: {:?}/次", t.elapsed() / 5);
            }

            let _ = DeleteObject(hbmp.into());
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
        }
    }
}
