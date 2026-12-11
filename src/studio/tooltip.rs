// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器工具栏悬停提示气泡（STUDIO-5）：
//! 鼠标悬停在任意工具/命令按钮上时，在按钮下方绘制带边框的紧凑气泡，显示名称与快捷键。

use tiny_skia::{Pixmap, Transform};

use crate::editor::{Point, Tool};
use crate::i18n::{Lang, OverlayKey as O, StudioKey as K};
use crate::overlay::geometry::SelRect;
use crate::overlay::shape::rounded_rect;
use crate::render::text::{self, FontSpec};
use crate::theme::Palette;

use super::layout::{Cmd, Hit, Layout};

/// 返回按钮对应的悬浮提示文案。
pub(super) fn tip_text(hit: Hit) -> Option<&'static str> {
    match hit {
        Hit::WinMenu => Some(K::MenuFile.text()),
        Hit::TabNew => Some(K::TipNewTab.text()),
        Hit::WinMin => Some(K::TipWinMin.text()),
        Hit::WinMax => Some(K::TipWinMax.text()),
        Hit::WinClose => Some(K::TipWinClose.text()),
        Hit::Cmd(cmd) => cmd_tip(cmd),
        _ => None,
    }
}

fn cmd_tip(cmd: Cmd) -> Option<&'static str> {
    Some(match cmd {
        Cmd::MenuFont => return None,
        Cmd::ToggleImageBar => K::MenuImage.text(),
        Cmd::ToggleEffectsBar => K::MenuEffects.text(),
        Cmd::ToggleLineBar => O::TipLineStyle.text(),
        Cmd::SetLineStyle(crate::editor::LineStyle::Solid) => K::LineSolid.text(),
        Cmd::SetLineStyle(crate::editor::LineStyle::Dashed) => K::LineDashed.text(),
        Cmd::SetLineStyle(crate::editor::LineStyle::DashDot) => K::LineDashDot.text(),
        Cmd::SetBadgeMark(_) => K::TipStamp.text(),
        Cmd::ToggleBadgeInvert => K::BtnInvert.text(),
        Cmd::SetBlurMosaic(false) => K::BlurGaussian.text(),
        Cmd::SetBlurMosaic(true) => K::BlurMosaic.text(),
        Cmd::SetRectRounded(false) => K::RectSharp.text(),
        Cmd::SetRectRounded(true) => K::RectRounded.text(),
        Cmd::SetArrowHead(crate::editor::ArrowHead::Solid) => K::ArrowStandard.text(),
        Cmd::SetArrowHead(crate::editor::ArrowHead::Concave) => K::ArrowConcave.text(),
        Cmd::SetArrowHead(crate::editor::ArrowHead::Open) => K::ArrowOpen.text(),
        Cmd::SetArrowTail(crate::editor::ArrowTail::None) => K::TailNone.text(),
        Cmd::SetArrowTail(crate::editor::ArrowTail::Arrow) => K::ArrowDouble.text(),
        Cmd::SetArrowTail(crate::editor::ArrowTail::Dot) => K::ArrowDot.text(),
        Cmd::SetGlowEllipse(false) => K::GlowRect.text(),
        Cmd::SetGlowEllipse(true) => K::GlowCircle.text(),
        Cmd::EditWaterText => K::BtnEditWaterText.text(),
        Cmd::PickWaterImage => O::WaterPickImage.text(),
        Cmd::SetWaterImage(false) => O::WaterText.text(),
        Cmd::SetWaterImage(true) => O::WaterImage.text(),
        Cmd::PickColor => K::TipMoreColor.text(),
        Cmd::SetWaterTile(false) => O::WaterSingle.text(),
        Cmd::SetWaterTile(true) => O::WaterTile.text(),
        Cmd::NewBlank => K::TipNewBlank.text(),
        Cmd::OpenFile => K::TipOpenFile.text(),
        Cmd::PasteTab => K::TipPasteTab.text(),
        Cmd::NewCapture => K::TipNewCapture.text(),
        Cmd::QuickCapture => "切换到快捷编辑模式并截图（后续截图也将保持快捷编辑模式）",
        Cmd::Save => K::TipSave.text(),
        Cmd::SaveAs => K::TipSaveAs.text(),
        Cmd::Copy => K::TipCopy.text(),
        Cmd::Pin => K::TipPin.text(),
        Cmd::Undo => O::TipUndo.text(),
        Cmd::Redo => O::TipRedo.text(),
        Cmd::DeleteObj => K::TipDeleteObj.text(),
        Cmd::Move => K::TipSelectMove.text(),
        Cmd::Tool(Tool::Rect) => O::TipToolRect.text(),
        Cmd::Tool(Tool::Arrow) => O::TipToolArrow.text(),
        Cmd::Tool(Tool::Text) => O::TipToolText.text(),
        Cmd::Tool(Tool::Highlight) => O::TipToolHighlight.text(),
        Cmd::Tool(Tool::Blur) => O::TipToolBlur.text(),
        Cmd::Tool(Tool::Glow) => O::TipToolGlow.text(),
        Cmd::Tool(Tool::Number) => K::TipStamp.text(),
        Cmd::Tool(Tool::Line) => O::TipToolLine.text(),
        Cmd::Tool(Tool::Ellipse) => O::TipToolEllipse.text(),
        Cmd::Tool(Tool::Freehand) => O::TipToolFreehand.text(),
        Cmd::Tool(Tool::Watermark) => O::TipToolWatermark.text(),
        Cmd::Eyedropper => K::TipEyedropper.text(),
        Cmd::InsertImage => K::TipSticker.text(),
        Cmd::Ocr => K::TipOcr.text(),
        Cmd::Swatch(_) => crate::i18n::SettingsKey::GroupColors.text(),
        Cmd::Gradient => crate::i18n::SettingsKey::SlotGradient.text(),
        Cmd::ToggleFill => O::TipFill.text(),
        Cmd::ToggleBold => "B",
        Cmd::ToggleItalic => "I",
        Cmd::ToggleVertical => K::TipTextVertical.text(),
        Cmd::ParamDec => K::TipStrokeDec.text(),
        Cmd::ParamInc => K::TipStrokeInc.text(),
        Cmd::Crop | Cmd::CropApply | Cmd::CropCancel => K::TipCrop.text(),
        Cmd::RotateCcw => K::TipRotateCcw.text(),
        Cmd::RotateCw => K::TipRotateCw.text(),
        Cmd::FlipH => K::TipFlipH.text(),
        Cmd::FlipV => K::TipFlipV.text(),
        Cmd::ResizeApply | Cmd::ResizeDec | Cmd::ResizeInc => K::TipResizeHalf.text(),
        Cmd::ExpandApply | Cmd::ExpandDec | Cmd::ExpandInc => K::TipExpandCanvas.text(),
        Cmd::ToggleCanvasTransparent => "切换扩边 / 拖动画布新增区域的背景色（透明 / 白色）",
        Cmd::Beautify | Cmd::SetBeautifyBg(_) => K::TipBeautify.text(),
        Cmd::Grayscale => K::TipGrayscale.text(),
        Cmd::Invert => K::TipInvert.text(),
        Cmd::Sharpen => K::TipSharpen.text(),
        Cmd::Brighten => K::TipBrighten.text(),
        Cmd::RoundCorners => K::TipRoundCorners.text(),
        Cmd::ZoomOut => K::TipZoomOut.text(),
        Cmd::ZoomReset => K::TipZoomReset.text(),
        Cmd::ZoomIn => K::TipZoomIn.text(),
        Cmd::ZoomFit => K::TipZoomFit.text(),
    })
}

/// 在当前悬停按钮下方绘制悬浮提示气泡（自动夹回窗口左右边界）。
pub(super) fn draw_tooltip(dst: &mut Pixmap, lay: &Layout, hover: Option<Hit>, p: &Palette, s: f32) {
    let Some(hit) = hover else { return };
    let Some(label) = tip_text(hit) else { return };
    let Some(anchor) = hit_rect(lay, hit) else { return };

    let fam: std::sync::Arc<str> = std::sync::Arc::from(Lang::ui_family(crate::i18n::current()));
    let font = FontSpec::from_parts(&fam, 11.5 * s, false, false);
    let (tw, th) = text::measure(label, &font);
    let pad_x = (8.0 * s).round() as i32;
    let pad_y = (4.0 * s).round() as i32;
    let bw = tw.ceil() as i32 + pad_x * 2;
    let bh = th.ceil() as i32 + pad_y * 2;
    let max_x = (dst.width() as i32 - bw - (6.0 * s) as i32).max(4);
    let bx = (anchor.x + (anchor.w - bw) / 2).clamp(4, max_x);
    let by = anchor.y + anchor.h + (4.0 * s).round() as i32;
    let box_r = SelRect {
        x: bx,
        y: by,
        w: bw,
        h: bh,
    };

    let dark = p.bg[0] < 128;
    let bg = if dark { [20, 20, 22, 248] } else { [255, 255, 255, 250] };
    rounded_rect(dst, box_r, 5.0 * s, bg, Some(p.border));
    text::draw(
        dst,
        Point::new((bx + pad_x) as f32, (by + pad_y) as f32),
        label,
        &font,
        p.text,
        Transform::identity(),
    );
}

fn hit_rect(lay: &Layout, hit: Hit) -> Option<SelRect> {
    match hit {
        Hit::WinMenu => Some(lay.win_menu),
        Hit::TabNew => Some(lay.tab_new),
        Hit::WinMin => Some(lay.win_min),
        Hit::WinMax => Some(lay.win_max),
        Hit::WinClose => Some(lay.win_close),
        Hit::Cmd(cmd) => lay.items.iter().find(|(_, c)| *c == cmd).map(|(r, _)| *r),
        _ => None,
    }
}
