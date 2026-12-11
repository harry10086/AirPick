// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器核心状态（STUDIO-1）；命令分发见 `commands`，文件/剪贴板 I/O 见 `io`。

use std::sync::Arc;
use std::time::Instant;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{HBITMAP, HDC};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDYES, KillTimer, SetTimer};

use crate::editor::{
    ArrowHead, ArrowTail, BadgeMark, DEFAULT_ALPHA, DEFAULT_BLUR_RADIUS, DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE,
    DEFAULT_LINE_WIDTH, DEFAULT_NUMBER_FONT_SIZE, Gradient, Kind, LineStyle, Mode, Object, Point, Style, Tool,
    WaterContent,
};
use crate::i18n::StudioKey as K;

use super::layout::{ContextRow, Hit, Layout, PALETTE_COUNT};
use super::tab::{DEFAULT_CANVAS_H, DEFAULT_CANVAS_W, Tab};
use super::{StudioOpts, TIMER_CARET, TIMER_TOAST};

const EXTRA_SWATCHES: [[u8; 4]; 4] = [
    [255, 193, 7, 255],
    [46, 160, 67, 255],
    [26, 115, 232, 255],
    [32, 32, 32, 255],
];

/// 视口渲染缓存键：仅在画布内容/缩放/平移/选中/窗口尺寸变化时重算视口。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ViewportKey {
    pub tab_id: u64,
    pub rev: u64,
    pub vw: i32,
    pub vh: i32,
    pub zoom: u32,
    pub pan_x: u32,
    pub pan_y: u32,
    pub selected: Option<usize>,
}

/// 拖拽已有对象或内联编辑文本时的「去重背景」缓存键（不含 `rev`，拖动期间每帧零重烘、零重采样）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DragBgKey {
    pub tab_id: u64,
    pub skip: usize,
    pub obj_count: usize,
    pub vw: i32,
    pub vh: i32,
    pub zoom: u32,
    pub pan_x: u32,
    pub pan_y: u32,
}

pub(super) struct Surface {
    pub pixmap: Pixmap,
    pub hdc: HDC,
    pub hbmp: HBITMAP,
    pub bits: *mut u8,
    pub view_cache: Option<(ViewportKey, Pixmap)>,
    pub drag_bg_cache: Option<(DragBgKey, Pixmap)>,
}

/// 第二行就地展开面板覆盖态（点 [图像]/[效果]/[线型] 展开，再点或切工具自动回 Auto）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SubPanel {
    #[default]
    Auto,
    Image,
    Effects,
    LineStyle,
}

/// 编辑器专属扩展工具（STUDIO-2：裁剪 / 方块马赛克 / 取色器）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ExtraTool {
    #[default]
    None,
    Crop,
    Pixelate,
    Eyedropper,
}

pub(super) enum Drag {
    Pan {
        start_screen: (f32, f32),
        start_pan: (f32, f32),
    },
    Crop {
        start: Point,
        end: Point,
    },
    CropResize {
        handle: usize,
        orig: (Point, Point),
    },
    CropMove {
        last: Point,
    },
    Draw {
        tool: Tool,
        start: Point,
        draft: Object,
    },
    DrawPixelate {
        start: Point,
        draft: Object,
    },
    MoveObj {
        index: usize,
        last: Point,
        moved: bool,
    },
    ResizeObj {
        index: usize,
        handle: usize,
        orig_bounds: crate::editor::Bounds,
        orig_obj: Object,
        moved: bool,
    },
    ArrowCtrl {
        index: usize,
        ctrl_idx: usize,
        moved: bool,
    },
    /// 拖动画布 8 向手柄（四边 / 四角）调整画布尺寸（原图 1:1 不缩放）。
    ResizeCanvas {
        handle: usize,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    },
}

pub(super) enum InlineTarget {
    NewText,
    EditText(usize),
    EditWatermark(usize),
}

pub(super) struct InlineText {
    pub pos: Point,
    pub text: String,
    pub target: InlineTarget,
}

pub struct Studio {
    pub hwnd: HWND,
    pub main_hwnd: HWND,
    pub opts: StudioOpts,
    pub scale: f32,
    pub client_w: i32,
    pub client_h: i32,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub next_untitled: usize,
    pub mode: Mode,
    pub extra_tool: ExtraTool,
    pub sub_panel: SubPanel,
    pub crop_rect: Option<(Point, Point)>,
    pub custom_color: Option<[u8; 4]>,
    pub color_idx: usize,
    pub use_gradient: bool,
    pub gradient: Gradient,
    pub gradient_step: u32,
    pub badge_mark: BadgeMark,
    pub badge_invert: bool,
    pub rect_rounded: bool,
    pub arrow_head: ArrowHead,
    pub arrow_tail: ArrowTail,
    pub glow_ellipse: bool,
    pub glow_dim: u8,
    pub corner_radius: f32,
    pub beautify_bg: usize,
    pub resize_pct: u32,
    pub expand_pad: u32,
    pub canvas_transparent: bool,
    pub text_vertical: bool,
    pub stroke_width: f32,
    pub blur_mosaic: bool,
    pub blur_radius: f32,
    pub mosaic_block: f32,
    pub number_size: f32,
    pub water_is_image: bool,
    pub water_image_path: Option<Arc<str>>,
    pub water_tile: bool,
    pub water_alpha: f32,
    pub water_text: String,
    pub caret_visible: bool,
    pub filled: bool,
    pub line_style: LineStyle,
    pub font_family: Arc<str>,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub hover: Option<Hit>,
    pub cursor_canvas: Option<(i32, i32)>,
    pub space_down: bool,
    pub toast: Option<(String, Instant)>,
    pub(super) drag: Option<Drag>,
    pub(super) inline_text: Option<InlineText>,
    pub(super) surface: Option<Surface>,
}

impl Studio {
    pub fn new(main_hwnd: HWND, opts: StudioOpts, scale: f32) -> Self {
        let init_grad = Gradient::seed(opts.colors[0]);
        let mut s = Self {
            hwnd: HWND::default(),
            main_hwnd,
            opts,
            scale,
            client_w: 1120,
            client_h: 740,
            tabs: Vec::new(),
            active: 0,
            next_untitled: 1,
            mode: Mode::Move,
            extra_tool: ExtraTool::None,
            sub_panel: SubPanel::Auto,
            crop_rect: None,
            custom_color: None,
            color_idx: 0,
            use_gradient: false,
            gradient: init_grad,
            gradient_step: 0,
            badge_mark: BadgeMark::Num,
            badge_invert: false,
            rect_rounded: false,
            arrow_head: ArrowHead::Solid,
            arrow_tail: ArrowTail::None,
            glow_ellipse: false,
            glow_dim: 128,
            corner_radius: 24.0,
            beautify_bg: 0,
            resize_pct: 50,
            expand_pad: 32,
            canvas_transparent: false,
            text_vertical: false,
            stroke_width: DEFAULT_LINE_WIDTH,
            blur_mosaic: false,
            blur_radius: DEFAULT_BLUR_RADIUS,
            mosaic_block: 12.0,
            number_size: DEFAULT_NUMBER_FONT_SIZE,
            water_is_image: false,
            water_image_path: None,
            water_tile: false,
            water_alpha: DEFAULT_ALPHA,
            water_text: String::new(),
            caret_visible: true,
            filled: false,
            line_style: LineStyle::Solid,
            font_family: Arc::from(DEFAULT_FONT_FAMILY),
            font_size: DEFAULT_FONT_SIZE,
            bold: false,
            italic: false,
            hover: None,
            cursor_canvas: None,
            space_down: false,
            toast: None,
            drag: None,
            inline_text: None,
            surface: None,
        };
        s.absorb_pending_tabs();
        if s.tabs.is_empty() {
            s.new_blank_tab();
        }
        s
    }

    /// 计算当前应显示的上下文第二行（优先显示 [图像]/[效果]/[线型] 展开条，其余跟随工具/选中对象）。
    pub fn context_row(&self) -> ContextRow {
        if self.extra_tool == ExtraTool::Crop {
            return ContextRow::Crop;
        }
        match self.sub_panel {
            SubPanel::Image => return ContextRow::Image,
            SubPanel::Effects => return ContextRow::Effects,
            SubPanel::LineStyle => return ContextRow::LineStyle,
            SubPanel::Auto => {}
        }
        if self.extra_tool == ExtraTool::Pixelate {
            return ContextRow::Blur;
        }
        if self.inline_text.is_some() {
            return ContextRow::Text;
        }
        if let Some(obj) = self.active_tab().and_then(|t| t.selected_object()) {
            return match obj.kind {
                Kind::Text { .. } => ContextRow::Text,
                Kind::Watermark { .. } => ContextRow::Water,
                Kind::Number { .. } => ContextRow::Number,
                Kind::Rect { .. } => ContextRow::Rect,
                Kind::Arrow { .. } => ContextRow::Arrow,
                Kind::Glow { .. } => ContextRow::Glow,
                Kind::Blur { .. } | Kind::Pixelate { .. } => ContextRow::Blur,
                Kind::Line { .. } | Kind::Ellipse { .. } | Kind::Freehand { .. } => ContextRow::Param,
                _ => ContextRow::None,
            };
        }
        match self.mode {
            Mode::Draw(Tool::Text) => ContextRow::Text,
            Mode::Draw(Tool::Watermark) => ContextRow::Water,
            Mode::Draw(Tool::Number) => ContextRow::Number,
            Mode::Draw(Tool::Rect) => ContextRow::Rect,
            Mode::Draw(Tool::Arrow) => ContextRow::Arrow,
            Mode::Draw(Tool::Glow) => ContextRow::Glow,
            Mode::Draw(Tool::Blur) => ContextRow::Blur,
            Mode::Draw(Tool::Line | Tool::Ellipse | Tool::Freehand) => ContextRow::Param,
            _ => ContextRow::None,
        }
    }

    pub fn is_mosaic_active(&self) -> bool {
        if let Some(obj) = self.active_tab().and_then(|t| t.selected_object()) {
            match obj.kind {
                Kind::Pixelate { .. } => return true,
                Kind::Blur { .. } => return false,
                _ => {}
            }
        }
        self.extra_tool == ExtraTool::Pixelate || self.blur_mosaic
    }

    pub fn context_param_display(&self) -> (&'static str, String) {
        match self.context_row() {
            ContextRow::Text => (K::LabelFontSize.text(), format!("{}", self.font_size as i32)),
            ContextRow::Image => ("", format!("{}%", self.resize_pct)),
            ContextRow::Effects => ("", format!("{}px", self.corner_radius as i32)),
            ContextRow::Glow => (
                K::LabelContrast.text(),
                format!("{}%", (self.glow_dim as f32 / 2.55).round() as i32),
            ),
            ContextRow::Blur => {
                if self.is_mosaic_active() {
                    (K::LabelMosaic.text(), format!("{}px", self.mosaic_block as i32))
                } else {
                    (K::LabelBlur.text(), format!("{}", self.blur_radius as i32))
                }
            }
            ContextRow::LineStyle | ContextRow::Rect | ContextRow::Arrow | ContextRow::Param => {
                (K::LabelStroke.text(), format!("{}px", self.stroke_width as i32))
            }
            ContextRow::Water => (
                K::LabelAlpha.text(),
                format!("{}%", (self.water_alpha * 100.0).round() as i32),
            ),
            _ => ("", String::new()),
        }
    }

    pub fn layout(&self) -> Layout {
        Layout::compute(
            self.client_w,
            self.client_h,
            self.tabs.len(),
            self.context_row(),
            self.scale,
        )
    }

    pub fn canvas_fill_bg(&self) -> [u8; 4] {
        if self.canvas_transparent {
            [0, 0, 0, 0]
        } else {
            [255, 255, 255, 255]
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn swatch_color(&self, idx: usize) -> [u8; 4] {
        if idx == self.color_idx
            && let Some(c) = self.custom_color
        {
            return c;
        }
        if idx < self.opts.colors.len() {
            self.opts.colors[idx]
        } else {
            EXTRA_SWATCHES[(idx - self.opts.colors.len()) % EXTRA_SWATCHES.len()]
        }
    }

    pub fn current_style(&self) -> Style {
        let base = Style::new(self.swatch_color(self.color_idx % PALETTE_COUNT), self.stroke_width)
            .with_line(self.line_style)
            .with_arrow(self.arrow_head, self.arrow_tail)
            .with_glow(self.glow_ellipse, self.glow_dim)
            .with_vertical(self.text_vertical)
            .with_badge_invert(self.badge_invert);
        if self.use_gradient {
            base.with_gradient(self.gradient)
        } else {
            base
        }
    }

    pub(super) fn start_inline_text(&mut self, pos: Point, text: String, target: InlineTarget) {
        self.inline_text = Some(InlineText { pos, text, target });
        self.caret_visible = true;
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_CARET, 530, None);
            }
        }
        self.sync_ime_pos();
    }

    pub(super) fn cancel_inline_text(&mut self) {
        self.inline_text = None;
        self.stop_caret_timer();
    }

    fn stop_caret_timer(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            }
        }
    }

    /// 将 Windows IME（含小狼毫 / Rime / 微软拼音）候选框与组合框锚定到画布当前文本光标处。
    pub fn sync_ime_pos(&self) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::Input::Ime::{
            CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext,
            ImmSetCandidateWindow, ImmSetCompositionWindow,
        };
        let (Some(ed), Some(tab)) = (&self.inline_text, self.active_tab()) else {
            return;
        };
        let lay = self.layout();
        let (sx, sy) =
            super::viewport::canvas_to_screen(lay.viewport, tab.width(), tab.height(), tab.zoom, tab.pan, ed.pos);
        let font = crate::render::text::FontSpec::from_parts(
            &self.font_family,
            self.font_size * tab.zoom,
            self.bold,
            self.italic,
        );
        let (tw, th) = if self.text_vertical {
            crate::render::text::measure_vertical(&ed.text, &font)
        } else {
            crate::render::text::measure(&ed.text, &font)
        };
        let x = if self.text_vertical {
            sx.round() as i32
        } else {
            (sx + tw).round() as i32
        };
        let y = (sy + th.max(self.font_size * tab.zoom)).round() as i32;
        unsafe {
            let ctx = ImmGetContext(self.hwnd);
            if ctx.0.is_null() {
                return;
            }
            let cand = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_CANDIDATEPOS,
                ptCurrentPos: POINT { x, y },
                rcArea: Default::default(),
            };
            let comp = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: POINT { x, y },
                rcArea: Default::default(),
            };
            let _ = ImmSetCandidateWindow(ctx, &cand);
            let _ = ImmSetCompositionWindow(ctx, &comp);
            let _ = ImmReleaseContext(self.hwnd, ctx);
        }
    }

    pub fn absorb_pending_tabs(&mut self) -> bool {
        let items = super::take_pending_tabs();
        if items.is_empty() {
            return false;
        }
        for (pm, objects, title) in items {
            self.tabs.push(Tab::from_doc(pm, objects, title, None));
            self.active = self.tabs.len() - 1;
        }
        true
    }

    pub fn new_blank_tab(&mut self) {
        let title = crate::i18n::fill(K::UntitledTab.text(), &[("n", &self.next_untitled.to_string())]);
        self.next_untitled += 1;
        if let Some(tab) = Tab::blank(DEFAULT_CANVAS_W, DEFAULT_CANVAS_H, title) {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
        }
    }

    pub fn show_toast(&mut self, msg: String) {
        self.toast = Some((msg, Instant::now()));
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_TOAST, 2200, None);
            }
        }
    }

    pub fn close_tab(&mut self, idx: usize) -> bool {
        if idx >= self.tabs.len() {
            return true;
        }
        if self.tabs[idx].is_dirty() {
            let ans = super::draw_ops::ask_unsaved(self.hwnd, &self.tabs[idx].title);
            if ans == IDCANCEL {
                return false;
            }
            if ans == IDYES {
                self.active = idx;
                self.save_active(false);
                if self.tabs[idx].is_dirty() {
                    return false;
                }
            }
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.new_blank_tab();
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        let Some(idx) = tab.selected.take() else {
            return false;
        };
        if idx < tab.history.objects().len() {
            tab.history.begin();
            tab.history.remove(idx);
            tab.history.commit(true);
            return true;
        }
        false
    }

    pub fn commit_inline_text(&mut self) {
        let Some(ed) = self.inline_text.take() else {
            return;
        };
        self.stop_caret_timer();
        let trimmed = ed.text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let InlineTarget::EditWatermark(idx) = ed.target {
            self.water_text = trimmed.to_string();
            let (fam, bold, italic) = (self.font_family.clone(), self.bold, self.italic);
            if let Some(tab) = self.active_tab_mut()
                && idx < tab.history.objects().len()
            {
                tab.history.begin();
                if let Kind::Watermark { content, .. } = &mut tab.history.objects_mut()[idx].kind {
                    *content = Arc::new(WaterContent::Text {
                        text: Arc::from(trimmed),
                        font_family: fam,
                        bold,
                        italic,
                    });
                }
                tab.history.commit(true);
            }
            return;
        }
        let fam = self.font_family.clone();
        let font = crate::render::text::FontSpec::from_parts(&fam, self.font_size, self.bold, self.italic);
        let size = if self.text_vertical {
            crate::render::text::measure_vertical(trimmed, &font)
        } else {
            crate::render::text::measure(trimmed, &font)
        };
        let obj = Object {
            kind: Kind::Text {
                pos: ed.pos,
                text: Arc::from(trimmed),
                font_size: self.font_size,
                font_family: fam,
                bold: self.bold,
                italic: self.italic,
                wrap: None,
                size,
            },
            style: self.current_style(),
        };
        if let Some(tab) = self.active_tab_mut() {
            tab.history.begin();
            if let InlineTarget::EditText(idx) = ed.target
                && idx < tab.history.objects().len()
            {
                tab.history.objects_mut()[idx] = obj;
                tab.selected = Some(idx);
            } else {
                tab.history.push(obj);
                tab.selected = Some(tab.history.objects().len() - 1);
            }
            tab.history.commit(true);
        }
    }
}
