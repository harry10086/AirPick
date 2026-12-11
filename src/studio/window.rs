// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器主窗口创建、DIB 渲染与消息循环（STUDIO-1）。

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, DeleteDC, DeleteObject, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::app::icon_resource;
use crate::i18n::StudioKey as K;
use crate::overlay::surface::{convert_rgba_to_bgra, create_dib_surface};
use crate::overlay::ui::Ui;

use super::state::{Drag, DragBgKey, InlineTarget, Studio, Surface, ViewportKey};
use super::{StudioOpts, WINDOW_CLASS, chrome, viewport, wndproc};

/// 在独立线程中创建并运行图形编辑器窗口，直到用户关闭。
pub(super) fn run(hinstance: HINSTANCE, main_hwnd: HWND, opts: StudioOpts, minimized: bool) {
    let scale = Ui::resolve(opts.ui_scale).scale();
    let mut studio = Box::new(Studio::new(main_hwnd, opts, scale));
    let Ok(hwnd) = create_window(hinstance, &mut studio) else {
        return;
    };
    studio.hwnd = hwnd;
    super::register_hwnd(hwnd);

    let raw = Box::into_raw(studio);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        if minimized {
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        loop {
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 == 0 || msg.message == WM_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let mut boxed = Box::from_raw(raw);
        release_surface(&mut boxed.surface);
    }
}

fn create_window(hinstance: HINSTANCE, studio: &mut Studio) -> Result<HWND, ()> {
    unsafe {
        let icon = LoadIconW(Some(hinstance), icon_resource()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wndproc::wndproc),
            hInstance: hinstance,
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 && windows::Win32::Foundation::GetLastError().0 != 1410 {
            return Err(());
        }

        let sw = (1180.0 * studio.scale).round() as i32;
        let sh = (780.0 * studio.scale).round() as i32;
        let cx = ((GetSystemMetrics(SM_CXSCREEN) - sw) / 2).max(0);
        let cy = ((GetSystemMetrics(SM_CYSCREEN) - sh) / 2).max(0);
        let title: Vec<u16> = K::WindowTitle.text().encode_utf16().chain([0]).collect();

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WINDOW_CLASS,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            cx,
            cy,
            sw,
            sh,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|_| ())?;

        apply_dark_titlebar(hwnd, studio.opts.palette.bg[0] < 128);
        windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        // 触发 WM_NCCALCSIZE 隐藏原生标题栏（保留 Win11 圆角、阴影与贴靠能力）
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 && matches!(studio.opts.ui_scale, crate::settings::UiScale::Auto) {
            studio.scale = (dpi as f32 / 96.0).clamp(1.0, 2.5);
        }
        let mut cr = RECT::default();
        if GetClientRect(hwnd, &mut cr).is_ok() {
            studio.client_w = (cr.right - cr.left).max(1);
            studio.client_h = (cr.bottom - cr.top).max(1);
        }
        Ok(hwnd)
    }
}

fn apply_dark_titlebar(hwnd: HWND, dark: bool) {
    let val: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

pub(super) fn release_surface(slot: &mut Option<Surface>) {
    if let Some(s) = slot.take() {
        unsafe {
            let _ = DeleteObject(s.hbmp.into());
            let _ = DeleteDC(s.hdc);
        }
    }
}

fn ensure_surface(studio: &mut Studio) -> bool {
    let w = studio.client_w.max(1) as u32;
    let h = studio.client_h.max(1) as u32;
    let same = studio
        .surface
        .as_ref()
        .is_some_and(|s| s.pixmap.width() == w && s.pixmap.height() == h);
    if same {
        return true;
    }
    release_surface(&mut studio.surface);
    let Some(pixmap) = Pixmap::new(w, h) else {
        return false;
    };
    let Ok((hdc, hbmp, bits)) = create_dib_surface(w, h) else {
        return false;
    };
    studio.surface = Some(Surface {
        pixmap,
        hdc,
        hbmp,
        bits,
        view_cache: None,
        drag_bg_cache: None,
    });
    true
}

/// 局部/整窗重绘：只渲染、转换并 `BitBlt` 脏矩形 `ps.rcPaint`，避免悬停或移动鼠标时全窗重算。
pub(super) fn paint(studio: &mut Studio) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(studio.hwnd, &mut ps) };
    if !ensure_surface(studio) {
        unsafe {
            let _ = EndPaint(studio.hwnd, &ps);
        }
        return;
    }
    let lay = studio.layout();
    let scale = studio.scale;
    // 窗口处于最小化（或视口尚未展开）时不消费 `fit_pending`，避免用折叠后的极小视口算出 10% 缩放；
    // 等用户从任务栏还原窗口、视口尺寸就绪后再执行自适应缩放。
    let iconic = unsafe { IsIconic(studio.hwnd).as_bool() };
    if !iconic
        && lay.viewport.w >= 64
        && lay.viewport.h >= 64
        && let Some(tab) = studio.active_tab_mut()
        && tab.fit_pending
    {
        tab.zoom = viewport::fit_zoom(lay.viewport, tab.width(), tab.height(), 24.0 * scale);
        tab.pan = (0.0, 0.0);
        tab.fit_pending = false;
    }

    let draft_clone = match &studio.drag {
        Some(Drag::Draw { draft, .. }) | Some(Drag::DrawPixelate { draft, .. }) => Some(draft.clone()),
        _ => None,
    };
    let skip = studio.inline_text.as_ref().and_then(|e| match e.target {
        InlineTarget::EditText(i) | InlineTarget::EditWatermark(i) => Some(i),
        InlineTarget::NewText => None,
    });
    let Some(mut surf) = studio.surface.take() else {
        unsafe {
            let _ = EndPaint(studio.hwnd, &ps);
        }
        return;
    };
    let (w, h) = (surf.pixmap.width() as i32, surf.pixmap.height() as i32);
    let dx0 = ps.rcPaint.left.clamp(0, w);
    let dy0 = ps.rcPaint.top.clamp(0, h);
    let dx1 = ps.rcPaint.right.clamp(dx0, w);
    let dy1 = ps.rcPaint.bottom.clamp(dy0, h);
    let dirty = crate::overlay::geometry::SelRect {
        x: dx0,
        y: dy0,
        w: dx1 - dx0,
        h: dy1 - dy0,
    };

    if dirty.w > 0 && dirty.h > 0 {
        let pal = studio.opts.palette;
        let crop_rect = studio.crop_rect;
        let active_idx = studio.active;
        let text_col = studio.current_style().color;
        let view_dirty = dirty.y < lay.viewport.y + lay.viewport.h && dirty.y + dirty.h > lay.viewport.y;
        if view_dirty && let Some(tab) = studio.tabs.get_mut(active_idx) {
            let resize_canvas_preview = match &studio.drag {
                Some(Drag::ResizeCanvas { x0, y0, x1, y1, .. }) => Some((*x0, *y0, *x1, *y1)),
                _ => None,
            };
            let show_canvas_handles = studio.mode == crate::editor::Mode::Move
                && studio.extra_tool == super::state::ExtraTool::None
                && tab.selected.is_none()
                && studio.inline_text.is_none();
            let drag_obj_idx = match &studio.drag {
                Some(Drag::MoveObj { index, .. })
                | Some(Drag::ResizeObj { index, .. })
                | Some(Drag::ArrowCtrl { index, .. }) => Some(*index),
                _ => None,
            };
            let is_panning = matches!(studio.drag, Some(Drag::Pan { .. }));
            let fast_drag_obj = drag_obj_idx.and_then(|idx| {
                tab.objects()
                    .get(idx)
                    .filter(|o| is_fast_overlay_kind(&o.kind))
                    .map(|_| idx)
            });
            let fast_draft = draft_clone.as_ref().is_some_and(|d| is_fast_overlay_kind(&d.kind));
            let key = ViewportKey {
                tab_id: tab.id,
                rev: tab.history.revision(),
                vw: lay.viewport.w,
                vh: lay.viewport.h,
                zoom: tab.zoom.to_bits(),
                pan_x: tab.pan.0.to_bits(),
                pan_y: tab.pan.1.to_bits(),
                selected: tab.selected,
            };

            if fast_drag_obj.is_none()
                && skip.is_none()
                && let Some((k, _)) = surf.drag_bg_cache.as_mut()
            {
                // 退出拖拽 / 内联编辑后立即失效去重缓存键（保留 Pixmap 缓冲供下次零分配复用），
                // 避免修改其他对象或底图后再次拖动同一索引时命中旧背景。
                k.tab_id = 0;
            }
            if let Some(idx) = fast_drag_obj {
                // 高速路径 1：拖动 / 缩放 / 调控制柄（仅首帧缓存去重背景，后续每帧 memcpy + 单对象矢量绘制 < 1ms）
                let bg_key = DragBgKey {
                    tab_id: tab.id,
                    skip: idx,
                    obj_count: tab.objects().len(),
                    vw: lay.viewport.w,
                    vh: lay.viewport.h,
                    zoom: tab.zoom.to_bits(),
                    pan_x: tab.pan.0.to_bits(),
                    pan_y: tab.pan.1.to_bits(),
                };
                if !surf.drag_bg_cache.as_ref().is_some_and(|(k, _)| *k == bg_key) {
                    viewport::render_viewport(
                        &mut surf.pixmap,
                        lay.viewport,
                        tab,
                        None,
                        Some(idx),
                        pal,
                        scale,
                        false,
                        false,
                    );
                    snapshot_viewport(&mut surf.drag_bg_cache, bg_key, &surf.pixmap, lay.viewport);
                } else {
                    let cached = &surf.drag_bg_cache.as_ref().unwrap().1;
                    copy_viewport_rows(&mut surf.pixmap, cached, lay.viewport);
                }
                if let Some(obj) = tab.objects().get(idx) {
                    let (l, t, _, _) =
                        viewport::canvas_rect(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan);
                    let xf = tiny_skia::Transform::from_translate(l, t).pre_scale(tab.zoom, tab.zoom);
                    crate::render::draw_object_with(&mut surf.pixmap, obj, xf);
                }
                viewport::render_selection_decorations(&mut surf.pixmap, lay.viewport, tab, pal, scale);
            } else if let Some(skip_idx) = skip {
                // 高速路径 2：内联编辑已有文本 / 水印（每次按键和光标闪烁直接复用去重背景）
                let bg_key = DragBgKey {
                    tab_id: tab.id,
                    skip: skip_idx,
                    obj_count: tab.objects().len(),
                    vw: lay.viewport.w,
                    vh: lay.viewport.h,
                    zoom: tab.zoom.to_bits(),
                    pan_x: tab.pan.0.to_bits(),
                    pan_y: tab.pan.1.to_bits(),
                };
                if !surf.drag_bg_cache.as_ref().is_some_and(|(k, _)| *k == bg_key) {
                    viewport::render_viewport(
                        &mut surf.pixmap,
                        lay.viewport,
                        tab,
                        None,
                        Some(skip_idx),
                        pal,
                        scale,
                        false,
                        false,
                    );
                    snapshot_viewport(&mut surf.drag_bg_cache, bg_key, &surf.pixmap, lay.viewport);
                } else {
                    let cached = &surf.drag_bg_cache.as_ref().unwrap().1;
                    copy_viewport_rows(&mut surf.pixmap, cached, lay.viewport);
                }
            } else if fast_draft {
                // 高速路径 3：绘制新矢量对象（若首帧未命中 view_cache，先渲染无草稿底图并落缓存，后续帧 100% 命中）
                if !surf.view_cache.as_ref().is_some_and(|(k, _)| *k == key) {
                    viewport::render_viewport(&mut surf.pixmap, lay.viewport, tab, None, None, pal, scale, false, true);
                    snapshot_viewport(&mut surf.view_cache, key, &surf.pixmap, lay.viewport);
                } else {
                    let cached = &surf.view_cache.as_ref().unwrap().1;
                    copy_viewport_rows(&mut surf.pixmap, cached, lay.viewport);
                }
                if let Some(d) = draft_clone.as_ref() {
                    let (l, t, _, _) =
                        viewport::canvas_rect(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan);
                    let xf = tiny_skia::Transform::from_translate(l, t).pre_scale(tab.zoom, tab.zoom);
                    crate::render::draw_object_with(&mut surf.pixmap, d, xf);
                }
                if let Some(crop) = crop_rect {
                    viewport::render_crop_overlay(&mut surf.pixmap, lay.viewport, tab, crop, pal, scale);
                }
            } else if let Some((x0, y0, x1, y1)) = resize_canvas_preview {
                // 高速路径 4：拖动画布四边调节画布尺寸（直接复用视口缓存 + 虚线预览框）
                if !surf.view_cache.as_ref().is_some_and(|(k, _)| *k == key) {
                    viewport::render_viewport(&mut surf.pixmap, lay.viewport, tab, None, None, pal, scale, false, true);
                    snapshot_viewport(&mut surf.view_cache, key, &surf.pixmap, lay.viewport);
                } else {
                    let cached = &surf.view_cache.as_ref().unwrap().1;
                    copy_viewport_rows(&mut surf.pixmap, cached, lay.viewport);
                }
                viewport::render_canvas_resize_preview(&mut surf.pixmap, lay.viewport, tab, x0, y0, x1, y1, pal, scale);
            } else if draft_clone.is_none() && surf.view_cache.as_ref().is_some_and(|(k, _)| *k == key) {
                let cached = &surf.view_cache.as_ref().unwrap().1;
                copy_viewport_rows(&mut surf.pixmap, cached, lay.viewport);
                if show_canvas_handles {
                    viewport::draw_canvas_handles(&mut surf.pixmap, lay.viewport, tab, pal, scale);
                }
                if let Some(crop) = crop_rect {
                    viewport::render_crop_overlay(&mut surf.pixmap, lay.viewport, tab, crop, pal, scale);
                }
            } else {
                let interactive = studio.drag.is_some();
                if interactive {
                    crate::render::set_low_res_preview(true);
                }
                viewport::render_viewport(
                    &mut surf.pixmap,
                    lay.viewport,
                    tab,
                    draft_clone.as_ref(),
                    None,
                    pal,
                    scale,
                    interactive,
                    true,
                );
                if interactive {
                    crate::render::set_low_res_preview(false);
                }
                if !is_panning && !interactive && draft_clone.is_none() && crop_rect.is_none() {
                    snapshot_viewport(&mut surf.view_cache, key, &surf.pixmap, lay.viewport);
                }
                if show_canvas_handles {
                    viewport::draw_canvas_handles(&mut surf.pixmap, lay.viewport, tab, pal, scale);
                }
                if let Some(crop) = crop_rect {
                    viewport::render_crop_overlay(&mut surf.pixmap, lay.viewport, tab, crop, pal, scale);
                }
            }
            if let Some(ed) = &studio.inline_text {
                let font = crate::render::text::FontSpec::from_parts(
                    &studio.font_family,
                    studio.font_size * tab.zoom,
                    studio.bold,
                    studio.italic,
                );
                let (sx, sy) =
                    viewport::canvas_to_screen(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, ed.pos);
                let col = text_col;
                let vert = studio.text_vertical && !matches!(ed.target, InlineTarget::EditWatermark(_));
                let (tw, th) = if vert {
                    crate::render::text::measure_vertical(&ed.text, &font)
                } else {
                    crate::render::text::measure(&ed.text, &font)
                };
                let line_h = th.max(studio.font_size * tab.zoom);
                let box_w = tw.max(24.0 * scale) + 10.0 * scale;
                let box_h = line_h + 6.0 * scale;
                if let Some(r) = tiny_skia::Rect::from_xywh(sx - 4.0 * scale, sy - 3.0 * scale, box_w, box_h) {
                    let mut pb = tiny_skia::PathBuilder::new();
                    pb.push_rect(r);
                    if let Some(path) = pb.finish() {
                        let mut p = tiny_skia::Paint::default();
                        p.set_color_rgba8(pal.accent[0], pal.accent[1], pal.accent[2], 210);
                        let stroke = tiny_skia::Stroke {
                            width: (1.2 * scale).max(1.0),
                            dash: tiny_skia::StrokeDash::new(vec![4.0 * scale, 3.0 * scale], 0.0),
                            ..Default::default()
                        };
                        surf.pixmap
                            .stroke_path(&path, &p, &stroke, tiny_skia::Transform::identity(), None);
                    }
                }
                if !ed.text.is_empty() {
                    if vert {
                        crate::render::text::draw_vertical(
                            &mut surf.pixmap,
                            crate::editor::Point::new(sx, sy),
                            &ed.text,
                            &font,
                            col,
                            tiny_skia::Transform::identity(),
                        );
                    } else {
                        crate::render::text::draw(
                            &mut surf.pixmap,
                            crate::editor::Point::new(sx, sy),
                            &ed.text,
                            &font,
                            col,
                            tiny_skia::Transform::identity(),
                        );
                    }
                }
                if studio.caret_visible {
                    let caret_rect = if vert {
                        let (cw, _) = crate::render::text::vertical_cell(&font);
                        tiny_skia::Rect::from_xywh(
                            sx + 2.0,
                            sy + if ed.text.is_empty() { 2.0 } else { th },
                            (cw - 4.0).max(10.0),
                            (1.8 * scale).max(1.5),
                        )
                    } else {
                        tiny_skia::Rect::from_xywh(
                            sx + tw + 1.0,
                            sy + 1.0,
                            (1.8 * scale).max(1.5),
                            (line_h - 2.0).max(8.0),
                        )
                    };
                    if let Some(cr) = caret_rect {
                        let mut p = tiny_skia::Paint::default();
                        p.set_color_rgba8(col[0], col[1], col[2], 255);
                        surf.pixmap.fill_rect(cr, &p, tiny_skia::Transform::identity(), None);
                    }
                }
            }
        }
        chrome::render_chrome(&mut surf.pixmap, &lay, studio, dirty);
        convert_rgba_to_bgra(
            surf.pixmap.data(),
            surf.bits as usize,
            w,
            dirty.x,
            dirty.y,
            dirty.w,
            dirty.h,
            4,
        );
        unsafe {
            let _ = BitBlt(
                hdc,
                dirty.x,
                dirty.y,
                dirty.w,
                dirty.h,
                Some(surf.hdc),
                dirty.x,
                dirty.y,
                SRCCOPY,
            );
        }
    }
    unsafe {
        let _ = EndPaint(studio.hwnd, &ps);
    }
    studio.surface = Some(surf);
}

fn is_fast_overlay_kind(kind: &crate::editor::Kind) -> bool {
    !matches!(
        kind,
        crate::editor::Kind::Blur { .. }
            | crate::editor::Kind::Glow { .. }
            | crate::editor::Kind::Pixelate { .. }
            | crate::editor::Kind::Watermark { .. }
    )
}

/// 复用已有缓存缓冲区（尺寸未变时零堆分配），将视口像素快照进缓存槽。
fn snapshot_viewport<K: Copy>(
    slot: &mut Option<(K, Pixmap)>,
    key: K,
    src: &Pixmap,
    v: crate::overlay::geometry::SelRect,
) {
    let vw = v.w.max(1) as u32;
    let vh = v.h.max(1) as u32;
    if let Some((k, pm)) = slot.as_mut()
        && pm.width() == vw
        && pm.height() == vh
    {
        extract_viewport_rows(src, pm, v);
        *k = key;
        return;
    }
    if let Some(mut snap) = Pixmap::new(vw, vh) {
        extract_viewport_rows(src, &mut snap, v);
        *slot = Some((key, snap));
    }
}

fn extract_viewport_rows(src: &Pixmap, dst: &mut Pixmap, v: crate::overlay::geometry::SelRect) {
    let sw = src.width() as usize;
    let dw = dst.width() as usize;
    let rows = (dst.height() as usize).min((src.height() as usize).saturating_sub(v.y.max(0) as usize));
    let copy_bytes = dw.min(sw) * 4;
    let s = src.data();
    let d = dst.data_mut();
    for r in 0..rows {
        let soff = ((v.y.max(0) as usize + r) * sw) * 4;
        let doff = r * dw * 4;
        d[doff..doff + copy_bytes].copy_from_slice(&s[soff..soff + copy_bytes]);
    }
}

fn copy_viewport_rows(dst: &mut Pixmap, src: &Pixmap, v: crate::overlay::geometry::SelRect) {
    let dw = dst.width() as usize;
    let sw = src.width() as usize;
    let rows = (src.height() as usize).min((dst.height() as usize).saturating_sub(v.y.max(0) as usize));
    let copy_bytes = sw.min(dw) * 4;
    let s = src.data();
    let d = dst.data_mut();
    for r in 0..rows {
        let soff = r * sw * 4;
        let doff = ((v.y.max(0) as usize + r) * dw) * 4;
        d[doff..doff + copy_bytes].copy_from_slice(&s[soff..soff + copy_bytes]);
    }
}

pub(super) fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub(super) fn invalidate_rect(hwnd: HWND, r: crate::overlay::geometry::SelRect) {
    let rc = RECT {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    };
    unsafe {
        let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
    }
}
