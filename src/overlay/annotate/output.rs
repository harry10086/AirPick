// SPDX-License-Identifier: GPL-3.0-only
//! 标注输出入口（OUT-1/OUT-2、PIN-1、M4）：复制 / 保存 / 贴图 / 长截图。
//! 从 `annotate` 拆出，控制单文件规模；状态、工具栏动作与取消见 `super`。

use std::sync::Mutex;

use windows::Win32::Foundation::{GlobalFree, HWND, LPARAM, WPARAM};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, MB_ICONERROR, MB_OK, PostMessageW, SetTimer, WM_APP, WM_CLOSE,
};

use crate::overlay::{geometry::SelRect, surface::crop_pixmap};
use crate::{output, render};

/// 剪贴板写完的回包（`WM_APP + 0x31`，与快速保存的 `WM_QUICK_SAVED`（+0x30）相邻）。
pub(in crate::overlay) const WM_COPY_DONE: u32 = WM_APP + 0x31;

/// 「等回包」超时定时器 ID：避开 tip=2 / cancel_hint=3 / fade=4 / snap_anim=5 /
/// toast=6 / water_preview=7（`wndproc::tests::timer_ids_are_unique` 守门）。
pub(in crate::overlay) const COPY_WAIT_TIMER_ID: usize = 8;

/// 等待回包的最长时间（毫秒）。`CF_DIB` 落锁正常几十毫秒，4K 也远在这之内；
/// 超时后照样关闭，用户不会卡在截图里。
const COPY_WAIT_TIMEOUT_MS: u32 = 3000;

/// 后台线程的结果（静态槽：回包消息只带信号，不塞跨线程字符串指针）。
static COPY_REPLY: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// 覆盖层画布坐标 → 屏幕坐标（物理像素）。
///
/// 覆盖层铺满整个虚拟屏，画布原点在虚拟屏左上角；`SM_XVIRTUALSCREEN` 在
/// 「副屏在左 / 在上」的布局里是负数。三条输出载荷（贴图 / 长截图 / OCR）都要这对
/// 坐标，各写一遍加法迟早漏一个——贴图的 PIN-1 路径就是这么漏掉的（issue #152：
/// 多显示器下贴图不平移，偏出一整块屏幕）。收敛到这里，改一处三处一起对。
pub(in crate::overlay) fn to_screen(sel: SelRect, origin_x: i32, origin_y: i32) -> (i32, i32) {
    (origin_x + sel.x, origin_y + sel.y)
}

impl super::super::Overlay {
    /// 输出用像素图：裁剪选区 → 把标注对象烘焙进结果图 → 若选区带圆角则应用抗锯齿透明圆角裁切（OUT-1/OUT-2）。
    /// 标注坐标是覆盖层坐标系，需按裁剪原点平移到裁剪图坐标。
    pub(in crate::overlay) fn baked_selection(&self, sel: SelRect) -> Option<tiny_skia::Pixmap> {
        let mut cropped = crop_pixmap(&self.original, sel)?;
        render::bake_objects(&mut cropped, self.doc.objects(), (sel.x, sel.y));
        if self.selection_corner >= 0.5 {
            crate::overlay::snap::apply_round_mask(&mut cropped, self.selection_corner);
        }
        Some(cropped)
    }

    /// PIN-1：F3 / 工具栏贴图按钮 → 选区（含标注）跨线程交给主窗口贴图，并关闭覆盖层。
    /// 载荷：GlobalAlloc[u32 w][u32 h][RGBA]，主窗口创建贴图窗口后释放（app/mod.rs WM_PIN_FROM_EDITOR）。
    pub(in crate::overlay) fn on_pin(&mut self) {
        if let Some(sel) = self.selection
            && let Some(cropped) = self.baked_selection(sel)
        {
            let (w, h) = (cropped.width(), cropped.height());
            let px_total = w as usize * h as usize * 4;
            unsafe {
                // 载荷头：u32 w + u32 h + i32 x + i32 y（选区在屏幕上的位置，PIN 定位用）
                let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, 16 + px_total) else {
                    // 分配失败：提示并保留覆盖层（用户可重按 F3 重试，审查 P2-1）
                    crate::app::message_box(
                        None,
                        crate::i18n::OverlayKey::OutputPinAllocFailed.text(),
                        MB_OK | MB_ICONERROR,
                    );
                    return;
                };
                let ptr = GlobalLock(hg);
                if ptr.is_null() {
                    let _ = GlobalFree(Some(hg));
                    crate::app::message_box(
                        None,
                        crate::i18n::OverlayKey::OutputPinLockFailed.text(),
                        MB_OK | MB_ICONERROR,
                    );
                    return;
                }
                let hp = ptr as *mut u32;
                *hp = w;
                *hp.add(1) = h;
                let sp = hp.add(2) as *mut i32;
                // 选区在屏幕上的位置（PIN 定位用，issue #152：必须含虚拟屏原点）
                let (sx, sy) = to_screen(sel, self.capture.origin_x, self.capture.origin_y);
                *sp = sx;
                *sp.add(1) = sy;
                std::ptr::copy_nonoverlapping(cropped.data().as_ptr(), (ptr as *mut u8).add(16), px_total);
                let _ = GlobalUnlock(hg);
                let _ = PostMessageW(
                    Some(self.main_hwnd),
                    crate::app::WM_PIN_FROM_EDITOR,
                    WPARAM(hg.0 as usize),
                    LPARAM(0),
                );
            }
        }
        if self.auto_copy
            && let Some(sel) = self.selection
            && let Some(pm) = self.baked_selection(sel)
        {
            std::thread::spawn(move || {
                let _ = output::copy_to_clipboard(&pm);
            });
        }
        // 与复制/保存一致：贴图即完成，关闭覆盖层
        self.cancelled = false;
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// 后台自动复制当前选区（含标注）到系统剪贴板（不阻塞交互）。
    pub(in crate::overlay) fn auto_copy_selection(&self) {
        if !self.auto_copy {
            return;
        }
        if let Some(sel) = self.selection
            && let Some(pm) = self.baked_selection(sel)
        {
            std::thread::spawn(move || {
                let _ = output::copy_to_clipboard(&pm);
            });
        }
    }

    /// STUDIO-1：E 键 / 编辑器入口 → 保留原始底图与可编辑矢量标注并关闭覆盖层，无缝送入独立图形编辑器。
    pub(in crate::overlay) fn on_studio(&mut self) {
        if self.text_edit.is_some() {
            self.commit_text();
        }
        let Some(sel) = self.selection else {
            return;
        };
        // 立刻隐藏覆盖层窗口，避免裁剪与关闭窗口期间在屏幕上闪现快捷工具条或暗遮罩
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                self.hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
        if self.auto_copy
            && let Some(baked) = self.baked_selection(sel)
        {
            std::thread::spawn(move || {
                let _ = output::copy_to_clipboard(&baked);
            });
        }
        let Some(mut base) = crop_pixmap(&self.original, sel) else {
            return;
        };
        if self.selection_corner >= 0.5 {
            crate::overlay::snap::apply_round_mask(&mut base, self.selection_corner);
        }
        let mut objects = self.doc.objects().to_vec();
        let (dx, dy) = (-sel.x as f32, -sel.y as f32);
        for obj in &mut objects {
            obj.kind.translate(dx, dy);
        }
        self.studio_output = Some((base, objects));
        self.cancelled = false;
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// 长截图（M4，LNG-1）：记录屏幕坐标选区与圆角半径并关闭覆盖层，由 app 线程启动拼接。
    pub(in crate::overlay) fn on_longshot(&mut self) {
        if let Some(sel) = self.selection {
            let (x, y) = to_screen(sel, self.capture.origin_x, self.capture.origin_y);
            self.viewport = Some(((x, y, sel.w as u32, sel.h as u32), self.selection_corner));
            self.cancelled = false;
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Enter / Ctrl+C：复制到剪贴板并关闭（OUT-1）。
    ///
    /// **不能 spawn 完就关**：剪贴板写入是异步的，覆盖层一消失用户就能去按 `Ctrl+V`，
    /// 而那时剪贴板里还是**上一次**的内容。`output::copy_to_clipboard` 现在保证
    /// 「返回时 `CF_DIB` 已可用」（PNG 编码挪到了 DIB 之后），所以这里等它回包再关，
    /// 覆盖层最多多停留几十毫秒。
    pub(in crate::overlay) fn on_copy(&mut self) {
        let Some(sel) = self.selection else {
            self.cancelled = false;
            self.close();
            return;
        };
        // 在途期间连按 Enter / Ctrl+C 不再重复触发（否则会多次写剪贴板）
        if self.copy_pending {
            return;
        }
        let Some(cropped) = self.baked_selection(sel) else {
            return;
        };
        self.copy_pending = true;
        let hwnd = self.hwnd.0 as usize;
        std::thread::spawn(move || {
            let result = output::copy_to_clipboard(&cropped);
            if let Ok(mut g) = self::COPY_REPLY.lock() {
                *g = Some(result);
            }
            // **无论成败都回包**：失败不回包会让覆盖层一直等到超时
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_COPY_DONE, WPARAM(0), LPARAM(0));
            }
        });
        // 兜底超时：回包消息万一丢了（线程崩溃 / 句柄失效）也要能退出截图
        unsafe {
            SetTimer(Some(self.hwnd), COPY_WAIT_TIMER_ID, COPY_WAIT_TIMEOUT_MS, None);
        }
    }

    /// 剪贴板写完的回包（`WM_COPY_DONE`）：收定时器 → 报错（若有）→ 关闭覆盖层。
    pub(in crate::overlay) fn on_copy_done(&mut self) {
        if !self.copy_pending {
            return; // 超时分支已经收过尾了
        }
        self.copy_pending = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), COPY_WAIT_TIMER_ID);
        }
        let reply = self::COPY_REPLY.lock().ok().and_then(|mut g| g.take());
        if let Some(Err(e)) = reply {
            // 错误框挂主窗口：原先 owner 为 None 会弹一个无主窗口（不置前、关不掉）
            crate::app::message_box(
                crate::app::main_window(),
                &crate::i18n::fill(
                    crate::i18n::OverlayKey::OutputCopyFailed.text(),
                    &[("e", &e.to_string())],
                ),
                MB_OK | MB_ICONERROR,
            );
        }
        self.cancelled = false;
        self.close();
    }

    /// 等回包超时（`WM_TIMER`）：强制收尾，否则没回包时用户卡在截图里出不去。
    pub(in crate::overlay) fn on_copy_wait_timeout(&mut self) {
        if !self.copy_pending {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), COPY_WAIT_TIMER_ID);
        }
        self.copy_pending = false;
        if let Ok(mut g) = self::COPY_REPLY.lock() {
            *g = None;
        }
        self.cancelled = false;
        self.close();
    }

    /// Ctrl+S / 工具栏保存按钮：弹原生另存为对话框，按所选格式保存（OUT-2）。
    /// 用户取消时保留覆盖层（可继续标注），不算截图完成。
    pub(in crate::overlay) fn on_save(&mut self) {
        let Some(sel) = self.selection else {
            return;
        };
        // 预填文件名：优先用快速保存的文件名模板（OUT-2 / ADR 0041，只取文件名段），
        // 没配置时回退到遗留命名模板；格式用上次保存的（首次为 PNG）
        let ext = self.save.last_ext.as_deref().unwrap_or("png").to_string();
        let name = match self.save.name_template.as_deref() {
            Some(t) => crate::output::quick::file_stem(t, &crate::output::quick::TimeParts::now()),
            None => output::base_name(self.save.name_style),
        };
        let name = format!("{name}.{ext}");
        // 初始目录：上次保存过的目录优先（OUT-2），否则默认截图目录；
        // 都不存在时传 None，交给系统自己记住的位置。
        let dir = self
            .save
            .last_dir
            .as_ref()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(output::default_save_dir);
        let dir = dir.is_dir().then_some(dir);
        let chosen = crate::app::filedlg::pick_save_file(self.hwnd, dir.as_deref(), &name, &ext);
        // 对话框盖在覆盖层之上：关闭后整屏重绘，否则留下对话框残影
        let (vw, vh) = (self.display.width() as i32, self.display.height() as i32);
        self.repaint(SelRect {
            x: 0,
            y: 0,
            w: vw,
            h: vh,
        });
        let Some(path) = chosen else {
            return;
        };
        // 记住本次格式与目录：下次打开对话框时默认选中/定位（OUT-2）
        if let Some(e) = path.extension().and_then(|e| e.to_str()) {
            crate::output::recent::last_save_ext_store(e);
        }
        if let Some(parent) = path.parent() {
            crate::output::recent::last_save_dir_store(parent);
        }
        let Some(cropped) = self.baked_selection(sel) else {
            return;
        };
        std::thread::spawn(move || {
            if let Err(e) = output::save_file(&cropped, &path) {
                // 保存失败必须提示：静默吞掉会让用户以为截图已保存（OUT-2）
                crate::app::message_box(
                    None,
                    &crate::i18n::fill(
                        crate::i18n::OverlayKey::OutputSaveFailed.text(),
                        &[("e", &e.to_string())],
                    ),
                    MB_OK | MB_ICONERROR,
                );
            }
        });
        self.cancelled = false;
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(x: i32, y: i32) -> SelRect {
        SelRect { x, y, w: 10, h: 10 }
    }

    /// 画布原点在虚拟屏左上角：主屏在左上时恒等，副屏为负时必须整体平移。
    /// 贴图漏掉这一步就是 issue #152 第 1 点（多显示器下贴图不平移）。
    #[test]
    fn to_screen_adds_virtual_screen_origin() {
        assert_eq!(to_screen(sel(100, 200), 0, 0), (100, 200), "单屏恒等");
        assert_eq!(
            to_screen(sel(100, 200), -1920, 0),
            (-1820, 200),
            "副屏在左侧（虚拟屏原点为负）时必须平移"
        );
        assert_eq!(to_screen(sel(0, 0), 1920, -200), (1920, -200), "原点在左上以外同样生效");
    }
}
