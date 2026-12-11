// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器图像美化与滤镜（STUDIO-3）：
//! - 一键美化边框（渐变背景垫底 + 柔和投影 + 截图圆角裁切）；
//! - 滤镜：灰度（BT.709）、反色、3×3 锐化、亮度/对比度增强。
//! 全部纯 CPU 实现，无额外依赖。

use tiny_skia::{Color, Pixmap};

use crate::render::mask;

/// 灰度滤镜（BT.709 亮度权重，保留 Alpha）。
pub fn grayscale(src: &Pixmap) -> Option<Pixmap> {
    let mut dst = src.clone();
    for px in dst.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let y = ((px[0] as u32 * 54 + px[1] as u32 * 183 + px[2] as u32 * 19) >> 8) as u8;
        px[0] = y;
        px[1] = y;
        px[2] = y;
    }
    Some(dst)
}

/// 反色滤镜（针对预乘 RGBA：RGB 变为 `a - c`，保留 Alpha）。
pub fn invert(src: &Pixmap) -> Option<Pixmap> {
    let mut dst = src.clone();
    for px in dst.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        px[0] = a.saturating_sub(px[0]);
        px[1] = a.saturating_sub(px[1]);
        px[2] = a.saturating_sub(px[2]);
    }
    Some(dst)
}

/// 亮度与对比度调节：`brightness` 建议 `-0.5..=0.5`，`contrast` 建议 `0.5..=2.0`（1.0 为不变）。
pub fn brightness_contrast(src: &Pixmap, brightness: f32, contrast: f32) -> Option<Pixmap> {
    let mut dst = src.clone();
    let b = brightness * 255.0;
    for px in dst.data_mut().chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let af = a as f32 / 255.0;
        for c in &mut px[..3] {
            let unpre = (*c as f32) / af;
            let adj = ((unpre - 128.0) * contrast + 128.0 + b).clamp(0.0, 255.0);
            *c = (adj * af).round().clamp(0.0, a as f32) as u8;
        }
    }
    Some(dst)
}

/// 3×3 锐化卷积滤镜（中心权重 5，四邻权重 -1）。
pub fn sharpen(src: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (src.width() as usize, src.height() as usize);
    if w < 3 || h < 3 {
        return Some(src.clone());
    }
    let mut dst = src.clone();
    let s = src.data();
    let d = dst.data_mut();
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let idx = (y * w + x) * 4;
            let a = s[idx + 3] as i32;
            if a == 0 {
                continue;
            }
            let up = ((y - 1) * w + x) * 4;
            let dn = ((y + 1) * w + x) * 4;
            let lf = (y * w + (x - 1)) * 4;
            let rt = (y * w + (x + 1)) * 4;
            for c in 0..3 {
                let v =
                    5 * s[idx + c] as i32 - s[up + c] as i32 - s[dn + c] as i32 - s[lf + c] as i32 - s[rt + c] as i32;
                d[idx + c] = v.clamp(0, a) as u8;
            }
        }
    }
    Some(dst)
}

/// 美化边框可选渐变背景预设（起止 RGB）：蓝紫 / 海洋 / 日落 / 翡翠 / 浅灰 / 暗夜。
pub const BEAUTIFY_PRESETS: [([u8; 3], [u8; 3]); 6] = [
    ([102, 126, 234], [118, 75, 162]),
    ([56, 189, 248], [59, 130, 246]),
    ([251, 146, 60], [244, 63, 94]),
    ([52, 211, 153], [16, 185, 129]),
    ([241, 245, 249], [216, 224, 234]),
    ([38, 49, 68], [15, 23, 42]),
];

/// 一键截图美化（默认 0 号蓝紫渐变）。
#[cfg_attr(not(test), allow(dead_code))]
pub fn beautify_frame(src: &Pixmap) -> Option<Pixmap> {
    beautify_frame_preset(src, 0)
}

/// 一键截图美化（指定背景预设 `preset`）：渐变背景垫底 + 柔和投影 + 截图圆角裁切。
pub fn beautify_frame_preset(src: &Pixmap, preset: usize) -> Option<Pixmap> {
    beautify_frame_preset_with_offset(src, preset).map(|(pm, _, _)| pm)
}

/// 一键截图美化并返回内图在新画布中的 `(ox, oy)` 偏移，便于保留并同步平移所有可编辑矢量标注。
pub fn beautify_frame_preset_with_offset(src: &Pixmap, preset: usize) -> Option<(Pixmap, i32, i32)> {
    let (sw, sh) = (src.width(), src.height());
    let pad = ((sw.min(sh) as f32 * 0.06).clamp(24.0, 64.0)).round() as u32;
    let nw = sw.saturating_add(pad * 2).min(8192);
    let nh = sh.saturating_add(pad * 2).min(8192);
    let mut dst = Pixmap::new(nw, nh)?;

    let ox = ((nw - sw) / 2) as i32;
    let oy = ((nh - sh) / 2) as i32;
    let radius = (sw.min(sh) as f32 * 0.025).clamp(8.0, 18.0);
    let rect = (ox as f32, oy as f32, (ox + sw as i32) as f32, (oy + sh as i32) as f32);
    let r = mask::clamp_radius(rect, radius);
    let rc = (r.ceil() as usize + 1).min(sw as usize / 2).min(sh as usize / 2);

    // 抽样判断内图非圆角内部是否全不透明（绝大多数截图为 true，可跳过 98% 被遮挡的阴影与逐像素浮点混合）
    let src_opaque = is_interior_opaque(src, rc);
    let skip_inner = src_opaque.then_some((
        ox + rc as i32,
        oy + rc as i32,
        ox + sw as i32 - rc as i32,
        oy + sh as i32 - rc as i32,
    ));

    // 1) 柔和斜向渐变背景（16.16 定点步进，避免每像素浮点除法与 clamp）
    let (c0, c1) = BEAUTIFY_PRESETS[preset % BEAUTIFY_PRESETS.len()];
    let (w_f, h_f) = (nw.max(1) as f32, nh.max(1) as f32);
    let dr = c1[0] as f32 - c0[0] as f32;
    let dg = c1[1] as f32 - c0[1] as f32;
    let db = c1[2] as f32 - c0[2] as f32;
    let step_x = 0.65 / w_f;
    let step_rx = (dr * step_x * 65536.0) as i32;
    let step_gx = (dg * step_x * 65536.0) as i32;
    let step_bx = (db * step_x * 65536.0) as i32;
    let d = dst.data_mut();
    for y in 0..nh as usize {
        let ty = y as f32 / h_f * 0.35;
        let mut rv = ((c0[0] as f32 + dr * ty) * 65536.0) as i32;
        let mut gv = ((c0[1] as f32 + dg * ty) * 65536.0) as i32;
        let mut bv = ((c0[2] as f32 + db * ty) * 65536.0) as i32;
        let row = y * nw as usize;
        for x in 0..nw as usize {
            let off = (row + x) * 4;
            d[off] = (rv >> 16).clamp(0, 255) as u8;
            d[off + 1] = (gv >> 16).clamp(0, 255) as u8;
            d[off + 2] = (bv >> 16).clamp(0, 255) as u8;
            d[off + 3] = 255;
            rv += step_rx;
            gv += step_gx;
            bv += step_bx;
        }
    }

    // 2) 多层柔和投影（围绕圆角框外扩绘制；跳过被不透明截图完全遮住的中心区域，提速 ~100x）
    for layer in (1..=6).rev() {
        let spread = layer as f32 * 2.5;
        let alpha = (42 / layer) as u8;
        let srect = (
            ox as f32 - spread * 0.4,
            oy as f32 + spread * 0.8,
            (ox + sw as i32) as f32 + spread * 0.4,
            (oy + sh as i32) as f32 + spread * 1.4,
        );
        fill_rounded_alpha(&mut dst, srect, radius + spread * 0.3, [0, 0, 0, alpha], skip_inner);
    }

    // 3) 截图本体按圆角覆盖率合成到中心（不透明主体走按行 memcpy，只对 4 个 r×r 圆角算覆盖率）
    let sdata = src.data();
    let ddata = dst.data_mut();
    let dw = nw as usize;
    let sw_u = sw as usize;
    let sh_u = sh as usize;
    let ox_u = ox as usize;
    let oy_u = oy as usize;
    if src_opaque {
        for y in 0..sh_u {
            let in_corner_y = y < rc || y >= sh_u - rc;
            let drow = (oy_u + y) * dw + ox_u;
            let srow = y * sw_u;
            if !in_corner_y {
                let doff = drow * 4;
                let soff = srow * 4;
                ddata[doff..doff + sw_u * 4].copy_from_slice(&sdata[soff..soff + sw_u * 4]);
                continue;
            }
            if sw_u > rc * 2 {
                let doff = (drow + rc) * 4;
                let soff = (srow + rc) * 4;
                let mid = (sw_u - rc * 2) * 4;
                ddata[doff..doff + mid].copy_from_slice(&sdata[soff..soff + mid]);
            }
            let py = (oy + y as i32) as f32 + 0.5;
            for x in (0..rc).chain((sw_u - rc)..sw_u) {
                let px = (ox + x as i32) as f32 + 0.5;
                let cov = mask::corner_coverage(px, py, rect, r);
                if cov <= 0.0 {
                    continue;
                }
                let soff = (srow + x) * 4;
                let doff = (drow + x) * 4;
                if cov >= 1.0 {
                    ddata[doff..doff + 4].copy_from_slice(&sdata[soff..soff + 4]);
                } else {
                    let inv = 1.0 - cov;
                    for c in 0..3 {
                        ddata[doff + c] = (sdata[soff + c] as f32 * cov + ddata[doff + c] as f32 * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                    ddata[doff + 3] = 255;
                }
            }
        }
    } else {
        for y in 0..sh_u {
            let py = (oy + y as i32) as f32 + 0.5;
            let in_corner_y = y < rc || y >= sh_u - rc;
            let drow = (oy_u + y) * dw + ox_u;
            let srow = y * sw_u;
            for x in 0..sw_u {
                let cov = if in_corner_y && (x < rc || x >= sw_u - rc) {
                    mask::corner_coverage((ox + x as i32) as f32 + 0.5, py, rect, r)
                } else {
                    1.0
                };
                if cov <= 0.0 {
                    continue;
                }
                let soff = (srow + x) * 4;
                let doff = (drow + x) * 4;
                let sa = (sdata[soff + 3] as f32 / 255.0) * cov;
                let inv = 1.0 - sa;
                for c in 0..3 {
                    let sc = sdata[soff + c] as f32 * cov;
                    let dc = ddata[doff + c] as f32;
                    ddata[doff + c] = (sc + dc * inv).round().clamp(0.0, 255.0) as u8;
                }
                ddata[doff + 3] = 255;
            }
        }
    }
    Some((dst, ox, oy))
}

fn is_interior_opaque(src: &Pixmap, rc: usize) -> bool {
    let (w, h) = (src.width() as usize, src.height() as usize);
    let data = src.data();
    for y in 0..h {
        let in_y = y < rc || y >= h.saturating_sub(rc);
        let x0 = if in_y { rc } else { 0 };
        let x1 = if in_y { w.saturating_sub(rc) } else { w };
        let row = y * w;
        for x in x0..x1 {
            if data[(row + x) * 4 + 3] != 255 {
                return false;
            }
        }
    }
    true
}

/// 图像四角圆角裁切（STUDIO-9）：只遍历四角 `r×r` 区域，其余 99.9% 内部像素零开销。
pub fn round_corners(src: &Pixmap, radius: f32) -> Option<Pixmap> {
    let (w, h) = (src.width(), src.height());
    let rect = (0.0, 0.0, w as f32, h as f32);
    let r = mask::clamp_radius(rect, radius.max(0.0));
    let mut dst = src.clone();
    if r <= 0.0 {
        return Some(dst);
    }
    let ws = w as usize;
    let hs = h as usize;
    let rc = (r.ceil() as usize + 1).min(ws).min(hs);
    let data = dst.data_mut();
    let y_ranges = [0..rc, hs.saturating_sub(rc)..hs];
    let x_ranges = [0..rc, ws.saturating_sub(rc)..ws];
    for yr in &y_ranges {
        for y in yr.clone() {
            let py = y as f32 + 0.5;
            let row = y * ws;
            for xr in &x_ranges {
                for x in xr.clone() {
                    let px = x as f32 + 0.5;
                    let cov = mask::corner_coverage(px, py, rect, r);
                    if cov >= 1.0 {
                        continue;
                    }
                    let off = (row + x) * 4;
                    if cov <= 0.0 {
                        data[off..off + 4].fill(0);
                    } else {
                        for c in 0..4 {
                            data[off + c] = (data[off + c] as f32 * cov).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
    Some(dst)
}

fn fill_rounded_alpha(
    dst: &mut Pixmap,
    rect: (f32, f32, f32, f32),
    radius: f32,
    c: [u8; 4],
    skip: Option<(i32, i32, i32, i32)>,
) {
    let x0 = (rect.0.floor() as i32).max(0);
    let y0 = (rect.1.floor() as i32).max(0);
    let x1 = (rect.2.ceil() as i32).min(dst.width() as i32);
    let y1 = (rect.3.ceil() as i32).min(dst.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let r = mask::clamp_radius(rect, radius);
    let rc = r.ceil() as i32 + 1;
    let dw = dst.width() as usize;
    let d = dst.data_mut();
    let base_a = c[3] as f32 / 255.0;
    let inv_full = 255 - c[3] as u32;
    let (cr, cg, cb, ca) = (c[0] as u32, c[1] as u32, c[2] as u32, c[3] as u32);
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = y as usize * dw;
        let in_corner_y = y < y0 + rc || y >= y1 - rc;
        let skip_x = skip.and_then(|(sx0, sy0, sx1, sy1)| (y >= sy0 && y < sy1).then_some((sx0, sx1)));
        let mut x = x0;
        while x < x1 {
            if let Some((sx0, sx1)) = skip_x
                && x >= sx0
                && x < sx1
            {
                x = sx1;
                continue;
            }
            let off = (row + x as usize) * 4;
            if !in_corner_y && x >= x0 + rc && x < x1 - rc {
                d[off] = ((cr * ca + d[off] as u32 * inv_full + 127) / 255) as u8;
                d[off + 1] = ((cg * ca + d[off + 1] as u32 * inv_full + 127) / 255) as u8;
                d[off + 2] = ((cb * ca + d[off + 2] as u32 * inv_full + 127) / 255) as u8;
            } else {
                let cov = mask::corner_coverage(x as f32 + 0.5, py, rect, r);
                if cov > 0.0 {
                    let a = base_a * cov;
                    let inv = 1.0 - a;
                    for ch in 0..3 {
                        d[off + ch] = (c[ch] as f32 * a + d[off + ch] as f32 * inv).round() as u8;
                    }
                }
            }
            x += 1;
        }
    }
}

#[allow(dead_code)]
fn _color_unused(_: Color) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, r: u8, g: u8, b: u8) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(Color::from_rgba8(r, g, b, 255));
        p
    }

    #[test]
    fn grayscale_and_invert_transform_channels() {
        let red = solid(8, 8, 200, 40, 20);
        let g = grayscale(&red).unwrap();
        let px = g.pixel(4, 4).unwrap();
        assert_eq!(px.red(), px.green());
        assert_eq!(px.green(), px.blue());

        let inv = invert(&red).unwrap();
        let ip = inv.pixel(4, 4).unwrap();
        assert_eq!((ip.red(), ip.green(), ip.blue()), (55, 215, 235));
    }

    #[test]
    fn sharpen_and_brightness_preserve_size() {
        let src = solid(16, 16, 100, 100, 100);
        let br = brightness_contrast(&src, 0.1, 1.1).unwrap();
        assert!(br.pixel(8, 8).unwrap().red() > 100);
        let sh = sharpen(&src).unwrap();
        assert_eq!((sh.width(), sh.height()), (16, 16));
    }

    #[test]
    fn beautify_frame_expands_canvas_and_keeps_center() {
        let src = solid(64, 64, 250, 250, 250);
        let out = beautify_frame(&src).unwrap();
        assert!(out.width() > 64 && out.height() > 64);
        let center = out.pixel(out.width() / 2, out.height() / 2).unwrap();
        assert!(center.red() > 240 && center.green() > 240 && center.blue() > 240);
        let corner = out.pixel(0, 0).unwrap();
        assert!(corner.blue() > corner.red(), "四角应为渐变背景色");
    }
}
