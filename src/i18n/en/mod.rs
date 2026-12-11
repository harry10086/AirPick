// SPDX-License-Identifier: GPL-3.0-only
//! English 文案（区域分文件：设置面板 / 覆盖层与贴图 / 长截图）。

mod app;
mod longshot;
mod overlay;
mod settings;
mod studio;

pub(in crate::i18n) use app::app;
pub(super) use longshot::longshot;
pub(super) use overlay::overlay;
pub(super) use settings::settings;
pub(in crate::i18n) use studio::studio;
