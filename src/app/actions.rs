// SPDX-License-Identifier: GPL-3.0-only
//! `App` 消息处理器（SYS-3/7、OUT-2、PIN-1、ADR 0028）：截图、设置面板、配置应用等。
//! 从 `mod.rs` 拆出，控制单文件规模；入口 `run` 与窗口过程见 `super` 与 `super::wndproc`。

use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK, PostMessageW};

use crate::settings::Config;

use super::{App, ID_HOTKEY_PIN, OVERLAY_RUNNING, WM_OVERLAY_DONE, message_box};

impl App {
    /// 快捷截图（默认 F1）：框选后停留在快捷编辑覆盖层，不自动跳进编辑器。
    pub fn start_capture(&self) {
        self.start_quick_capture();
    }

    /// 快捷截图（默认 F1）：框选后停留在快捷编辑覆盖层。
    pub fn start_quick_capture(&self) {
        self.start_capture_with(false);
    }

    /// 编辑器截图（默认 F2）：框选松手直接进入图形编辑器（不闪现快捷工具条）。
    pub fn start_studio_capture(&self) {
        self.start_capture_with(true);
    }

    fn start_capture_with(&self, auto_open_studio: bool) {
        // 互斥：覆盖层已在运行时不再进入（F1 连按与鼠标截图键都会走到这里，
        // 重入等于再抓一份全屏位图、再弹一个覆盖层）
        if OVERLAY_RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
        crate::perf::mark_capture_start();
        let hinstance = self.hinstance.0 as usize;
        let main_hwnd = self.hwnd.0 as usize; // HWND 非 Send，跨线程传原生值
        let max_height = self.config.longshot_max_height;
        // 截图期间撤销贴图全局热键：F3 在覆盖层内走「贴选区」（PIN-1），
        // 否则 WM_HOTKEY 与覆盖层 WM_KEYDOWN 同时收到 F3 会双重触发（一次贴选区一次贴剪贴板）。
        let _ = unsafe { UnregisterHotKey(Some(self.hwnd), ID_HOTKEY_PIN) };
        // 工具切换键配置 + 默认工具（记住上次使用，M3）
        let opts = crate::overlay::OverlayOpts {
            palette: crate::theme::palette(crate::theme::resolve(self.config.theme)),
            tool_keys: self.config.tool_keys.clone(),
            longshot_key: self.config.hotkey.longshot_key,
            studio_key: self.config.hotkey.studio_key,
            ocr_key: self.config.hotkey.ocr_key,
            // 快速选区键（ADR 0040，默认 F / R）：全屏 / 上次区域
            fullscreen_key: self.config.hotkey.fullscreen_key,
            last_area_key: self.config.hotkey.last_area_key,
            // 保存 / 快速保存键（OUT-2 / ADR 0041，默认 Ctrl+S / Alt+S）
            save_key: self.config.hotkey.save_key,
            save_modifiers: self.config.hotkey.save_modifiers,
            quick_save_key: self.config.hotkey.quick_save_key,
            quick_save_modifiers: self.config.hotkey.quick_save_modifiers,
            // 快速保存配置（模板 / 格式 / 同名策略 / 通知与剪贴板开关）
            quick_save: self.config.quick_save.clone(),
            visibility: self.config.toolbar.clone(),
            confirm_cancel: self.config.confirm_cancel,
            // 贴图键（覆盖层内贴选区，默认 F3；ADR 0019：可改为鼠标键）
            pin_key: self.config.hotkey.pin_key,
            // 再次截图键（issue #118，默认 Shift+F1）：截图期间当前画面作新底图
            recapture_key: self.config.hotkey.recapture_key,
            recapture_modifiers: self.config.hotkey.recapture_modifiers,
            double_click: self.config.double_click_action,
            auto_open_studio,
            auto_copy: self.config.auto_copy_on_capture,
            // 窗口吸附（CAP-6 / ADR 0037，issue #62）：0.12 新增，默认开
            window_snap: self.config.window_snap,
            control_snap: self.config.control_snap,
            color_picker: self.config.color_picker,
            // 色块颜色（EDT-7，issue #73 后续）：可逐个双击改写
            colors: self.config.swatch_colors,
            // 上次选中的色块（含渐变）：下次截图沿用（EDT-19）
            color_index: self.config.color_index,
            // 当前线型（EDT-18，issue #168）：来自配置，缺省为实线
            line_style: self.config.line_style,
            // 新建徽标的形态（EDT-20，issue #186）：来自配置，缺省为自动编号
            badge_mark: self.config.badge_mark,
            picker_format: self.config.picker_format,
            // 命名模板与上次保存格式/目录（OUT-2）：保存对话框预填文件名与初始位置
            save: crate::settings::SavePrefs {
                name_style: self.config.name_style,
                // 另存为对话框的文件名也从快速保存模板预填（OUT-2 / ADR 0041）
                name_template: Some(self.config.quick_save.name_or_default()),
                last_ext: self.config.last_save_ext.clone(),
                last_dir: self.config.last_save_dir.clone(),
            },
            // 覆盖层界面缩放（CAP-5）：随配置快照传入覆盖层线程
            ui_scale: self.config.ui_scale,
            // 普通截图非贴图编辑（ADR 0028）
            pin_edit: None,
        };
        // 长截图完成后也要弹同一个对话框（「另存为」入口）
        let longshot_save = opts.save.clone();
        let studio_opts = self.studio_opts();
        let studio_min = auto_open_studio && self.config.auto_open_studio_minimized;
        let include_cursor = self.config.capture_cursor;
        let ui_scale = opts.ui_scale;
        let palette = opts.palette;
        std::thread::spawn(move || {
            let hinstance = HINSTANCE(hinstance as *mut _);
            let main_hwnd = HWND(main_hwnd as *mut _);
            match crate::capture::capture_virtual_screen() {
                Ok(mut screen) => {
                    if include_cursor {
                        crate::capture::overlay_cursor(&mut screen);
                    }
                    let result = crate::overlay::run(screen, opts, hinstance, main_hwnd);
                    // M4：工具栏长截图按钮 / 长截图键返回视口选区，进入长截图拼接。
                    match result {
                        crate::overlay::OverlayResult::Viewport((x, y, w, h), corner) => {
                            if let Some(pixmap) = crate::longshot::run(
                                x,
                                y,
                                w,
                                h,
                                corner,
                                hinstance,
                                max_height,
                                palette,
                                ui_scale,
                                longshot_save,
                            ) {
                                let title = crate::i18n::fill(
                                    crate::i18n::StudioKey::CaptureTab.text(),
                                    &[("n", &crate::output::timestamped_filename("png"))],
                                );
                                crate::studio::open_with_doc(
                                    hinstance,
                                    main_hwnd,
                                    studio_opts,
                                    pixmap,
                                    Vec::new(),
                                    title,
                                );
                            }
                        }
                        crate::overlay::OverlayResult::Studio(pixmap, objects) => {
                            let title = crate::i18n::fill(
                                crate::i18n::StudioKey::CaptureTab.text(),
                                &[("n", &crate::output::timestamped_filename("png"))],
                            );
                            crate::studio::open_with_doc_ex(
                                hinstance,
                                main_hwnd,
                                studio_opts,
                                pixmap,
                                objects,
                                title,
                                studio_min,
                            );
                        }
                        _ => {}
                    }
                }
                Err(e) => message_box(
                    None,
                    &crate::i18n::fill(crate::i18n::AppKey::CaptureFailed.text(), &[("e", &e)]),
                    MB_OK | MB_ICONERROR,
                ),
            }
            OVERLAY_RUNNING.store(false, Ordering::Release);
            // 通知主线程重注册贴图热键（截图已结束）
            let _ = unsafe { PostMessageW(Some(main_hwnd), WM_OVERLAY_DONE, WPARAM(0), LPARAM(0)) };
        });
    }

    /// 构造图形编辑器启动参数快照（STUDIO-1）。
    pub fn studio_opts(&self) -> crate::studio::StudioOpts {
        crate::studio::StudioOpts {
            palette: crate::theme::palette(crate::theme::resolve(self.config.theme)),
            ui_scale: self.config.ui_scale,
            colors: self.config.swatch_colors,
            save: crate::settings::SavePrefs {
                name_style: self.config.name_style,
                name_template: Some(self.config.quick_save.name_or_default()),
                last_ext: self.config.last_save_ext.clone(),
                last_dir: self.config.last_save_dir.clone(),
            },
        }
    }

    /// 打开独立图形编辑器（STUDIO-1）。
    pub fn open_studio(&self) {
        crate::studio::open(self.hinstance, self.hwnd, self.studio_opts());
    }

    /// 打开全屏屏幕白板（WB-1）。
    pub fn open_whiteboard(&self) {
        let opts = crate::whiteboard::WhiteboardOpts {
            palette: crate::theme::palette(crate::theme::resolve(self.config.theme)),
            ui_scale: self.config.ui_scale,
            colors: self.config.swatch_colors,
            studio_opts: self.studio_opts(),
        };
        crate::whiteboard::open(self.hinstance, self.hwnd, opts);
    }

    pub fn not_yet(&self, feature: &str, milestone: &str) {
        let text = crate::i18n::fill(
            crate::i18n::AppKey::NotImplemented.text(),
            &[("feature", feature), ("milestone", milestone)],
        );
        message_box(Some(self.hwnd), &text, MB_OK | MB_ICONINFORMATION);
    }

    /// 打开设置面板（M3）：主线程模态运行，防重入。
    /// 已打开时（面板最小化或只是被其他窗口遮住，再点托盘）不重开，只把它还原并置前。
    pub fn open_settings(&mut self) {
        if self.settings_open {
            crate::settings::panel::focus_existing();
            return;
        }
        self.settings_open = true;
        crate::settings::panel::run(self);
        self.settings_open = false;
    }

    /// 应用设置面板的工作副本：写回配置、保存、重注册热键。
    pub fn apply_panel_config(&mut self, cfg: &Config) {
        // 保存格式与目录是运行时记忆（面板里没有对应设置项），不能被面板的旧副本覆盖（OUT-2）
        let last_save_ext = self.config.last_save_ext.clone();
        let last_save_dir = self.config.last_save_dir.clone();
        self.config = cfg.clone();
        self.config.last_save_ext = last_save_ext;
        self.config.last_save_dir = last_save_dir;
        self.config.save();
        self.register_hotkeys();
        // 托盘 tooltip 是建图标时写进 `NOTIFYICONDATA` 的（菜单每次点击重建，不用管）：
        // 改语言后要重设一次，否则切了语言、tooltip 还是旧文案。NIM_ADD 对已存在项是原地更新。
        self.ensure_tray();
        // 贴图内边框快捷键（M2b）：立即下发给贴图窗口（含已存在的）
        crate::pin::set_border_key(cfg.hotkey.border_key, cfg.hotkey.border_modifiers);
    }

    /// 贴图边框开关（贴图窗口内快捷键 → 本消息触发）：
    /// 切全部贴图的边框显示，并把新状态写入默认配置（后续新贴图跟随）。
    pub fn toggle_pin_border(&self) {
        let next = crate::pin::toggle_border();
        if let Some(next) = next {
            let mut cfg = self.config.clone();
            cfg.pin_border = next;
            cfg.save();
        }
    }

    /// 启动后静默检查更新（SYS-7）：失败不打扰用户（国内网络下加速站挂掉是常态）。
    pub fn check_update_silently(&mut self) {
        let skipped = self.config.skipped_version.clone();
        crate::update::check::check_in_background(skipped);
    }
}
