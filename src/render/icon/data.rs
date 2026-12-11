// SPDX-License-Identifier: GPL-3.0-only
//! 图标资源表：编译期嵌入 `assets/icons/ui/` 下的 SVG。
//! 文件名即变体名的小写形式，新增图标时同时改这里与资源目录（见该目录 README）。

macro_rules! icon_table {
    ($($name:ident => $path:literal),* $(,)?) => {
        /// 界面图标。绘制入口见 `crate::render::icon::draw`。
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Icon {
            $($name),*
        }

        impl Icon {
            /// 全部图标，顺序与资源表一致（测试用）。
            pub const ALL: &'static [Icon] = &[$(Icon::$name),*];

            /// 嵌入的 SVG 源文本。
            pub fn source(self) -> &'static str {
                match self {
                    $(Icon::$name => include_str!(concat!("../../../assets/icons/ui/", $path)),)*
                }
            }
        }
    };
}

icon_table! {
    // 覆盖层工具栏（EDT-7 / EDT-1 / EDT-4 / PIN-1 / M4 / OUT-1 / OUT-2）
    // ADR 0036：移动（指针）——四向箭头，与移动光标（IDC_SIZEALL）同形（占位几何，见 assets/icons/ui/README.md）
    Move => "toolbar/move.svg",
    Rect => "toolbar/rect.svg",
    Arrow => "toolbar/arrow.svg",
    Text => "toolbar/text.svg",
    Highlight => "toolbar/highlight.svg",
    Blur => "toolbar/blur.svg",
    Glow => "toolbar/glow.svg",
    Number => "toolbar/number.svg",
    // EDT-13/14/15 新增工具的图标（当前为占位几何形状，待替换为 Material Symbols）
    Line => "toolbar/line.svg",
    Ellipse => "toolbar/ellipse.svg",
    Freehand => "toolbar/freehand.svg",
    // EDT-23：水印（项目自制图形，见 assets/icons/ui/README.md）
    Watermark => "toolbar/watermark.svg",
    Fill => "toolbar/fill.svg",
    Undo => "toolbar/undo.svg",
    Redo => "toolbar/redo.svg",
    Pin => "toolbar/pin.svg",
    Longshot => "toolbar/longshot.svg",
    Studio => "toolbar/studio.svg",
    Mosaic => "toolbar/mosaic.svg",
    Eyedropper => "toolbar/eyedropper.svg",
    Sticker => "toolbar/sticker.svg",
    Copy => "toolbar/copy.svg",
    Save => "toolbar/save.svg",
    // OUT-2 / ADR 0041：快速保存（箭头落入托盘，与「保存（另存为）」的磁盘图标区分开）
    QuickSave => "toolbar/quick_save.svg",
    Bold => "toolbar/bold.svg",
    Italic => "toolbar/italic.svg",
    Minus => "toolbar/minus.svg",
    Plus => "toolbar/plus.svg",
    // 状态图标：长截图状态条的取消；完成已统一为复制图标（与工具栏文件组一致）
    Check => "status/check.svg",
    Cross => "status/cross.svg",
    // 设置面板行内按钮（SYS-2）
    Delete => "panel/delete.svg",
}
