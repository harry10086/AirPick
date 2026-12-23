// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器窗口过程（STUDIO-1）：路由鼠标、键盘、滚轮、缩放、关闭确认与跨线程新标签消息。

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::layout::Cmd;
use super::state::Studio;
use super::{TIMER_CARET, TIMER_TOAST, WM_STUDIO_ADD_TAB, window};

pub(super) unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                let fx = GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
                let fy = GetSystemMetrics(SM_CYFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
                params.rgrc[0].left += fx;
                params.rgrc[0].top += fy;
                params.rgrc[0].right -= fx;
                params.rgrc[0].bottom -= fy;
            }
        }
        return LRESULT(0);
    }
    let Some(studio) = (unsafe { studio_from(hwnd) }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    match msg {
        WM_NCHITTEST => nchittest(studio, hwnd, lparam),
        WM_PAINT => {
            window::paint(studio);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            if wparam.0 != SIZE_MINIMIZED as usize {
                let (w, h) = mouse_xy(lparam);
                if w > 0 && h > 0 {
                    (studio.client_w, studio.client_h) = (w, h);
                    window::invalidate(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = (760.0 * studio.scale) as i32;
            mmi.ptMinTrackSize.y = (480.0 * studio.scale) as i32;
            LRESULT(0)
        }
        WM_STUDIO_ADD_TAB => {
            studio.absorb_pending_tabs();
            let minimized = wparam.0 != 0;
            unsafe {
                if minimized {
                    let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                } else {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_DROPFILES => {
            handle_drop_files(studio, wparam);
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_TOAST => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TOAST);
            }
            studio.toast = None;
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_CARET => {
            if studio.inline_text.is_some() {
                studio.caret_visible = !studio.caret_visible;
                window::invalidate_rect(hwnd, studio.layout().viewport);
            } else {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_CARET);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_xy(lparam);
            unsafe {
                let _ = SetCapture(hwnd);
            }
            studio.on_lbutton_down(x, y, key_down(VK_SHIFT.0 as i32));
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = mouse_xy(lparam);
            studio.on_lbutton_dblclk(x, y);
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_MBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = mouse_xy(lparam);
            unsafe {
                let _ = SetCapture(hwnd);
            }
            studio.on_mbutton_down(x, y);
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            use super::interact::MoveDirty;
            let (x, y) = mouse_xy(lparam);
            match studio.on_mouse_move(x, y, key_down(VK_SHIFT.0 as i32)) {
                MoveDirty::None => {}
                MoveDirty::StatusOnly => window::invalidate_rect(hwnd, studio.layout().status_bar),
                MoveDirty::ChromeAndTip => {
                    let lay = studio.layout();
                    let top_h = lay.viewport.y + (38.0 * studio.scale) as i32;
                    window::invalidate_rect(
                        hwnd,
                        crate::overlay::geometry::SelRect {
                            x: 0,
                            y: 0,
                            w: lay.row1.w,
                            h: top_h,
                        },
                    );
                }
                MoveDirty::ViewportAndStatus => {
                    let lay = studio.layout();
                    window::invalidate_rect(hwnd, lay.viewport);
                    window::invalidate_rect(hwnd, lay.status_bar);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            studio.on_button_up();
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let (sx, sy) = screen_to_client_xy(hwnd, lparam);
            studio.on_wheel(
                sx,
                sy,
                delta,
                key_down(VK_CONTROL.0 as i32),
                key_down(VK_SHIFT.0 as i32),
            );
            window::invalidate(hwnd);
            LRESULT(0)
        }
        // 原生横向滚轮 / 触控板双指左右滑 / 驱动映射的 Shift+滚轮（正值=向右滚，故取反）
        WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let (sx, sy) = screen_to_client_xy(hwnd, lparam);
            studio.on_wheel(sx, sy, delta.saturating_neg(), false, true);
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut pt = windows::Win32::Foundation::POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                }
                let cursor_id = studio.cursor_id_at(pt.x, pt.y);
                unsafe {
                    if let Ok(c) = LoadCursorW(None, cursor_id) {
                        SetCursor(Some(c));
                    }
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION => {
            studio.sync_ime_pos();
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && studio.on_char(ch)
            {
                window::invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            handle_keydown(studio, hwnd, wparam.0 as u32);
            window::invalidate(hwnd);
            LRESULT(0)
        }
        WM_KEYUP => {
            if wparam.0 as u32 == 0x20 {
                studio.space_down = false;
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            studio.commit_inline_text();
            if confirm_close_all(studio) {
                let quit_app = super::take_exit_after_close();
                let main_hwnd = studio.main_hwnd;
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                if quit_app && !main_hwnd.0.is_null() {
                    unsafe {
                        let _ = PostMessageW(Some(main_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            } else {
                super::clear_exit_after_close();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_keydown(studio: &mut Studio, hwnd: HWND, vk: u32) {
    let ctrl = key_down(VK_CONTROL.0 as i32);
    if studio.on_inline_text_key(vk, ctrl) {
        return;
    }
    let shift = key_down(VK_SHIFT.0 as i32);
    match vk {
        0x20 => studio.space_down = true,
        0x5A if ctrl && shift => studio.execute(Cmd::Redo),
        0x5A if ctrl => studio.execute(Cmd::Undo),
        0x59 if ctrl => studio.execute(Cmd::Redo),
        0x53 if ctrl && shift => studio.execute(Cmd::SaveAs),
        0x53 if ctrl => studio.execute(Cmd::Save),
        0x4F if ctrl => studio.execute(Cmd::OpenFile),
        0x4E if ctrl => studio.execute(Cmd::NewBlank),
        0x43 if ctrl => studio.execute(Cmd::Copy),
        0x56 if ctrl && shift => studio.execute(Cmd::PasteTab),
        0x56 if ctrl => studio.paste_image_layer(),
        0x57 if ctrl => {
            let idx = studio.active;
            studio.close_tab(idx);
        }
        0x09 if ctrl && !studio.tabs.is_empty() => {
            studio.active = (studio.active + 1) % studio.tabs.len();
        }
        0x30 | 0x60 if ctrl => studio.execute(Cmd::ZoomFit),
        0x31 | 0x61 if ctrl => studio.execute(Cmd::ZoomReset),
        0xBB | 0x6B if ctrl => studio.execute(Cmd::ZoomIn),
        0xBD | 0x6D if ctrl => studio.execute(Cmd::ZoomOut),
        0x72 => studio.execute(Cmd::Pin), // F3
        0x2E | 0x08 => {
            studio.delete_selected();
        }
        0x0D if studio.crop_rect.is_some() => {
            studio.apply_crop();
        }
        0x1B => {
            studio.crop_rect = None;
            studio.extra_tool = super::state::ExtraTool::None;
            studio.sub_panel = super::state::SubPanel::Auto;
            if let Some(t) = studio.active_tab_mut() {
                t.selected = None;
            }
            studio.mode = crate::editor::Mode::Move;
        }
        0x56 if !ctrl => studio.execute(Cmd::Move), // V 回到指针
        _ => {
            let _ = hwnd;
        }
    }
}

fn confirm_close_all(studio: &mut Studio) -> bool {
    let mut i = 0;
    while i < studio.tabs.len() {
        if studio.tabs[i].is_dirty() {
            studio.active = i;
            let ans = super::draw_ops::ask_unsaved(studio.hwnd, &studio.tabs[i].title);
            if ans == IDCANCEL {
                return false;
            }
            if ans == IDYES {
                studio.execute(Cmd::Save);
                if studio.tabs[i].is_dirty() {
                    return false;
                }
            }
        }
        i += 1;
    }
    true
}

unsafe fn studio_from<'a>(hwnd: HWND) -> Option<&'a mut Studio> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Studio;
    unsafe { ptr.as_mut() }
}

fn mouse_xy(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn screen_to_client_xy(hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let mut pt = windows::Win32::Foundation::POINT {
        x: (lparam.0 & 0xFFFF) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

fn nchittest(studio: &Studio, hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let (cx, cy) = screen_to_client_xy(hwnd, lparam);
    let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
    if !zoomed {
        let b = (6.0 * studio.scale).round() as i32;
        let (w, h) = (studio.client_w, studio.client_h);
        let (l, r, t, bt) = (cx < b, cx >= w - b, cy < b, cy >= h - b);
        let edge = match (l, r, t, bt) {
            (true, _, true, _) => Some(HTTOPLEFT),
            (_, true, true, _) => Some(HTTOPRIGHT),
            (true, _, _, true) => Some(HTBOTTOMLEFT),
            (_, true, _, true) => Some(HTBOTTOMRIGHT),
            (true, _, _, _) => Some(HTLEFT),
            (_, true, _, _) => Some(HTRIGHT),
            (_, _, true, _) => Some(HTTOP),
            (_, _, _, true) => Some(HTBOTTOM),
            _ => None,
        };
        if let Some(code) = edge {
            return LRESULT(code as isize);
        }
    }
    let lay = studio.layout();
    if cy < lay.tab_bar.y + lay.tab_bar.h && lay.hit_test(cx, cy).is_none() {
        return LRESULT(HTCAPTION as isize);
    }
    LRESULT(HTCLIENT as isize)
}

fn handle_drop_files(studio: &mut Studio, wparam: WPARAM) {
    use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
    let hdrop = HDROP(wparam.0 as *mut _);
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = DragQueryFileW(hdrop, i, Some(&mut buf));
            if got > 0 {
                let s = String::from_utf16_lossy(&buf[..got as usize]);
                studio.open_path(std::path::PathBuf::from(s));
            }
        }
        DragFinish(hdrop);
    }
}

fn key_down(vk: i32) -> bool {
    unsafe { (GetKeyState(vk) as u16 & 0x8000) != 0 }
}
