// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器下拉菜单与系统原生选择器（STUDIO-8）：
//! - 文件汉堡菜单；
//! - 常用中英文字体优先列表 + Windows 原生 `ChooseFontW` 全量字体选择器；
//! - Windows 原生 `ChooseColorW` 调色板选择器。

use std::sync::Arc;

use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::LOGFONTW;
use windows::Win32::UI::Controls::Dialogs::{
    CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CF_INITTOLOGFONTSTRUCT, CF_SCREENFONTS, CHOOSECOLORW, CHOOSEFONTW,
    ChooseColorW, ChooseFontW,
};

use crate::app::popmenu::{self, Item};
use crate::editor::Kind;
use crate::i18n::StudioKey as K;

use super::layout::Cmd;
use super::state::Studio;

/// 优先置顶的常用中英文字体（实际只展示本机已安装的项）。
const PREFERRED_FONTS: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "微软雅黑",
    "SimHei",
    "黑体",
    "SimSun",
    "宋体",
    "KaiTi",
    "楷体",
    "FangSong",
    "仿宋",
    "PingFang SC",
    "Noto Sans SC",
    "Segoe UI",
    "Arial",
    "Calibri",
    "Consolas",
    "Times New Roman",
    "Georgia",
    "Verdana",
];

impl Studio {
    pub(super) fn open_file_menu(&mut self) {
        let items = vec![
            Item {
                id: 1,
                text: K::TipNewBlank.text(),
                separator_before: false,
            },
            Item {
                id: 2,
                text: K::TipOpenFile.text(),
                separator_before: false,
            },
            Item {
                id: 3,
                text: K::TipPasteTab.text(),
                separator_before: false,
            },
            Item {
                id: 4,
                text: K::TipNewCapture.text(),
                separator_before: false,
            },
            Item {
                id: 8,
                text: "快捷截图编辑",
                separator_before: false,
            },
            Item {
                id: 5,
                text: K::TipSave.text(),
                separator_before: true,
            },
            Item {
                id: 6,
                text: K::TipSaveAs.text(),
                separator_before: false,
            },
            Item {
                id: 7,
                text: crate::i18n::AppKey::TraySettings.text(),
                separator_before: true,
            },
        ];
        let r = self.layout().win_menu;
        let (ax, ay) = client_to_screen(self.hwnd, r.x + 2, r.y + r.h);
        if let Some(id) = popmenu::popup_at(self.hwnd, items, self.opts.palette, ax, ay) {
            if id == 7 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(self.main_hwnd),
                        crate::app::WM_OPEN_SETTINGS,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
                return;
            }
            let cmd = match id {
                1 => Cmd::NewBlank,
                2 => Cmd::OpenFile,
                3 => Cmd::PasteTab,
                4 => Cmd::NewCapture,
                8 => Cmd::QuickCapture,
                5 => Cmd::Save,
                6 => Cmd::SaveAs,
                _ => return,
            };
            self.execute(cmd);
        }
    }

    pub(super) fn open_font_menu(&mut self) {
        let fams = crate::render::fonts::families();
        let mut picks: Vec<&'static str> = Vec::new();
        for &pref in PREFERRED_FONTS {
            if let Some(found) = fams.iter().find(|f| f.eq_ignore_ascii_case(pref))
                && !picks.contains(&found.as_str())
            {
                picks.push(found.as_str());
            }
        }
        for f in fams {
            if picks.len() >= 18 {
                break;
            }
            if !picks.contains(&f.as_str()) {
                picks.push(f.as_str());
            }
        }
        let mut items: Vec<Item> = picks
            .iter()
            .enumerate()
            .map(|(i, &name)| Item {
                id: i + 1,
                text: name,
                separator_before: false,
            })
            .collect();
        let more_id = items.len() + 1;
        items.push(Item {
            id: more_id,
            text: K::FontMoreSystem.text(),
            separator_before: true,
        });
        let lay = self.layout();
        let anchor = lay
            .items
            .iter()
            .find(|(_, c)| *c == Cmd::MenuFont)
            .map(|(r, _)| (r.x, r.y + r.h))
            .unwrap_or((10, 76));
        let (ax, ay) = client_to_screen(self.hwnd, anchor.0, anchor.1);
        let Some(id) = popmenu::popup_at(self.hwnd, items, self.opts.palette, ax, ay) else {
            return;
        };
        let chosen = if id == more_id {
            pick_system_font(self.hwnd, &self.font_family)
        } else {
            picks.get(id - 1).map(|s| s.to_string())
        };
        if let Some(name) = chosen {
            self.apply_font_family(Arc::from(name.as_str()));
        }
    }

    fn apply_font_family(&mut self, fam: Arc<str>) {
        self.font_family = fam.clone();
        if let Some(t) = self.active_tab_mut()
            && let Some(idx) = t.selected
            && matches!(t.history.objects().get(idx).map(|o| &o.kind), Some(Kind::Text { .. }))
        {
            t.history.begin();
            if let Kind::Text { font_family, .. } = &mut t.history.objects_mut()[idx].kind {
                *font_family = fam;
            }
            crate::render::text::remeasure(&mut t.history.objects_mut()[idx].kind);
            t.history.commit(true);
        }
    }

    /// 打开 Windows 原生调色板选择任意 RGB 颜色，并立即应用到当前选中对象。
    pub(super) fn pick_custom_color(&mut self) {
        let cur = self.swatch_color(self.color_idx);
        let mut custom = [COLORREF(0x00FF_FFFF); 16];
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: self.hwnd,
            rgbResult: COLORREF(cur[0] as u32 | ((cur[1] as u32) << 8) | ((cur[2] as u32) << 16)),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_FULLOPEN | CC_RGBINIT | CC_ANYCOLOR,
            ..Default::default()
        };
        if unsafe { ChooseColorW(&mut cc) }.as_bool() {
            let v = cc.rgbResult.0;
            let col = [(v & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, ((v >> 16) & 0xFF) as u8, 255];
            self.custom_color = Some(col);
            self.use_gradient = false;
            if let Some(t) = self.active_tab_mut()
                && let Some(idx) = t.selected
            {
                t.history.begin();
                if let Some(obj) = t.history.objects_mut().get_mut(idx) {
                    obj.style.color = col;
                    obj.style.gradient = None;
                }
                t.history.commit(true);
            }
        }
    }
}

fn client_to_screen(hwnd: windows::Win32::Foundation::HWND, x: i32, y: i32) -> (i32, i32) {
    let mut pt = windows::Win32::Foundation::POINT { x, y };
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

fn pick_system_font(hwnd: windows::Win32::Foundation::HWND, current: &str) -> Option<String> {
    let mut lf = LOGFONTW::default();
    for (i, u) in current.encode_utf16().take(31).enumerate() {
        lf.lfFaceName[i] = u;
    }
    let mut cf = CHOOSEFONTW {
        lStructSize: std::mem::size_of::<CHOOSEFONTW>() as u32,
        hwndOwner: hwnd,
        lpLogFont: &mut lf,
        Flags: CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT,
        ..Default::default()
    };
    if unsafe { ChooseFontW(&mut cf) }.as_bool() {
        let end = lf
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(lf.lfFaceName.len());
        let name = String::from_utf16_lossy(&lf.lfFaceName[..end]).trim().to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}
