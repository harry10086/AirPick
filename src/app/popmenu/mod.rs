// SPDX-License-Identifier: GPL-3.0-only
//! 自绘弹出菜单（托盘右键菜单用）：
//! 无边框 + 柔和阴影（替代系统菜单的固定边框）；交互：单击选中高亮、双击执行、
//! Esc/方向键、点击外部关闭。整窗带 UpdateLayeredWindow 一次上屏。
//! 文件分工：`wnd` 窗口创建与消息分发、`draw` 上屏绘制。

mod draw;
mod wnd;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, HBITMAP, HDC};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::overlay::surface::create_dib_surface;

pub(super) const WINDOW_CLASS: PCWSTR = w!("airsnip.popmenu");
/// 单位（未缩放）行高。
pub(super) const ITEM_H: i32 = 28;
/// 文字左右内边距。
pub(super) const PAD_X: i32 = 22;
/// 分隔线占位高度。
pub(super) const SEP_H: i32 = 9;
/// 内容圆角。
pub(super) const CORNER: f32 = 8.0;
/// 菜单最小宽度。
const MIN_W: i32 = 152;

/// 菜单项。
pub struct Item {
    pub id: usize,
    pub text: &'static str,
    /// true 时在本项上方绘制分隔线。
    pub separator_before: bool,
}

/// 弹出菜单运行上下文。
pub(super) struct Ctx {
    pub items: Vec<Item>,
    pub palette: &'static crate::theme::Palette,
    pub scale: f32,
    pub w: i32,
    pub h: i32,
    /// 每项内容区 y（含分隔线占位，已缩放）。
    pub ys: Vec<i32>,
    pub hover: Option<usize>,
    pub result: Option<usize>,
    pub hwnd: HWND,
    pub mem_dc: HDC,
    pub dib_bmp: HBITMAP,
    pub dib_bits: *mut u8,
}

impl Drop for Ctx {
    fn drop(&mut self) {
        unsafe {
            if !self.dib_bmp.0.is_null() {
                let _ = DeleteObject(self.dib_bmp.into());
            }
            if !self.mem_dc.0.is_null() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

/// 弹出菜单并阻塞，返回选择的菜单项 id（托盘菜单用：在光标左上方弹出）。
pub fn popup(owner: HWND, items: Vec<Item>, palette: &'static crate::theme::Palette) -> Option<usize> {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    popup_inner(owner, items, palette, Some((pt.x, pt.y)), true)
}

/// 在指定屏幕坐标 `(anchor_x, anchor_y)` 下方弹出菜单（编辑器汉堡菜单/下拉菜单用）。
pub fn popup_at(
    owner: HWND,
    items: Vec<Item>,
    palette: &'static crate::theme::Palette,
    anchor_x: i32,
    anchor_y: i32,
) -> Option<usize> {
    popup_inner(owner, items, palette, Some((anchor_x, anchor_y)), false)
}

fn popup_inner(
    owner: HWND,
    items: Vec<Item>,
    palette: &'static crate::theme::Palette,
    anchor: Option<(i32, i32)>,
    above_cursor: bool,
) -> Option<usize> {
    let scale = unsafe { GetDpiForWindow(owner) as f32 / 96.0 };
    let item_h = (ITEM_H as f32 * scale) as i32;
    let sep_h = (SEP_H as f32 * scale) as i32;
    let pad_x = (PAD_X as f32 * scale) as i32;
    let pad_y = (4.0 * scale) as i32;

    // 与 draw.rs 使用同一 DirectWrite 字体规格测量宽度，避免文本紧贴边缘或溢出
    let spec = crate::render::text::FontSpec::new(13.0 * scale);
    let mut max_w = 0i32;
    for it in &items {
        if !it.text.is_empty() {
            let (tw, _) = crate::render::text::measure(it.text, &spec);
            max_w = max_w.max(tw.ceil() as i32);
        }
    }
    let w = (max_w + pad_x * 2 + (8.0 * scale) as i32).max((MIN_W as f32 * scale) as i32);
    let mut ys = Vec::with_capacity(items.len());
    let mut y = pad_y;
    for it in &items {
        if it.separator_before {
            y += sep_h;
        }
        ys.push(y);
        y += item_h;
    }
    let h = y + pad_y;

    let (ax, ay) = anchor.unwrap_or((0, 0));
    // 多屏：用锚点/光标所在显示器的工作区，而不是主屏尺寸（否则副屏菜单被夹回主屏）
    let work = crate::app::work_area_at(ax, ay);
    let (x, ypos) = if above_cursor {
        (
            (ax - w + 8).clamp(work.left, (work.right - w).max(work.left)),
            (ay - h + 8).clamp(work.top, (work.bottom - h).max(work.top)),
        )
    } else {
        (
            ax.clamp(work.left + 4, (work.right - w - 4).max(work.left + 4)),
            ay.clamp(work.top + 4, (work.bottom - h - 4).max(work.top + 4)),
        )
    };

    let hwnd = match wnd::create_window(owner, x, ypos, w, h) {
        Ok(h) => h,
        Err(_) => return None,
    };
    let mut ctx = Ctx {
        items,
        palette,
        scale,
        w,
        h,
        ys,
        hover: None,
        result: None,
        hwnd,
        mem_dc: Default::default(),
        dib_bmp: Default::default(),
        dib_bits: std::ptr::null_mut(),
    };
    // 上屏 DIB
    match create_dib_surface(w as u32, h as u32) {
        Ok((dc, bmp, bits)) => {
            ctx.mem_dc = dc;
            ctx.dib_bmp = bmp;
            ctx.dib_bits = bits;
        }
        Err(_) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return None;
        }
    }
    let raw = Box::into_raw(Box::new(ctx));
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    unsafe {
        draw::present(&*raw);
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 != 0 {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    let ctx = unsafe { Box::from_raw(raw) };
    let result = ctx.result;
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    result
}

impl Ctx {
    /// 命中菜单项（内容区外返回 None）。
    pub(super) fn hit_item(&self, x: i32, y: i32) -> Option<usize> {
        let item_h = (ITEM_H as f32 * self.scale) as i32;
        if x < 0 || x >= self.w || y < 0 || y >= self.h {
            return None;
        }
        self.ys.iter().position(|yy| y >= *yy && y < *yy + item_h)
    }

    pub(super) fn close(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}
