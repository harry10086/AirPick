// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器像素级图像变换（STUDIO-2）：
//! 裁剪、90° 顺/逆时针旋转、水平/垂直翻转、高质量缩放、画布扩边与取色采样。
//! 全部纯 CPU 实现，无额外依赖。

use tiny_skia::{BlendMode, Color, FilterQuality, Pixmap, PixmapPaint, Transform};

/// 裁剪指定像素区域 `(x, y, w, h)`（自动夹到源图范围）。
pub fn crop_pixmap(src: &Pixmap, x: u32, y: u32, w: u32, h: u32) -> Option<Pixmap> {
    let sw = src.width();
    let sh = src.height();
    let x0 = x.min(sw);
    let y0 = y.min(sh);
    let x1 = x0.saturating_add(w).min(sw);
    let y1 = y0.saturating_add(h).min(sh);
    let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    if cw == 0 || ch == 0 {
        return None;
    }
    let mut dst = Pixmap::new(cw, ch)?;
    let sdata = src.data();
    let ddata = dst.data_mut();
    let row_bytes = cw as usize * 4;
    for row in 0..ch as usize {
        let soff = ((y0 as usize + row) * sw as usize + x0 as usize) * 4;
        let doff = row * row_bytes;
        ddata[doff..doff + row_bytes].copy_from_slice(&sdata[soff..soff + row_bytes]);
    }
    Some(dst)
}

/// 顺时针旋转 90°：`(x, y)` → `(sh - 1 - y, x)`，新尺寸 `(sh, sw)`。
pub fn rotate_cw(src: &Pixmap) -> Option<Pixmap> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let mut dst = Pixmap::new(sh as u32, sw as u32)?;
    let s = src.data();
    let d = dst.data_mut();
    for y in 0..sh {
        for x in 0..sw {
            let soff = (y * sw + x) * 4;
            let dx = sh - 1 - y;
            let dy = x;
            let doff = (dy * sh + dx) * 4;
            d[doff..doff + 4].copy_from_slice(&s[soff..soff + 4]);
        }
    }
    Some(dst)
}

/// 逆时针旋转 90°：`(x, y)` → `(y, sw - 1 - x)`，新尺寸 `(sh, sw)`。
pub fn rotate_ccw(src: &Pixmap) -> Option<Pixmap> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let mut dst = Pixmap::new(sh as u32, sw as u32)?;
    let s = src.data();
    let d = dst.data_mut();
    for y in 0..sh {
        for x in 0..sw {
            let soff = (y * sw + x) * 4;
            let dx = y;
            let dy = sw - 1 - x;
            let doff = (dy * sh + dx) * 4;
            d[doff..doff + 4].copy_from_slice(&s[soff..soff + 4]);
        }
    }
    Some(dst)
}

/// 水平翻转（左右镜像）。
pub fn flip_h(src: &Pixmap) -> Option<Pixmap> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let mut dst = Pixmap::new(sw as u32, sh as u32)?;
    let s = src.data();
    let d = dst.data_mut();
    for y in 0..sh {
        for x in 0..sw {
            let soff = (y * sw + x) * 4;
            let doff = (y * sw + (sw - 1 - x)) * 4;
            d[doff..doff + 4].copy_from_slice(&s[soff..soff + 4]);
        }
    }
    Some(dst)
}

/// 垂直翻转（上下镜像）。
pub fn flip_v(src: &Pixmap) -> Option<Pixmap> {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let mut dst = Pixmap::new(sw as u32, sh as u32)?;
    let s = src.data();
    let d = dst.data_mut();
    let row_bytes = sw * 4;
    for y in 0..sh {
        let soff = y * row_bytes;
        let doff = (sh - 1 - y) * row_bytes;
        d[doff..doff + row_bytes].copy_from_slice(&s[soff..soff + row_bytes]);
    }
    Some(dst)
}

/// 调整图像大小（双线性重采样，尺寸夹在 `1..=8192`）。
pub fn resize_pixmap(src: &Pixmap, new_w: u32, new_h: u32) -> Option<Pixmap> {
    let nw = new_w.clamp(1, 8192);
    let nh = new_h.clamp(1, 8192);
    let mut dst = Pixmap::new(nw, nh)?;
    let sx = nw as f32 / src.width().max(1) as f32;
    let sy = nh as f32 / src.height().max(1) as f32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::Source,
        quality: FilterQuality::Bilinear,
    };
    dst.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(sx, sy), None);
    Some(dst)
}

/// 调整画布大小（支持四边任意扩展或裁切，原图 1:1 不缩放；
/// `(x0, y0)` 为新画布左上角在旧画布坐标系中的偏移，新增区域填充 `bg`，支持 `[0,0,0,0]` 透明底）。
pub fn resize_canvas(src: &Pixmap, x0: i32, y0: i32, new_w: u32, new_h: u32, bg: [u8; 4]) -> Option<Pixmap> {
    let nw = new_w.clamp(16, 8192);
    let nh = new_h.clamp(16, 8192);
    let mut dst = Pixmap::new(nw, nh)?;
    if bg[3] != 0 {
        dst.fill(Color::from_rgba8(bg[0], bg[1], bg[2], bg[3]));
    }
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (dw, dh) = (nw as i32, nh as i32);
    // 计算新旧画布交集（在旧画布坐标系下）
    let ix0 = x0.max(0);
    let iy0 = y0.max(0);
    let ix1 = (x0 + dw).min(sw);
    let iy1 = (y0 + dh).min(sh);
    if ix1 > ix0 && iy1 > iy0 {
        let copy_w = (ix1 - ix0) as usize;
        let row_bytes = copy_w * 4;
        let s = src.data();
        let d = dst.data_mut();
        for sy in iy0..iy1 {
            let dy = (sy - y0) as usize;
            let dx = (ix0 - x0) as usize;
            let soff = (sy as usize * sw as usize + ix0 as usize) * 4;
            let doff = (dy * nw as usize + dx) * 4;
            d[doff..doff + row_bytes].copy_from_slice(&s[soff..soff + row_bytes]);
        }
    }
    Some(dst)
}

/// 扩展画布边距（居中锚点，四周各增加 `pad` 像素并填充背景色 `bg`）。
pub fn expand_canvas(src: &Pixmap, pad: u32, bg: [u8; 4]) -> Option<Pixmap> {
    let nw = src.width().saturating_add(pad.saturating_mul(2)).min(8192);
    let nh = src.height().saturating_add(pad.saturating_mul(2)).min(8192);
    let mut dst = Pixmap::new(nw, nh)?;
    dst.fill(Color::from_rgba8(bg[0], bg[1], bg[2], bg[3]));
    let ox = ((nw - src.width()) / 2) as i32;
    let oy = ((nh - src.height()) / 2) as i32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Nearest,
    };
    dst.draw_pixmap(ox, oy, src.as_ref(), &paint, Transform::identity(), None);
    Some(dst)
}

/// 取色器采样：返回 `(x, y)` 处的非预乘 RGBA 颜色。
pub fn sample_pixel(pm: &Pixmap, x: i32, y: i32) -> Option<[u8; 4]> {
    if x < 0 || y < 0 || x >= pm.width() as i32 || y >= pm.height() as i32 {
        return None;
    }
    let px = pm.pixel(x as u32, y as u32)?.demultiply();
    Some([px.red(), px.green(), px.blue(), px.alpha()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_2x3() -> Pixmap {
        let mut p = Pixmap::new(2, 3).unwrap();
        // (0,0)=红, (1,0)=绿, (0,2)=蓝
        let set = |p: &mut Pixmap, x: usize, y: usize, c: [u8; 4]| {
            let off = (y * 2 + x) * 4;
            p.data_mut()[off..off + 4].copy_from_slice(&c);
        };
        set(&mut p, 0, 0, [255, 0, 0, 255]);
        set(&mut p, 1, 0, [0, 255, 0, 255]);
        set(&mut p, 0, 2, [0, 0, 255, 255]);
        p
    }

    #[test]
    fn rotate_cw_and_ccw_are_inverses() {
        let src = sample_2x3();
        let cw = rotate_cw(&src).unwrap();
        assert_eq!((cw.width(), cw.height()), (3, 2));
        // 原 (0,0) 红 → 顺时针后落到 (2,0)
        assert_eq!(sample_pixel(&cw, 2, 0), Some([255, 0, 0, 255]));
        let back = rotate_ccw(&cw).unwrap();
        assert_eq!(back.data(), src.data());
    }

    #[test]
    fn flip_h_and_flip_v_mirror_pixels() {
        let src = sample_2x3();
        let fh = flip_h(&src).unwrap();
        assert_eq!(sample_pixel(&fh, 1, 0), Some([255, 0, 0, 255]));
        assert_eq!(sample_pixel(&fh, 0, 0), Some([0, 255, 0, 255]));
        let fv = flip_v(&src).unwrap();
        assert_eq!(sample_pixel(&fv, 0, 2), Some([255, 0, 0, 255]));
        assert_eq!(sample_pixel(&fv, 0, 0), Some([0, 0, 255, 255]));
    }

    #[test]
    fn crop_and_expand_and_resize() {
        let src = sample_2x3();
        let c = crop_pixmap(&src, 1, 0, 1, 1).unwrap();
        assert_eq!((c.width(), c.height()), (1, 1));
        assert_eq!(sample_pixel(&c, 0, 0), Some([0, 255, 0, 255]));

        let exp = expand_canvas(&c, 2, [255, 255, 255, 255]).unwrap();
        assert_eq!((exp.width(), exp.height()), (5, 5));
        assert_eq!(sample_pixel(&exp, 2, 2), Some([0, 255, 0, 255]));
        assert_eq!(sample_pixel(&exp, 0, 0), Some([255, 255, 255, 255]));

        let resized = resize_pixmap(&c, 4, 4).unwrap();
        assert_eq!((resized.width(), resized.height()), (4, 4));
    }
}
