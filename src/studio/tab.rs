// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器标签页模型（STUDIO-1）：每张打开的截图 / 图片对应一个 `Tab`，
//! 独立维护底图、矢量标注、撤销栈、缩放平移与选中状态。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tiny_skia::{Color, Pixmap};

use crate::editor::Object;
use crate::render;

use super::history::CanvasHistory;

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

/// 新建空白画布的默认尺寸（16:9，兼顾演示与文档配图）。
pub const DEFAULT_CANVAS_W: u32 = 1280;
pub const DEFAULT_CANVAS_H: u32 = 720;

/// 单个编辑器标签页。
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub path: Option<PathBuf>,
    pub history: CanvasHistory,
    /// 当前视图缩放比例（1.0 = 100%）。
    pub zoom: f32,
    /// 画布中心相对视口中心的屏幕像素偏移。
    pub pan: (f32, f32),
    /// 首次绘制时自动适应视口大小。
    pub fit_pending: bool,
    /// 当前选中的标注对象索引。
    pub selected: Option<usize>,
    /// 烘焙后的画布缓存（按 `history.revision()` 失效，避免悬停/缩放时反复克隆底图与重绘对象）。
    baked_cache: Option<(u64, Pixmap)>,
    /// 美化前原底图快照 `(applied_rev, base_arc)`：允许连续点击不同色调实时切换背景，不嵌套边框、不污染撤销栈。
    pub beautify_source: Option<(u64, Arc<Pixmap>)>,
    /// 圆角前原底图快照 `(applied_rev, base_arc)`：允许用 `−`/`+` 或滚轮无损实时调整圆角大小。
    pub round_source: Option<(u64, Arc<Pixmap>)>,
}

impl Tab {
    /// 从已有像素图创建标签页（截图导入 / 剪贴板粘贴 / 打开文件）。
    pub fn from_pixmap(pixmap: Pixmap, title: String, path: Option<PathBuf>) -> Self {
        Self::from_doc(pixmap, Vec::new(), title, path)
    }

    /// 从底图与可继续编辑的矢量标注列表创建标签页（快捷编辑 / 贴图编辑 / 白板无缝转入）。
    pub fn from_doc(pixmap: Pixmap, objects: Vec<Object>, title: String, path: Option<PathBuf>) -> Self {
        let mut history = CanvasHistory::with_objects(pixmap, objects);
        // 刚截图或粘贴的图还没有落盘路径，标记为未保存；打开本地文件则默认干净。
        if path.is_none() {
            history.mark_dirty();
        }
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            title,
            path,
            history,
            zoom: 1.0,
            pan: (0.0, 0.0),
            fit_pending: true,
            selected: None,
            baked_cache: None,
            beautify_source: None,
            round_source: None,
        }
    }

    /// 创建空白白底画布。
    pub fn blank(w: u32, h: u32, title: String) -> Option<Self> {
        let mut pm = Pixmap::new(w.max(1), h.max(1))?;
        pm.fill(Color::WHITE);
        let mut tab = Self::from_pixmap(pm, title, None);
        tab.history.mark_saved();
        Some(tab)
    }

    pub fn width(&self) -> u32 {
        self.history.base().width()
    }

    pub fn height(&self) -> u32 {
        self.history.base().height()
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    pub fn objects(&self) -> &[Object] {
        self.history.objects()
    }

    pub fn selected_object(&self) -> Option<&Object> {
        self.selected.and_then(|i| self.history.objects().get(i))
    }

    /// 获取已烘焙全部矢量对象的缓存画布（底图/对象未变时零拷贝 O(1) 返回）。
    pub fn baked_ref(&mut self) -> &Pixmap {
        let rev = self.history.revision();
        let hit = self.baked_cache.as_ref().is_some_and(|(r, _)| *r == rev);
        if !hit {
            let mut out = self.history.base().clone();
            render::bake_objects(&mut out, self.history.objects(), (0, 0));
            self.baked_cache = Some((rev, out));
        }
        &self.baked_cache.as_ref().unwrap().1
    }

    /// 将当前底图与全部矢量标注烘焙为导出用像素图。
    pub fn bake(&self) -> Pixmap {
        let mut out = self.history.base().clone();
        render::bake_objects(&mut out, self.history.objects(), (0, 0));
        out
    }

    /// 撤销后校验选中索引是否越界。
    pub fn clamp_selection(&mut self) {
        if let Some(idx) = self.selected
            && idx >= self.history.objects().len()
        {
            self.selected = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Kind, Point, Style};

    #[test]
    fn blank_tab_starts_clean_and_white() {
        let tab = Tab::blank(32, 24, "Untitled".into()).unwrap();
        assert_eq!((tab.width(), tab.height()), (32, 24));
        assert!(!tab.is_dirty());
        let px = tab.history.base().pixel(0, 0).unwrap();
        assert_eq!((px.red(), px.green(), px.blue(), px.alpha()), (255, 255, 255, 255));
    }

    #[test]
    fn bake_renders_objects_onto_base() {
        let mut tab = Tab::blank(100, 100, "Test".into()).unwrap();
        tab.history.begin();
        tab.history.push(Object {
            kind: Kind::Rect {
                a: Point::new(10.0, 10.0),
                b: Point::new(50.0, 50.0),
                radius: 0.0,
                filled: true,
            },
            style: Style::new([255, 0, 0, 255], 2.0),
        });
        tab.history.commit(true);
        let baked = tab.bake();
        let px = baked.pixel(30, 30).unwrap();
        assert!(px.red() > 200 && px.green() < 20 && px.blue() < 20);
    }
}
