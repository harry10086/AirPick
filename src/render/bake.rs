// SPDX-License-Identifier: GPL-3.0-only
//! 导出烘焙（OUT-1/OUT-2）：把标注对象栅格化进裁剪结果图，
//! 以及聚光（Glow）的「整图暗化 + 区域恢复原图亮度」效果。

use tiny_skia::{Pixmap, Transform};

use crate::editor::{Kind, Object, Point};

use super::mask;

/// 导出烘焙（OUT-1/OUT-2）：把标注对象栅格化进裁剪结果图。
/// `origin` 是裁剪区域在覆盖层坐标系中的左上角；对象坐标减去它即为裁剪图坐标。
/// 存在聚光（Glow）对象时：整图先暗化，再把各 Glow 区域恢复为原图亮度（聚光效果），
/// 与屏幕显示一致；其余对象照常绘制。
pub fn bake_objects(pixmap: &mut Pixmap, objects: &[Object], origin: (i32, i32)) {
    let transform = Transform::from_translate(-origin.0 as f32, -origin.1 as f32);
    if objects.iter().any(|o| matches!(o.kind, Kind::Glow { .. })) {
        // 备份原图，按聚光对比度暗化后恢复各 Glow 区域（支持矩形 / 圆形聚光）
        let backup = pixmap.clone();
        let dim = objects
            .iter()
            .rev()
            .find_map(|o| matches!(o.kind, Kind::Glow { .. }).then_some(o.style.glow_dim))
            .unwrap_or(120);
        dim_all(pixmap, 255 - dim as u32);
        for obj in objects {
            if let Kind::Glow { a, b, corner } = &obj.kind {
                if obj.style.glow_ellipse {
                    restore_ellipse(pixmap, &backup, *a, *b, origin);
                } else {
                    restore_rect(pixmap, &backup, *a, *b, *corner, origin);
                }
            }
        }
    }
    for obj in objects {
        if matches!(obj.kind, Kind::Glow { .. }) {
            continue; // 已在上面处理，不重复绘制
        }
        super::draw_object_with(pixmap, obj, transform);
    }
}

/// 全图暗化：RGB 通道乘 `k/256`（与覆盖层暗化同系数，M3）。
fn dim_all(pixmap: &mut Pixmap, k: u32) {
    for px in pixmap.data_mut().chunks_exact_mut(4) {
        px[0] = ((px[0] as u32 * k) >> 8) as u8;
        px[1] = ((px[1] as u32 * k) >> 8) as u8;
        px[2] = ((px[2] as u32 * k) >> 8) as u8;
    }
}

/// 从备份图把 Glow 区域（对角两点，经 origin 平移）恢复到目标图。
/// `corner > 0` 时四角按圆角遮罩恢复，与屏幕显示一致；圆角按**完整**（未裁剪）对象矩形计算。
fn restore_rect(dst: &mut Pixmap, src: &Pixmap, a: Point, b: Point, corner: f32, origin: (i32, i32)) {
    let (x0f, y0f) = (a.x.min(b.x), a.y.min(b.y));
    let (x1f, y1f) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = (dst.width() as i32, dst.height() as i32);
    let x0 = (x0f.floor() as i32 - origin.0).clamp(0, w);
    let y0 = (y0f.floor() as i32 - origin.1).clamp(0, h);
    let x1 = (x1f.ceil() as i32 - origin.0).clamp(0, w);
    let y1 = (y1f.ceil() as i32 - origin.1).clamp(0, h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let region = (x0, y0, x1, y1);
    // 圆角矩形在裁剪图坐标里的位置（先平移再判圆角）
    let rect = (
        x0f - origin.0 as f32,
        y0f - origin.1 as f32,
        x1f - origin.0 as f32,
        y1f - origin.1 as f32,
    );
    let r = mask::clamp_radius(rect, corner);
    if r < 0.5 {
        for row in y0..y1 {
            let off = (row as usize * dst.width() as usize + x0 as usize) * 4;
            let len = ((x1 - x0) * 4) as usize;
            dst.data_mut()[off..off + len].copy_from_slice(&src.data()[off..off + len]);
        }
        return;
    }
    let buf = mask::copy_region(src, region);
    mask::blend_compact(dst, &buf, region, rect, r);
}

/// 圆形/椭圆聚光灯恢复（带边缘抗锯齿过渡，STUDIO-8）。
fn restore_ellipse(dst: &mut Pixmap, src: &Pixmap, a: Point, b: Point, origin: (i32, i32)) {
    let (x0f, y0f) = (a.x.min(b.x) - origin.0 as f32, a.y.min(b.y) - origin.1 as f32);
    let (x1f, y1f) = (a.x.max(b.x) - origin.0 as f32, a.y.max(b.y) - origin.1 as f32);
    let (rx, ry) = ((x1f - x0f) * 0.5, (y1f - y0f) * 0.5);
    if rx < 0.5 || ry < 0.5 {
        return;
    }
    let (cx, cy) = ((x0f + x1f) * 0.5, (y0f + y1f) * 0.5);
    let (w, h) = (dst.width() as i32, dst.height() as i32);
    let x0 = (x0f.floor() as i32).clamp(0, w);
    let y0 = (y0f.floor() as i32).clamp(0, h);
    let x1 = (x1f.ceil() as i32).clamp(0, w);
    let y1 = (y1f.ceil() as i32).clamp(0, h);
    let stride = dst.width() as usize;
    let sdata = src.data();
    let ddata = dst.data_mut();
    let aa = 1.0 / rx.min(ry).max(1.0);
    for y in y0..y1 {
        let dy = ((y as f32 + 0.5) - cy) / ry;
        let dy2 = dy * dy;
        let row = y as usize * stride;
        for x in x0..x1 {
            let dx = ((x as f32 + 0.5) - cx) / rx;
            let d = (dx * dx + dy2).sqrt();
            if d >= 1.0 + aa {
                continue;
            }
            let cov = if d <= 1.0 - aa {
                1.0
            } else {
                ((1.0 + aa - d) / (2.0 * aa)).clamp(0.0, 1.0)
            };
            let off = (row + x as usize) * 4;
            for c in 0..4 {
                let s = sdata[off + c] as f32;
                let cur = ddata[off + c] as f32;
                ddata[off + c] = (cur + (s - cur) * cov).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Style;

    fn canvas(w: u32, h: u32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(255, 255, 255, 255));
        p
    }

    /// EDT-19：导出烘焙的平移不能把渐变挤出画布。
    /// shader 不再自带变换（由 `fill_path` 统一施加），否则非 identity 平移时会被平移两次，
    /// 渐变整体移出画布、`Pad` 模式取端点色——屏幕上正常、导出变纯色。
    #[test]
    fn bake_keeps_gradient_after_translate() {
        let g = crate::editor::Gradient::seed([229, 57, 53, 255]);
        let style = Style::new(g.representative(), 4.0).with_gradient(g);
        let obj = Object {
            kind: Kind::Rect {
                a: Point::new(100.0, 100.0),
                b: Point::new(300.0, 200.0),
                radius: 0.0,
                filled: true,
            },
            style,
        };
        let mut p = canvas(220, 120);
        bake_objects(&mut p, &[obj], (90, 90));
        let at = |x: u32| p.pixel(x, 60).map(|c| (c.red(), c.green(), c.blue()));
        // 矩形在裁剪图里是 (10,10)-(210,110)：左端应接近渐变起点色，右端接近终点色。
        // 只查「左右不同」不够——双重平移后左边仍是中间色、右边是终点色，也能不同。
        let g0 = g.stops[0];
        let g1 = g.stops[crate::editor::GRADIENT_STOPS - 1];
        let dist = |c: (u8, u8, u8), s: [u8; 4]| -> i32 {
            (c.0 as i32 - s[0] as i32).abs() + (c.1 as i32 - s[1] as i32).abs() + (c.2 as i32 - s[2] as i32).abs()
        };
        assert!(
            dist(at(12).unwrap(), g0) <= 60,
            "左端应接近渐变起点：{:?} vs {g0:?}",
            at(12)
        );
        assert!(
            dist(at(208).unwrap(), g1) <= 60,
            "右端应接近渐变终点：{:?} vs {g1:?}",
            at(208)
        );
    }

    /// 聚光圆角：烘焙后四角保持暗化，中心恢复原图亮度，且裁剪原点正确平移。    #[test]
    fn glow_corner_stays_dim_in_bake() {
        let mut p = canvas(60, 60);
        let obj = Object {
            kind: Kind::Glow {
                a: Point::new(100.0, 100.0),
                b: Point::new(140.0, 140.0),
                corner: 15.0,
            },
            style: Style::new([0, 0, 0, 255], 2.0),
        };
        // 裁剪原点 (80,80) → 聚光区落在裁剪图 (20,20)-(60,60)
        bake_objects(&mut p, &[obj], (80, 80));

        let at = |p: &Pixmap, x: u32, y: u32| p.data()[((y * p.width() + x) * 4) as usize];
        assert!(at(&p, 40, 40) > 200, "中心应恢复原图亮度（白）");
        assert!(at(&p, 20, 20) < 150, "左上圆角处应仍是暗化值");
        assert!(at(&p, 40, 20) > 200, "上直边应恢复原图亮度");
    }

    /// issue #221：带折行宽度的文本烘焙后仍按多行绘制（平移变换不影响折行宽度）。
    #[test]
    fn bake_keeps_text_wrapping() {
        let mut p = canvas(200, 140);
        let obj = Object {
            kind: Kind::Text {
                pos: Point::new(10.0, 10.0),
                text: std::sync::Arc::from("一二三四五六七八"),
                font_size: 20.0,
                font_family: std::sync::Arc::from(crate::editor::DEFAULT_FONT_FAMILY),
                bold: false,
                italic: true,
                wrap: Some(62.0),
                size: (60.0, 76.0),
            },
            style: Style::new([0, 0, 0, 255], 2.0),
        };
        bake_objects(&mut p, &[obj], (0, 0));
        let ink = |y0: u32, y1: u32| (y0..y1).any(|y| (0..200).any(|x| p.pixel(x, y).is_some_and(|c| c.red() < 128)));
        // 第一行 y≈10、第二行 y≈35、第三行 y≈61（20px 字号、行高 25.4）
        assert!(ink(10, 34), "第一行应有墨迹");
        assert!(ink(36, 60), "第二行应有墨迹（折行生效）");
        assert!(ink(62, 90), "第三行应有墨迹（折行生效）");
    }
}
