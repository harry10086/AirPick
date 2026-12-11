// SPDX-License-Identifier: GPL-3.0-only
//! 独立多标签图形编辑器（STUDIO-1）：
//! - 单例独立 UI 线程运行，关闭窗口后完整释放内存（保持待机 0% CPU 与 ≤ 15 MB 红线）；
//! - 窗口已打开时，截图 / 长截图 / 托盘再次送图通过 `WM_STUDIO_ADD_TAB` 追加为新标签页并置前；
//! - 100% 复用 `editor` 矢量模型与 `render` 纯 CPU 渲染管线。

mod chrome;
mod commands;
mod draw_ops;
mod effects;
mod history;
mod interact;
mod io;
mod layout;
mod menus;
mod ops;
mod state;
mod tab;
mod tabs_ui;
mod tooltip;
mod viewport;
mod window;
mod wndproc;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::editor::{Object, SOLID_COUNT};
use crate::settings::{SavePrefs, UiScale};
use crate::theme::Palette;

/// 编辑器窗口类名。
pub(super) const WINDOW_CLASS: windows::core::PCWSTR = windows::core::w!("airsnip.studio");

/// 向已打开的编辑器窗口投递新标签页（数据存于 `PENDING_TABS` 队列）。
pub(super) const WM_STUDIO_ADD_TAB: u32 = WM_APP + 0x40;

/// 轻提示自动清除定时器 ID。
pub(super) const TIMER_TOAST: usize = 0x7C01;
/// 文本输入态光标闪烁定时器 ID（仅编辑文本时启用，退出立即 KillTimer，保持待机 0% CPU）。
pub(super) const TIMER_CARET: usize = 0x7C02;

/// 编辑器启动参数（由主线程 / 覆盖层快照传入）。
#[derive(Clone)]
pub struct StudioOpts {
    pub palette: &'static Palette,
    pub ui_scale: UiScale,
    pub colors: [[u8; 4]; SOLID_COUNT],
    pub save: SavePrefs,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static STUDIO_HWND: AtomicUsize = AtomicUsize::new(0);
static EXIT_AFTER_CLOSE: AtomicBool = AtomicBool::new(false);
static PENDING_TABS: Mutex<Vec<(Pixmap, Vec<Object>, String)>> = Mutex::new(Vec::new());

/// 打开图形编辑器（若已打开则置前；首次打开时创建一张空白画布）。
pub fn open(hinstance: HINSTANCE, main_hwnd: HWND, opts: StudioOpts) {
    if RUNNING.load(Ordering::Acquire) {
        focus_existing();
        return;
    }
    spawn_window(hinstance, main_hwnd, opts, None, false);
}

/// 打开图形编辑器并导入一张图片为新标签页；若窗口已存在，直接追加标签页并置前。
pub fn open_with_image(hinstance: HINSTANCE, main_hwnd: HWND, opts: StudioOpts, pixmap: Pixmap, title: String) {
    open_with_doc_ex(hinstance, main_hwnd, opts, pixmap, Vec::new(), title, false);
}

/// 打开图形编辑器并导入底图 + 可编辑矢量标注列表（快捷编辑 / 贴图编辑 / 白板无缝衔接）。
pub fn open_with_doc(
    hinstance: HINSTANCE,
    main_hwnd: HWND,
    opts: StudioOpts,
    pixmap: Pixmap,
    objects: Vec<Object>,
    title: String,
) {
    open_with_doc_ex(hinstance, main_hwnd, opts, pixmap, objects, title, false);
}

/// 打开图形编辑器并导入底图 + 可编辑矢量标注；`minimized == true` 时最小化到任务栏、不抢占焦点。
pub fn open_with_doc_ex(
    hinstance: HINSTANCE,
    main_hwnd: HWND,
    opts: StudioOpts,
    pixmap: Pixmap,
    objects: Vec<Object>,
    title: String,
    minimized: bool,
) {
    if let Ok(mut q) = PENDING_TABS.lock() {
        q.push((pixmap, objects, title));
    }
    if RUNNING.load(Ordering::Acquire) {
        let raw = STUDIO_HWND.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut _);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_STUDIO_ADD_TAB, WPARAM(usize::from(minimized)), LPARAM(0));
            }
            return;
        }
    }
    spawn_window(hinstance, main_hwnd, opts, None, minimized);
}

/// 取出全部待导入的标签页（窗口初始化或收到 `WM_STUDIO_ADD_TAB` 时调用）。
pub(super) fn take_pending_tabs() -> Vec<(Pixmap, Vec<Object>, String)> {
    PENDING_TABS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

pub(super) fn register_hwnd(hwnd: HWND) {
    STUDIO_HWND.store(hwnd.0 as usize, Ordering::Release);
}

pub(super) fn clear_running() {
    STUDIO_HWND.store(0, Ordering::Release);
    RUNNING.store(false, Ordering::Release);
    EXIT_AFTER_CLOSE.store(false, Ordering::Release);
}

/// 托盘请求退出程序时调用：若图形编辑器已打开，先置前并向其发 `WM_CLOSE` 触发未保存确认；
/// 返回 `true` 表示交由编辑器确认后再退出主程序，`false` 表示编辑器未打开可直接退出。
pub fn request_close_for_exit() -> bool {
    if !RUNNING.load(Ordering::Acquire) {
        return false;
    }
    let raw = STUDIO_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return false;
    }
    EXIT_AFTER_CLOSE.store(true, Ordering::Release);
    let hwnd = HWND(raw as *mut _);
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
        };
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    true
}

pub(super) fn take_exit_after_close() -> bool {
    EXIT_AFTER_CLOSE.swap(false, Ordering::AcqRel)
}

pub(super) fn clear_exit_after_close() {
    EXIT_AFTER_CLOSE.store(false, Ordering::Release);
}

fn focus_existing() {
    let raw = STUDIO_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut _);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_STUDIO_ADD_TAB, WPARAM(0), LPARAM(0));
    }
}

fn spawn_window(
    hinstance: HINSTANCE,
    main_hwnd: HWND,
    opts: StudioOpts,
    initial: Option<(Pixmap, Vec<Object>, String)>,
    minimized: bool,
) {
    if RUNNING.swap(true, Ordering::AcqRel) {
        if let Some(item) = initial
            && let Ok(mut q) = PENDING_TABS.lock()
        {
            q.push(item);
        }
        focus_existing();
        return;
    }
    if let Some(item) = initial
        && let Ok(mut q) = PENDING_TABS.lock()
    {
        q.push(item);
    }
    let hi = hinstance.0 as usize;
    let mh = main_hwnd.0 as usize;
    std::thread::spawn(move || {
        window::run(HINSTANCE(hi as *mut _), HWND(mh as *mut _), opts, minimized);
        clear_running();
    });
}
