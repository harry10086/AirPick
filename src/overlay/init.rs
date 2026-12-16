// SPDX-License-Identifier: GPL-3.0-only
//! 覆盖层初始化（CAP-2/3）：原图 / 暗图 / 上屏图三份像素缓冲与 DIB 上屏面，
//! 以及运行时字段的初始值。从 `mod.rs` 拆出，控制单文件规模。

use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::Ime::HIMC;

use crate::capture::CapturedScreen;
use crate::editor::{self, Document};

use super::Overlay;
use super::OverlayOpts;
use super::interaction::Phase;
use super::surface;
use super::toolbar;

impl Overlay {
    pub(super) fn new(mut capture: CapturedScreen, opts: OverlayOpts) -> Result<Self, String> {
        let OverlayOpts {
            palette,
            tool_keys,
            longshot_key,
            studio_key,
            ocr_key,
            fullscreen_key,
            last_area_key,
            save_key,
            save_modifiers,
            quick_save_key,
            quick_save_modifiers,
            quick_save,
            visibility,
            confirm_cancel,
            pin_key,
            // 再次截图键只用于 `run` 里注册热键（`recapture::register`），覆盖层自身不保存
            recapture_key: _,
            recapture_modifiers: _,
            double_click,
            auto_open_studio,
            auto_copy,
            window_snap,
            control_snap,
            color_picker,
            colors,
            color_index: start_color_hint,
            save,
            ui_scale,
            line_style,
            badge_mark,
            picker_format,
            pin_edit,
        } = opts;
        let (w, h) = (capture.width, capture.height);
        // 上一轮快速保存的回包可能因覆盖层提前关闭而没人取走（OUT-2 / ADR 0041）：
        // 开新一张截图时清掉静态槽，避免陈旧结果与本次保存混在一起。
        super::quicksave::discard_reply();
        let Some(size) = tiny_skia::IntSize::from_wh(w, h) else {
            return Err("Invalid virtual screen size".into());
        };
        let rgba = std::mem::take(&mut capture.rgba);
        let mut original = Pixmap::from_vec(rgba, size).ok_or("Failed to create the source pixmap")?;
        let timing = crate::perf::enabled();
        let t_init = std::time::Instant::now();
        let mut dimmed = original.clone();
        let t_clone1 = t_init.elapsed();
        // 暗化（CAP-3：预生成暗图）：覆盖黑色 alpha=120，多线程分块整数乘法。
        // 贴图编辑模式（ADR 0028）不暗化：窗口外桌面不受影响，窗口内只多出一点余量。
        if pin_edit.is_none() {
            surface::dim_pixmap(&mut dimmed, surface::DIM_K);
        }
        let t_dim = t_init.elapsed();
        let mut display = dimmed.clone();
        let t_clone2 = t_init.elapsed();

        // 贴图编辑模式（ADR 0028）：把贴图显示像素盖印到三份底图，选区锁为内容矩形。
        let (selection, locked_selection, pin_edit_target) = match &pin_edit {
            Some(pe) => {
                let rect = super::geometry::SelRect {
                    x: pe.rect.0,
                    y: pe.rect.1,
                    w: pe.rect.2 as i32,
                    h: pe.rect.3 as i32,
                };
                for dst in [&mut original, &mut dimmed, &mut display] {
                    surface::stamp(dst, &pe.pixels, rect.x, rect.y);
                }
                (Some(rect), true, Some(pe.target))
            }
            None => (None, false, None),
        };

        // 创建上屏用 DIB section（BGRA、top-down），像素直接写入其内存。
        let (mem_dc, dib_bmp, dib_bits) = surface::create_dib_surface(w, h)?;
        if timing {
            eprintln!(
                "[airsnip] 初始化：原图 clone {t_clone1:?}，暗化 {:?}，暗图 clone {:?}，DIB {:?}",
                t_dim - t_clone1,
                t_clone2 - t_dim,
                t_init.elapsed() - t_clone2
            );
        }

        // 开局模式（ADR 0036）：普通截图 = 移动选区；贴图编辑模式选区锁定、挪不了，
        // 直接进绘制态（否则拖拽无反应），工具固定矩形。
        let start_mode = if pin_edit.is_some() {
            editor::Mode::Draw(editor::Tool::Rect)
        } else {
            editor::Mode::Move
        };
        let start_color = visibility.settle_color(start_color_hint.min(editor::SWATCH_COUNT - 1));
        // 渐变只存在运行时（ADR 0043）：基准色取当前纯色，套数从 0 起
        let gradient_base = colors[start_color.min(editor::SOLID_COUNT - 1)];
        let gradient = editor::Gradient::nth(gradient_base, 0);

        Ok(Self {
            capture,
            original,
            dimmed,
            display,
            palette,
            // 界面缩放：手动倍率或按光标所在显示器的 DPI + 分辨率自动（CAP-5）
            ui: super::ui::Ui::resolve(ui_scale),
            selection,
            selection_corner: 0.0,
            first_paint: true,
            phase: Phase::Adjusting,
            drag: None,
            doc: Document::new(),
            // 开局回落（EDT-16 R5）：默认色块被隐藏时落到第一个可见色块
            mode: start_mode,
            double_click,
            auto_open_studio,
            auto_copy,
            window_snap,
            snap: super::snap::Snap::default(),
            control_snap,
            color_picker,
            uia: super::uia::Uia::default(),
            fade_step: 0,
            tool_keys,
            longshot_key,
            studio_key,
            ocr_key,
            fullscreen_key,
            last_area_key,
            // 保存 / 快速保存（OUT-2 / ADR 0041）：键位、配置、在途与提示收在一个字段里
            quick: super::quicksave::QuickSave {
                save_key,
                save_modifiers,
                key: quick_save_key,
                modifiers: quick_save_modifiers,
                config: quick_save,
                pending: false,
                saved_path: None,
                toast: None,
            },
            visibility,
            confirm_cancel,
            cancel_arm: None,
            cancel_hint: None,
            pin_key,
            save,
            color_index: start_color,
            colors,
            gradient,
            gradient_base,
            gradient_count: 0,
            line_width: editor::DEFAULT_LINE_WIDTH,
            line_style,
            line_menu: None,
            blur_radius: editor::DEFAULT_BLUR_RADIUS,
            font_size: editor::DEFAULT_FONT_SIZE,
            number_font_size: editor::DEFAULT_NUMBER_FONT_SIZE,
            badge_mark,
            badge_menu: None,
            water: super::water::WaterState::default(),
            font_family: std::sync::Arc::from(editor::DEFAULT_FONT_FAMILY),
            bold: false,
            italic: false,
            font_list: None,
            color_panel: None,
            water_drag: None,
            color_edit: false,
            color_edit_before: None,
            filled: false,
            draft: None,
            pending_click: None,
            down_started_draw: false,
            selected: None,
            ctrl_drag: None,
            obj_drag: None,
            locked_selection,
            pin_edit_target,
            text_edit: None,
            bar: None,
            bar_h: 0,
            tip: toolbar::tip::Tip::default(),
            picker: super::picker::Picker::with_format(picker_format),
            hwnd: HWND::default(),
            ime_old: HIMC(std::ptr::null_mut()),
            main_hwnd: HWND::default(),
            cancelled: false,
            copy_pending: false,
            viewport: None,
            studio_output: None,
            mem_dc,
            dib_bmp,
            dib_bits,
        })
    }
}
