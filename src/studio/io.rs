// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器文件与剪贴板输出（STUDIO-1）：
//! 打开本地图片、保存 / 另存为、复制到剪贴板、从剪贴板粘贴为新标签、贴图到屏幕、触发新截图。

use std::path::PathBuf;

use windows::Win32::Foundation::{GlobalFree, LPARAM, WPARAM};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, PostMessageW, WM_COMMAND};

use crate::i18n::StudioKey as K;
use crate::output;

use super::state::Studio;
use super::tab::Tab;

impl Studio {
    pub(super) fn open_file_dialog(&mut self) {
        let Some(path) = crate::app::filedlg::pick_image_file(self.hwnd) else {
            return;
        };
        self.open_path(path);
    }

    pub fn open_path(&mut self, path: PathBuf) {
        let Some(pm) = crate::render::image_asset::load(&path.to_string_lossy()).map(|a| (*a).clone()) else {
            crate::app::message_box(Some(self.hwnd), K::OpenFailed.text(), MB_OK | MB_ICONERROR);
            return;
        };
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| K::UntitledTab.text().to_string());
        self.tabs.push(Tab::from_pixmap(pm, title, Some(path)));
        self.active = self.tabs.len() - 1;
    }

    pub(super) fn paste_as_new_tab(&mut self) {
        let Some(pm) = crate::pin::read_clipboard_image() else {
            self.show_toast(K::ToastNoClipboardImage.text().into());
            return;
        };
        let title = crate::i18n::fill(K::ClipboardTab.text(), &[("n", &self.next_untitled.to_string())]);
        self.next_untitled += 1;
        self.tabs.push(Tab::from_pixmap(pm, title, None));
        self.active = self.tabs.len() - 1;
        self.show_toast(K::ToastPasted.text().into());
    }

    pub(super) fn request_capture(&mut self) {
        self.post_app_cmd(crate::app::IDM_SHOT);
    }

    pub(super) fn request_quick_capture(&mut self) {
        self.post_app_cmd(crate::app::IDM_QUICK_SHOT);
    }

    fn post_app_cmd(&self, id: usize) {
        if !self.main_hwnd.0.is_null() {
            // 先最小化编辑器并稍等窗口收起动画完成，避免编辑器挡在要截取的画面正中间
            if !self.hwnd.0.is_null() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        self.hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE,
                    );
                }
            }
            let main_raw = self.main_hwnd.0 as usize;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(180));
                unsafe {
                    let _ = PostMessageW(
                        Some(windows::Win32::Foundation::HWND(main_raw as *mut _)),
                        WM_COMMAND,
                        WPARAM(id),
                        LPARAM(0),
                    );
                }
            });
        }
    }

    pub(super) fn save_active(&mut self, force_dialog: bool) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let path = if !force_dialog && let Some(p) = tab.path.clone() {
            p
        } else {
            let ext = self.opts.save.last_ext.as_deref().unwrap_or("png").to_string();
            let stem = output::base_name(self.opts.save.name_style);
            let name = format!("{stem}.{ext}");
            let dir = self
                .opts
                .save
                .last_dir
                .as_ref()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(output::default_save_dir);
            let dir = dir.is_dir().then_some(dir);
            let Some(chosen) = crate::app::filedlg::pick_save_file(self.hwnd, dir.as_deref(), &name, &ext) else {
                return;
            };
            if let Some(e) = chosen.extension().and_then(|e| e.to_str()) {
                output::recent::last_save_ext_store(e);
            }
            if let Some(parent) = chosen.parent() {
                output::recent::last_save_dir_store(parent);
            }
            chosen
        };
        let baked = self.tabs[self.active].bake();
        match output::save_file(&baked, &path) {
            Ok(()) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if let Some(fname) = path.file_name() {
                        tab.title = fname.to_string_lossy().into_owned();
                    }
                    tab.path = Some(path);
                    tab.history.mark_saved();
                }
                self.show_toast(K::ToastSaved.text().into());
            }
            Err(e) => {
                crate::app::message_box(Some(self.hwnd), &e, MB_OK | MB_ICONERROR);
            }
        }
    }

    pub(super) fn copy_active(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let baked = tab.bake();
        match output::copy_to_clipboard(&baked) {
            Ok(()) => self.show_toast(K::ToastCopied.text().into()),
            Err(e) => crate::app::message_box(Some(self.hwnd), &e, MB_OK | MB_ICONERROR),
        }
    }

    pub(super) fn pin_active(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let baked = tab.bake();
        let (w, h) = (baked.width(), baked.height());
        let px_total = w as usize * h as usize * 4;
        unsafe {
            let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, 16 + px_total) else {
                return;
            };
            let ptr = GlobalLock(hg);
            if ptr.is_null() {
                let _ = GlobalFree(Some(hg));
                return;
            }
            let hp = ptr as *mut u32;
            *hp = w;
            *hp.add(1) = h;
            let sp = hp.add(2) as *mut i32;
            *sp = 100;
            *sp.add(1) = 100;
            std::ptr::copy_nonoverlapping(baked.data().as_ptr(), (ptr as *mut u8).add(16), px_total);
            let _ = GlobalUnlock(hg);
            let _ = PostMessageW(
                Some(self.main_hwnd),
                crate::app::WM_PIN_FROM_EDITOR,
                WPARAM(hg.0 as usize),
                LPARAM(0),
            );
        }
        self.show_toast(K::ToastPinned.text().into());
    }
}
