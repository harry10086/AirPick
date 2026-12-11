// SPDX-License-Identifier: GPL-3.0-only
//! 弹出菜单上屏绘制：内容 → premultiplied BGRA → UpdateLayeredWindow。

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{COLORREF, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetDC, ReleaseDC};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, ULW_ALPHA, UpdateLayeredWindow};

use super::super::super::overlay::geometry::SelRect;
use crate::editor::Point as FPoint;
use crate::overlay::shape::rounded_rect;
use crate::overlay::surface::convert_rgba_to_bgra;
use crate::render::text as dwrite;

use super::{CORNER, Ctx, ITEM_H, PAD_X, SEP_H};

/// 全量重绘：内容 → premultiplied BGRA → UpdateLayeredWindow 上屏。
pub(super) fn present(ctx: &Ctx) {
    let Some(mut pix) = Pixmap::new(ctx.w as u32, ctx.h as u32) else {
        return;
    };
    let p = ctx.palette;
    let s = ctx.scale;
    let item_h = (ITEM_H as f32 * s) as i32;
    let pad_x = (PAD_X as f32 * s) as i32;
    let font_size = 13.0 * s;

    // 内容背景（圆角矩形，窗口四角透明）+ 1px 细边框提供对比度（替代阴影）
    rounded_rect(
        &mut pix,
        SelRect {
            x: 0,
            y: 0,
            w: ctx.w,
            h: ctx.h,
        },
        CORNER,
        p.bg,
        Some(p.border),
    );

    for (i, it) in ctx.items.iter().enumerate() {
        let y = ctx.ys[i];
        if it.separator_before {
            let line_y = (y - (SEP_H as f32 * s) as i32 / 2) as f32;
            let sx = (10.0 * s).round();
            let div_col = if p.bg[0] < 128 {
                [72, 76, 86, 255]
            } else {
                [208, 212, 220, 255]
            };
            if let Some(rc) = tiny_skia::Rect::from_xywh(sx, line_y, (ctx.w as f32 - sx * 2.0).max(1.0), 1.0) {
                let mut paint = tiny_skia::Paint::default();
                paint.set_color_rgba8(div_col[0], div_col[1], div_col[2], 255);
                pix.fill_rect(rc, &paint, tiny_skia::Transform::identity(), None);
            }
        }
        // 悬停高亮留 4px 左右圆角内距，视觉更利落
        let inset = (4.0 * s).round() as i32;
        let rect = SelRect {
            x: inset,
            y,
            w: (ctx.w - inset * 2).max(1),
            h: item_h,
        };
        if ctx.hover == Some(i) {
            rounded_rect(&mut pix, rect, 5.0 * s, p.row_hover, None);
        }
        let color = p.text;
        let spec = dwrite::FontSpec::new(font_size);
        // 统一使用固定行高基准，避免纯中文行与含括号/英文行上下基线错位导致间距不均
        let ty = y as f32 + (item_h as f32 - font_size * 1.25) * 0.5;
        dwrite::draw(
            &mut pix,
            FPoint::new(pad_x as f32, ty),
            it.text,
            &spec,
            color,
            tiny_skia::Transform::identity(),
        );
    }

    // premultiplied RGBA → BGRA 上屏
    convert_rgba_to_bgra(pix.data(), ctx.dib_bits as usize, ctx.w, 0, 0, ctx.w, ctx.h, 1);
    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.0.is_null() {
            return;
        }
        // 窗口当前位置（UpdateLayeredWindow 的 pptdst 会把窗口移动过去，必须传真实坐标）
        let mut wr = RECT::default();
        let _ = GetWindowRect(ctx.hwnd, &mut wr);
        let pt = POINT { x: wr.left, y: wr.top };
        let size = SIZE { cx: ctx.w, cy: ctx.h };
        let pt_src = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            ctx.hwnd,
            Some(hdc_screen),
            Some(&pt as *const POINT),
            Some(&size as *const SIZE),
            Some(ctx.mem_dc),
            Some(&pt_src as *const POINT),
            COLORREF(0),
            Some(&blend as *const BLENDFUNCTION),
            ULW_ALPHA,
        );
        let _ = ReleaseDC(None, hdc_screen);
    }
}
