// SPDX-License-Identifier: GPL-3.0-only
//! 屏幕白板（WB-1）：全屏无边框置顶画板，复用 `editor` 与 `render` 纯 CPU 渲染管线。
//! - 三种画板底图一键切换：当前屏幕（演示屏绘）/ 纯白白板 / 深色黑板；
//! - 独立线程运行，退出即完整释放位图与 DIB 表面，保持待机 0% CPU。

mod ui;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::{Color, Pixmap};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, DeleteDC, DeleteObject, EndPaint, HBITMAP, HDC, InvalidateRect, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::editor::{
    DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE, Document, FONT_SIZE_RANGE, Kind, LineStyle, Object, Point, Style, Tool,
};
use crate::overlay::surface::{convert_rgba_to_bgra, create_dib_surface};
use crate::overlay::ui::Ui;
use crate::settings::UiScale;
use crate::studio::StudioOpts;
use crate::theme::Palette;

use ui::{BarLayout, WbCmd};

const WINDOW_CLASS: PCWSTR = w!("airsnip.whiteboard");
const TIMER_CARET: usize = 0x7D01;
static RUNNING: AtomicBool = AtomicBool::new(false);

/// 白板底图模式：当前屏幕 / 纯白白板 / 深色黑板。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BoardBg {
    #[default]
    Screen,
    White,
    Dark,
}

/// 启动白板所需配置快照。
#[derive(Clone)]
pub struct WhiteboardOpts {
    pub palette: &'static Palette,
    pub ui_scale: UiScale,
    pub colors: [[u8; 4]; 2],
    pub studio_opts: StudioOpts,
}

const PALETTE6: [[u8; 4]; 6] = [
    [229, 57, 53, 255],
    [251, 140, 0, 255],
    [253, 216, 53, 255],
    [67, 160, 71, 255],
    [30, 136, 229, 255],
    [245, 245, 245, 255],
];

struct Surface {
    pixmap: Pixmap,
    hdc: HDC,
    hbmp: HBITMAP,
    bits: *mut u8,
}

struct InlineText {
    pos: Point,
    text: String,
}

pub(super) struct Whiteboard {
    hwnd: HWND,
    hinstance: HINSTANCE,
    main_hwnd: HWND,
    opts: WhiteboardOpts,
    scale: f32,
    w: i32,
    h: i32,
    screen_bg: Pixmap,
    bg_mode: BoardBg,
    doc: Document,
    tool: Tool,
    color_idx: usize,
    stroke_w: f32,
    filled: bool,
    line_style: LineStyle,
    font_family: Arc<str>,
    font_size: f32,
    bold: bool,
    italic: bool,
    caret_visible: bool,
    draft: Option<(Point, Object)>,
    inline_text: Option<InlineText>,
    hover: Option<WbCmd>,
    surface: Option<Surface>,
}

/// 在独立线程中打开全屏屏幕白板（防重入）。
pub fn open(hinstance: HINSTANCE, main_hwnd: HWND, opts: WhiteboardOpts) {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let hi = hinstance.0 as usize;
    let mh = main_hwnd.0 as usize;
    std::thread::spawn(move || {
        let hinst = HINSTANCE(hi as *mut _);
        let mhwnd = HWND(mh as *mut _);
        if let Ok(cap) = crate::capture::capture_virtual_screen()
            && let Some(sz) = tiny_skia::IntSize::from_wh(cap.width, cap.height)
            && let Some(pm) = Pixmap::from_vec(cap.rgba, sz)
        {
            run_window(hinst, mhwnd, opts, cap.origin_x, cap.origin_y, pm);
        }
        RUNNING.store(false, Ordering::Release);
    });
}

fn run_window(hinstance: HINSTANCE, main_hwnd: HWND, opts: WhiteboardOpts, vx: i32, vy: i32, screen_bg: Pixmap) {
    let w = screen_bg.width() as i32;
    let h = screen_bg.height() as i32;
    let scale = Ui::resolve(opts.ui_scale).scale();
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 && windows::Win32::Foundation::GetLastError().0 != 1410 {
            return;
        }
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            WINDOW_CLASS,
            w!("AirPick Whiteboard"),
            WS_POPUP | WS_VISIBLE,
            vx,
            vy,
            w,
            h,
            None,
            None,
            Some(hinstance),
            None,
        ) else {
            return;
        };
        let dpi = GetDpiForWindow(hwnd);
        let eff_scale = if dpi > 0 && matches!(opts.ui_scale, UiScale::Auto) {
            (dpi as f32 / 96.0).clamp(1.0, 2.5)
        } else {
            scale
        };
        let wb = Box::new(Whiteboard {
            hwnd,
            hinstance,
            main_hwnd,
            opts,
            scale: eff_scale,
            w,
            h,
            screen_bg,
            bg_mode: BoardBg::Screen,
            doc: Document::default(),
            tool: Tool::Freehand,
            color_idx: 0,
            stroke_w: 4.0,
            filled: false,
            line_style: LineStyle::Solid,
            font_family: Arc::from(DEFAULT_FONT_FAMILY),
            font_size: DEFAULT_FONT_SIZE,
            bold: false,
            italic: false,
            caret_visible: true,
            draft: None,
            inline_text: None,
            hover: None,
            surface: None,
        });
        let raw = Box::into_raw(wb);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let mut boxed = Box::from_raw(raw);
        if let Some(s) = boxed.surface.take() {
            let _ = DeleteObject(s.hbmp.into());
            let _ = DeleteDC(s.hdc);
        }
    }
}

impl Whiteboard {
    fn swatch_color(&self, idx: usize) -> [u8; 4] {
        if idx < 2 {
            self.opts.colors[idx]
        } else {
            PALETTE6[idx % PALETTE6.len()]
        }
    }

    fn current_style(&self) -> Style {
        Style::new(self.swatch_color(self.color_idx), self.stroke_w).with_line(self.line_style)
    }

    fn layout(&self) -> BarLayout {
        ui::layout_bar(self.w, self.h, self.tool, self.scale)
    }

    fn start_inline_text(&mut self, pos: Point) {
        self.inline_text = Some(InlineText {
            pos,
            text: String::new(),
        });
        self.caret_visible = true;
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_CARET, 530, None);
        }
        self.sync_ime_pos();
    }

    fn stop_inline_text(&mut self) {
        self.inline_text = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
        }
    }

    /// 锚定 Windows IME（含小狼毫 / 微软拼音）候选框到当前白板文本输入光标处。
    fn sync_ime_pos(&self) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::Input::Ime::{
            CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext,
            ImmSetCandidateWindow, ImmSetCompositionWindow,
        };
        let Some(ed) = &self.inline_text else { return };
        let spec = crate::render::text::FontSpec::from_parts(&self.font_family, self.font_size, self.bold, self.italic);
        let (tw, th) = crate::render::text::measure(&ed.text, &spec);
        let x = (ed.pos.x + tw).round() as i32;
        let y = (ed.pos.y + th.max(self.font_size)).round() as i32;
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

    fn pick_font(&mut self) {
        let fams = crate::render::fonts::families();
        let pref = [
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "SimHei",
            "SimSun",
            "KaiTi",
            "Segoe UI",
            "Arial",
            "Consolas",
        ];
        let mut picks: Vec<&'static str> = Vec::new();
        for p in pref {
            if let Some(f) = fams.iter().find(|x| x.eq_ignore_ascii_case(p))
                && !picks.contains(&f.as_str())
            {
                picks.push(f.as_str());
            }
        }
        for f in fams {
            if picks.len() >= 14 {
                break;
            }
            if !picks.contains(&f.as_str()) {
                picks.push(f.as_str());
            }
        }
        let items: Vec<crate::app::popmenu::Item> = picks
            .iter()
            .enumerate()
            .map(|(i, &n)| crate::app::popmenu::Item {
                id: i + 1,
                text: n,
                separator_before: false,
            })
            .collect();
        if let Some(id) = crate::app::popmenu::popup(self.hwnd, items, self.opts.palette)
            && let Some(&name) = picks.get(id - 1)
        {
            self.font_family = Arc::from(name);
        }
    }

    fn base_board(&self) -> Pixmap {
        match self.bg_mode {
            BoardBg::Screen => self.screen_bg.clone(),
            BoardBg::White => {
                let mut p = Pixmap::new(self.w as u32, self.h as u32).unwrap_or_else(|| self.screen_bg.clone());
                p.fill(Color::from_rgba8(255, 255, 255, 255));
                p
            }
            BoardBg::Dark => {
                let mut p = Pixmap::new(self.w as u32, self.h as u32).unwrap_or_else(|| self.screen_bg.clone());
                p.fill(Color::from_rgba8(26, 28, 34, 255));
                p
            }
        }
    }

    fn bake_board(&self) -> Pixmap {
        let mut pm = self.base_board();
        let clip = (0, 0, self.w, self.h);
        let draft_ref = self.draft.as_ref().map(|(_, o)| o);
        crate::render::draw_objects(&mut pm, self.doc.objects(), draft_ref, None, clip);
        pm
    }

    fn commit_text(&mut self) {
        let Some(ed) = self.inline_text.take() else { return };
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
        }
        let t = ed.text.trim();
        if t.is_empty() {
            return;
        }
        let fam = self.font_family.clone();
        let fs = self.font_size;
        let spec = crate::render::text::FontSpec::from_parts(&fam, fs, self.bold, self.italic);
        let size = crate::render::text::measure(t, &spec);
        let obj = Object {
            kind: Kind::Text {
                pos: ed.pos,
                text: Arc::from(t),
                font_size: fs,
                font_family: fam,
                bold: self.bold,
                italic: self.italic,
                wrap: None,
                size,
            },
            style: self.current_style(),
        };
        self.doc.begin();
        self.doc.push(obj);
        self.doc.commit(true);
    }

    fn execute(&mut self, cmd: WbCmd) {
        self.commit_text();
        match cmd {
            WbCmd::Tool(t) => self.tool = t,
            WbCmd::Color(i) => self.color_idx = i % PALETTE6.len(),
            WbCmd::WidthDec => self.stroke_w = (self.stroke_w - 1.0).max(1.0),
            WbCmd::WidthInc => self.stroke_w = (self.stroke_w + 1.0).min(24.0),
            WbCmd::FontPick => self.pick_font(),
            WbCmd::ToggleBold => self.bold = !self.bold,
            WbCmd::ToggleItalic => self.italic = !self.italic,
            WbCmd::FontDec => self.font_size = (self.font_size - 2.0).clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1),
            WbCmd::FontInc => self.font_size = (self.font_size + 2.0).clamp(FONT_SIZE_RANGE.0, FONT_SIZE_RANGE.1),
            WbCmd::ToggleFill => self.filled = !self.filled,
            WbCmd::CycleLineStyle => {
                self.line_style = match self.line_style {
                    LineStyle::Solid => LineStyle::Dashed,
                    LineStyle::Dashed => LineStyle::DashDot,
                    LineStyle::DashDot => LineStyle::Solid,
                };
            }
            WbCmd::Bg(bg) => self.bg_mode = bg,
            WbCmd::Undo => {
                self.doc.undo();
            }
            WbCmd::Redo => {
                self.doc.redo();
            }
            WbCmd::Clear => {
                if !self.doc.objects().is_empty() {
                    self.doc.begin();
                    while !self.doc.objects().is_empty() {
                        self.doc.remove(0);
                    }
                    self.doc.commit(true);
                }
            }
            WbCmd::ToStudio => {
                self.commit_text();
                let base = self.base_board();
                let objects = self.doc.objects().to_vec();
                let title = crate::i18n::AppKey::TrayWhiteboard.text().to_string();
                crate::studio::open_with_doc(
                    self.hinstance,
                    self.main_hwnd,
                    self.opts.studio_opts.clone(),
                    base,
                    objects,
                    title,
                );
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            WbCmd::Copy => {
                let pm = self.bake_board();
                let _ = crate::output::copy_to_clipboard(&pm);
            }
            WbCmd::Save => {
                let pm = self.bake_board();
                let name = format!(
                    "whiteboard-{}.png",
                    crate::output::base_name(crate::settings::NameStyle::Timestamp)
                );
                if let Some(path) = crate::app::filedlg::pick_save_file(self.hwnd, None, &name, "png") {
                    let _ = crate::output::save_file(&pm, &path);
                }
            }
            WbCmd::Close => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
        }
    }

    fn paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        if self.surface.is_none()
            && let Some(pixmap) = Pixmap::new(self.w as u32, self.h as u32)
            && let Ok((shdc, hbmp, bits)) = create_dib_surface(self.w as u32, self.h as u32)
        {
            self.surface = Some(Surface {
                pixmap,
                hdc: shdc,
                hbmp,
                bits,
            });
        }
        let pm = self.bake_board();
        let lay = self.layout();
        let col = self.swatch_color(self.color_idx);
        let scale = self.scale;
        let pal = self.opts.palette;
        if let Some(mut surf) = self.surface.take() {
            surf.pixmap.data_mut().copy_from_slice(pm.data());
            if let Some(ed) = &self.inline_text {
                let spec = crate::render::text::FontSpec::from_parts(
                    &self.font_family,
                    self.font_size,
                    self.bold,
                    self.italic,
                );
                ui::draw_inline_box(
                    &mut surf.pixmap,
                    ed.pos,
                    &ed.text,
                    &spec,
                    col,
                    pal.accent,
                    self.caret_visible,
                    scale,
                );
            }
            ui::render_bar(&mut surf.pixmap, &lay, self, pal, scale);
            convert_rgba_to_bgra(surf.pixmap.data(), surf.bits as usize, self.w, 0, 0, self.w, self.h, 4);
            unsafe {
                let _ = BitBlt(hdc, 0, 0, self.w, self.h, Some(surf.hdc), 0, 0, SRCCOPY);
            }
            self.surface = Some(surf);
        }
        unsafe {
            let _ = EndPaint(self.hwnd, &ps);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Whiteboard;
    let Some(wb) = (unsafe { ptr.as_mut() }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let xy = |lp: LPARAM| ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => {
            wb.paint();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let (x, y) = xy(lparam);
            if let Some(cmd) = wb.layout().hit(x, y) {
                wb.execute(cmd);
            } else {
                wb.commit_text();
                let p = Point::new(x as f32, y as f32);
                if wb.tool == Tool::Text {
                    wb.start_inline_text(p);
                } else {
                    unsafe {
                        let _ = SetCapture(hwnd);
                    }
                    let style = wb.current_style();
                    let kind = match wb.tool {
                        Tool::Freehand => Kind::Freehand { pts: Arc::new(vec![p]) },
                        Tool::Highlight => Kind::Highlight {
                            a: p,
                            b: p,
                            corner: 0.0,
                        },
                        Tool::Arrow => Kind::arrow(p, p),
                        Tool::Line => Kind::Line { from: p, to: p },
                        Tool::Ellipse => Kind::Ellipse {
                            a: p,
                            b: p,
                            filled: wb.filled,
                        },
                        _ => Kind::Rect {
                            a: p,
                            b: p,
                            radius: 0.0,
                            filled: wb.filled,
                        },
                    };
                    wb.draft = Some((p, Object { kind, style }));
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lparam);
            let p = Point::new(x as f32, y as f32);
            if let Some((start, obj)) = &mut wb.draft {
                match &mut obj.kind {
                    Kind::Freehand { pts } => {
                        let v = Arc::make_mut(pts);
                        if v.last().is_none_or(|q| (q.x - p.x).hypot(q.y - p.y) >= 2.0) {
                            v.push(p);
                        }
                    }
                    Kind::Highlight { b, .. } | Kind::Rect { b, .. } | Kind::Ellipse { b, .. } => *b = p,
                    Kind::Line { to, .. } => *to = p,
                    Kind::Arrow { .. } => obj.kind = Kind::arrow(*start, p),
                    _ => {}
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else {
                let next_hover = wb.layout().hit(x, y);
                if next_hover != wb.hover {
                    wb.hover = next_hover;
                    let r = wb.layout().repaint_rect(wb.scale);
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
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            if let Some((_, obj)) = wb.draft.take() {
                wb.doc.begin();
                wb.doc.push(obj);
                wb.doc.commit(true);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_CARET => {
            if wb.inline_text.is_some() {
                wb.caret_visible = !wb.caret_visible;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_CARET);
                }
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION => {
            wb.sync_ime_pos();
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && let Some(ed) = &mut wb.inline_text
                && !ch.is_control()
            {
                ed.text.push(ch);
                wb.caret_visible = true;
                wb.sync_ime_pos();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if let Some(ed) = &mut wb.inline_text {
                match vk {
                    0x08 => {
                        ed.text.pop();
                        wb.caret_visible = true;
                        wb.sync_ime_pos();
                    }
                    0x0D => wb.commit_text(),
                    0x1B => wb.stop_inline_text(),
                    _ => return LRESULT(0),
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
            match vk {
                0x1B => wb.execute(WbCmd::Close),
                0x5A if ctrl && shift => wb.execute(WbCmd::Redo),
                0x5A if ctrl => wb.execute(WbCmd::Undo),
                0x59 if ctrl => wb.execute(WbCmd::Redo),
                0x43 if ctrl => wb.execute(WbCmd::Copy),
                0x53 if ctrl => wb.execute(WbCmd::Save),
                0x45 if !ctrl => wb.execute(WbCmd::ToStudio),
                _ => {}
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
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
