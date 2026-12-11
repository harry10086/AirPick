// SPDX-License-Identifier: GPL-3.0-only
//! OCR 与翻译独立浮窗（原生 Win32 控件，支持自由选词复制、一键翻译与可选 OpenAI 兼容 API 配置）。

use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, DEFAULT_GUI_FONT, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::{OcrConfig, TranslateProvider, engine, translate};

const WM_OCR_DONE: u32 = WM_APP + 51;
const WM_TRANS_DONE: u32 = WM_APP + 52;

const ID_SRC: i32 = 201;
const ID_DST: i32 = 202;
const ID_COPY_SRC: i32 = 203;
const ID_LANG: i32 = 204;
const ID_PROVIDER: i32 = 208;
const ID_TRANSLATE: i32 = 205;
const ID_COPY_DST: i32 = 206;
const ID_API_CFG: i32 = 207;

const TARGETS: [(&str, &str); 3] = [
    ("zh-Hans", "译为: 中文"),
    ("en", "译为: English"),
    ("ja", "译为: 日本語"),
];

static REG_MAIN: AtomicBool = AtomicBool::new(false);
static REG_CFG: AtomicBool = AtomicBool::new(false);

struct OcrState {
    src_edit: HWND,
    dst_edit: HWND,
    btn_copy_src: HWND,
    btn_lang: HWND,
    btn_provider: HWND,
    btn_trans: HWND,
    btn_copy_dst: HWND,
    btn_api: HWND,
    target_idx: usize,
    cfg: OcrConfig,
    scale: f32,
}

pub(super) fn run(pixmap: Pixmap, cfg: OcrConfig) {
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("AirPickOcrWindow");
    if !REG_MAIN.swap(true, Ordering::SeqCst) {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as *mut _),
            lpszClassName: cls,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
    }
    let title = wide("AirPick · 文字识别与翻译");
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let (w0, h0) = (600, 430);
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            cls,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_VISIBLE,
            ((sw - w0) / 2).max(40),
            ((sh - h0) / 2).max(40),
            w0,
            h0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return,
    };
    let scale = (unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0).clamp(1.0, 2.5);
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
    let edit_style =
        WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_TABSTOP | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32);
    let btn_style = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    let mk_edit = |id: i32, init: &str| unsafe {
        let txt = wide(init);
        let h = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            PCWSTR(txt.as_ptr()),
            edit_style,
            0,
            0,
            100,
            100,
            Some(hwnd),
            Some(HMENU(id as isize as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        h
    };
    let mk_btn = |id: i32, text: &str| unsafe {
        let txt = wide(text);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(txt.as_ptr()),
            btn_style,
            0,
            0,
            80,
            28,
            Some(hwnd),
            Some(HMENU(id as isize as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        h
    };
    let prov_label = cfg.provider.label();
    let state = Box::new(OcrState {
        src_edit: mk_edit(ID_SRC, "正在离线识别文字…"),
        dst_edit: mk_edit(ID_DST, ""),
        btn_copy_src: mk_btn(ID_COPY_SRC, "复制原文"),
        btn_lang: mk_btn(ID_LANG, TARGETS[0].1),
        btn_provider: mk_btn(ID_PROVIDER, prov_label),
        btn_trans: mk_btn(ID_TRANSLATE, "翻译"),
        btn_copy_dst: mk_btn(ID_COPY_DST, "复制译文"),
        btn_api: mk_btn(ID_API_CFG, "API 设置"),
        target_idx: 0,
        cfg,
        scale,
    });
    let raw = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        layout_children(hwnd, &*raw);
        let _ = SetForegroundWindow(hwnd);
    }

    // 后台线程执行 WinRT 离线 OCR，避免阻塞窗口消息循环
    let hwnd_raw = hwnd.0 as usize;
    std::thread::spawn(move || {
        let res = engine::recognize(&pixmap);
        let boxed = Box::into_raw(Box::new(res));
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                WM_OCR_DONE,
                WPARAM(boxed as usize),
                LPARAM(0),
            );
        }
    });

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_KEYDOWN && msg.wParam.0 == 0x1B {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                continue;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(raw));
    }
}

fn layout_children(hwnd: HWND, st: &OcrState) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return;
    }
    let s = st.scale;
    let px = |v: f32| (v * s).round() as i32;
    let (w, h) = ((rc.right - rc.left).max(200), (rc.bottom - rc.top).max(200));
    let pad = px(10.0);
    let bar_h = px(30.0);
    let gap = px(8.0);
    let edit_h = ((h - pad * 2 - bar_h - gap * 2) / 2).max(px(60.0));
    let y_bar = pad + edit_h + gap;
    let y_dst = y_bar + bar_h + gap;
    unsafe {
        let _ = MoveWindow(st.src_edit, pad, pad, w - pad * 2, edit_h, true);
        let _ = MoveWindow(
            st.dst_edit,
            pad,
            y_dst,
            w - pad * 2,
            (h - y_dst - pad).max(px(60.0)),
            true,
        );
        let mut x = pad;
        for (btn, bw) in [
            (st.btn_copy_src, px(72.0)),
            (st.btn_lang, px(98.0)),
            (st.btn_provider, px(76.0)),
            (st.btn_trans, px(56.0)),
            (st.btn_copy_dst, px(72.0)),
        ] {
            let _ = MoveWindow(btn, x, y_bar, bw, bar_h, true);
            x += bw + px(6.0);
        }
        let api_w = px(76.0);
        let _ = MoveWindow(st.btn_api, (w - pad - api_w).max(x), y_bar, api_w, bar_h, true);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OcrState;
    if let Some(st) = unsafe { ptr.as_mut() } {
        match msg {
            WM_SIZE => {
                layout_children(hwnd, st);
                return LRESULT(0);
            }
            WM_OCR_DONE => {
                let res = unsafe { *Box::from_raw(wparam.0 as *mut Result<String, String>) };
                match res {
                    Ok(txt) if !txt.trim().is_empty() => {
                        set_text(st.src_edit, &txt);
                        let sug = translate::suggest_target(&txt);
                        st.target_idx = TARGETS.iter().position(|(c, _)| *c == sug).unwrap_or(0);
                        set_text(st.btn_lang, TARGETS[st.target_idx].1);
                    }
                    Ok(_) => set_text(st.src_edit, "未识别到文字。"),
                    Err(e) => set_text(st.src_edit, &format!("识别失败：{e}")),
                }
                return LRESULT(0);
            }
            WM_TRANS_DONE => {
                let res = unsafe { *Box::from_raw(wparam.0 as *mut Result<String, String>) };
                match res {
                    Ok(txt) => set_text(st.dst_edit, &txt),
                    Err(e) => set_text(st.dst_edit, &format!("翻译失败：{e}")),
                }
                return LRESULT(0);
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                match id {
                    ID_COPY_SRC => {
                        let _ = crate::output::copy_text_to_clipboard(&get_text(st.src_edit));
                    }
                    ID_COPY_DST => {
                        let _ = crate::output::copy_text_to_clipboard(&get_text(st.dst_edit));
                    }
                    ID_LANG => {
                        st.target_idx = (st.target_idx + 1) % TARGETS.len();
                        set_text(st.btn_lang, TARGETS[st.target_idx].1);
                    }
                    ID_PROVIDER => {
                        st.cfg.provider = st.cfg.provider.next();
                        set_text(st.btn_provider, st.cfg.provider.label());
                        let mut full = crate::settings::Config::load();
                        full.ocr.provider = st.cfg.provider;
                        full.save();
                    }
                    ID_TRANSLATE => {
                        let src = get_text(st.src_edit);
                        set_text(st.dst_edit, "正在翻译…");
                        let target = TARGETS[st.target_idx].0;
                        let cfg = st.cfg.clone();
                        let hwnd_raw = hwnd.0 as usize;
                        std::thread::spawn(move || {
                            let res = translate::translate(&src, target, &cfg);
                            let boxed = Box::into_raw(Box::new(res));
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as *mut _)),
                                    WM_TRANS_DONE,
                                    WPARAM(boxed as usize),
                                    LPARAM(0),
                                );
                            }
                        });
                    }
                    ID_API_CFG => {
                        if let Some(next) = edit_api_config(hwnd, &st.cfg, st.scale) {
                            st.cfg = next.clone();
                            set_text(st.btn_provider, st.cfg.provider.label());
                            let mut full = crate::settings::Config::load();
                            full.ocr = next;
                            full.save();
                        }
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// 轻量模态框：配置可选的 OpenAI 兼容翻译 API（留空即用免 Key 默认接口）。
pub(super) fn edit_api_config(owner: HWND, cur: &OcrConfig, scale: f32) -> Option<OcrConfig> {
    struct CfgState {
        provider: TranslateProvider,
        b_prov: HWND,
        e_url: HWND,
        e_key: HWND,
        e_model: HWND,
        done: bool,
        ok: bool,
        out: OcrConfig,
    }
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut CfgState;
        if let Some(st) = unsafe { ptr.as_mut() } {
            match msg {
                WM_COMMAND => {
                    let id = (wp.0 & 0xFFFF) as i32;
                    if id == 3 {
                        st.provider = st.provider.next();
                        set_text(st.b_prov, &format!("{}  (点击切换)", st.provider.label()));
                        return LRESULT(0);
                    }
                    if id == 1 {
                        st.out = OcrConfig {
                            provider: st.provider,
                            api_url: get_text(st.e_url).trim().to_string(),
                            api_key: get_text(st.e_key).trim().to_string(),
                            model: get_text(st.e_model).trim().to_string(),
                        };
                        st.ok = true;
                        st.done = true;
                        return LRESULT(0);
                    }
                    if id == 2 {
                        st.done = true;
                        return LRESULT(0);
                    }
                }
                WM_CLOSE => {
                    st.done = true;
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    let px = |v: f32| (v * scale).round() as i32;
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let cls = w!("AirPickOcrApiCfg");
    if !REG_CFG.swap(true, Ordering::SeqCst) {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as *mut _),
            lpszClassName: cls,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
    }
    let (dw, dh) = (px(440.0), px(265.0));
    let mut or = RECT::default();
    let (dx, dy) = if unsafe { GetWindowRect(owner, &mut or).is_ok() } {
        (
            or.left + (or.right - or.left - dw) / 2,
            or.top + (or.bottom - or.top - dh) / 2,
        )
    } else {
        (200, 200)
    };
    let title = wide("翻译引擎与 API 设置");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            cls,
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            dx,
            dy,
            dw,
            dh,
            Some(owner),
            None,
            Some(hinst.into()),
            None,
        )
        .ok()?
    };
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
    let b_prov = unsafe {
        let lw = wide("翻译引擎:");
        let bw = wide(&format!("{}  (点击切换)", cur.provider.label()));
        let l = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            PCWSTR(lw.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            px(14.0),
            px(20.0),
            px(90.0),
            px(22.0),
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let b = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(bw.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            px(108.0),
            px(16.0),
            dw - px(132.0),
            px(26.0),
            Some(hwnd),
            Some(HMENU(3 as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(l, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        let _ = SendMessageW(b, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        b
    };
    let mk_row = |y: i32, lbl: &str, val: &str| unsafe {
        let lw = wide(lbl);
        let vw = wide(val);
        let l = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            PCWSTR(lw.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            px(14.0),
            y + px(4.0),
            px(90.0),
            px(22.0),
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let e = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            PCWSTR(vw.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            px(108.0),
            y,
            dw - px(132.0),
            px(24.0),
            Some(hwnd),
            None,
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let _ = SendMessageW(l, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        let _ = SendMessageW(e, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        e
    };
    let e_url = mk_row(px(54.0), "API 地址:", &cur.api_url);
    let e_key = mk_row(px(90.0), "API Key:", &cur.api_key);
    let e_model = mk_row(px(126.0), "模型名称:", &cur.model);
    let ok_w = wide("保存");
    let cancel_w = wide("取消");
    unsafe {
        let ok = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(ok_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            dw - px(176.0),
            px(176.0),
            px(74.0),
            px(28.0),
            Some(hwnd),
            Some(HMENU(1 as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        let cancel = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            PCWSTR(cancel_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            dw - px(94.0),
            px(176.0),
            px(74.0),
            px(28.0),
            Some(hwnd),
            Some(HMENU(2 as *mut _)),
            Some(hinst.into()),
            None,
        )
        .unwrap_or_default();
        for c in [ok, cancel] {
            let _ = SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        let _ = SetFocus(Some(b_prov));
    }
    let mut st = CfgState {
        provider: cur.provider,
        b_prov,
        e_url,
        e_key,
        e_model,
        done: false,
        ok: false,
        out: cur.clone(),
    };
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut st as *mut CfgState as isize);
        let _ = EnableWindow(owner, false);
        let mut msg = MSG::default();
        while !st.done && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(hwnd);
        let _ = SetForegroundWindow(owner);
    }
    st.ok.then_some(st.out)
}

fn set_text(hwnd: HWND, s: &str) {
    let w = wide(s);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
