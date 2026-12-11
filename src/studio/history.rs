// SPDX-License-Identifier: GPL-3.0-only
//! 图形编辑器统一历史栈（STUDIO-1）：底图（`Arc<Pixmap>`）与矢量标注列表合并快照。
//!
//! 纯矢量编辑只克隆 `Arc` 指针（几乎零额外内存）；裁剪 / 缩放 / 旋转 / 滤镜等底图操作
//! 替换为新的 `Arc<Pixmap>`，并按 `MAX_RASTER_SNAPSHOTS` 限制历史里不同底图的数量，
//! 防止 4K 大图在连续图像变换后撑爆内存。

use std::sync::Arc;

use tiny_skia::Pixmap;

use crate::editor::Object;

/// 总历史步数上限（与 `editor::MAX_HISTORY` 对齐）。
pub const MAX_HISTORY: usize = 100;
/// 撤销栈中允许保留的不同底图快照上限（保护内存）。
pub const MAX_RASTER_SNAPSHOTS: usize = 20;

#[derive(Clone)]
struct Snapshot {
    base: Arc<Pixmap>,
    objects: Vec<Object>,
}

/// 单个标签页的画布文档与撤销/重做历史。
pub struct CanvasHistory {
    base: Arc<Pixmap>,
    objects: Vec<Object>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pending: Option<Snapshot>,
    /// 距离上次保存的步数差（0 表示无未保存改动；None 表示无法通过撤销回到已保存态）。
    saved_gen: Option<isize>,
    gen_now: isize,
    /// 内容修订号：任意底图或矢量改动均递增，用于视口合成缓存失效。
    revision: u64,
}

impl CanvasHistory {
    pub fn new(base: Pixmap) -> Self {
        Self::with_objects(base, Vec::new())
    }

    /// 以已有底图与矢量标注列表初始化历史（如从快捷编辑 / 屏幕白板无损转入编辑器）。
    pub fn with_objects(base: Pixmap, objects: Vec<Object>) -> Self {
        Self {
            base: Arc::new(base),
            objects,
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
            saved_gen: Some(0),
            gen_now: 0,
            revision: 1,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn base(&self) -> &Pixmap {
        &self.base
    }

    pub fn base_arc(&self) -> Arc<Pixmap> {
        Arc::clone(&self.base)
    }

    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    pub fn objects_mut(&mut self) -> &mut [Object] {
        self.revision = self.revision.wrapping_add(1);
        &mut self.objects
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_gen != Some(self.gen_now)
    }

    pub fn mark_saved(&mut self) {
        self.saved_gen = Some(self.gen_now);
    }

    pub fn mark_dirty(&mut self) {
        self.saved_gen = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 开始一次可撤销编辑（按下拖拽或底图变换前调用）。
    pub fn begin(&mut self) {
        self.pending = Some(Snapshot {
            base: Arc::clone(&self.base),
            objects: self.objects.clone(),
        });
    }

    /// 提交编辑；`changed` 为真时压入撤销栈。
    pub fn commit(&mut self, changed: bool) {
        let Some(before) = self.pending.take() else {
            return;
        };
        if !changed {
            return;
        }
        self.push_undo(before);
    }

    pub fn push(&mut self, obj: Object) {
        self.revision = self.revision.wrapping_add(1);
        self.objects.push(obj);
    }

    pub fn remove(&mut self, index: usize) -> Object {
        self.revision = self.revision.wrapping_add(1);
        self.objects.remove(index)
    }

    /// 替换底图（供裁剪 / 缩放 / 旋转 / 滤镜使用，需配合 `begin`/`commit`）。
    pub fn replace_base(&mut self, next: Pixmap) {
        self.revision = self.revision.wrapping_add(1);
        self.base = Arc::new(next);
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let cur = Snapshot {
            base: std::mem::replace(&mut self.base, prev.base),
            objects: std::mem::replace(&mut self.objects, prev.objects),
        };
        self.redo.push(cur);
        self.gen_now -= 1;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let cur = Snapshot {
            base: std::mem::replace(&mut self.base, next.base),
            objects: std::mem::replace(&mut self.objects, next.objects),
        };
        self.undo.push(cur);
        self.gen_now += 1;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    fn push_undo(&mut self, before: Snapshot) {
        if let Some(saved) = self.saved_gen
            && saved > self.gen_now
        {
            // 在旧历史分叉后，原先的「已保存节点」位于被丢弃的 redo 分支上
            self.saved_gen = None;
        }
        self.undo.push(before);
        self.redo.clear();
        self.gen_now += 1;
        self.trim_history();
    }

    fn trim_history(&mut self) {
        while self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
        }
        // 统计撤销栈中与当前底图不同的唯一底图指针数，超限时从最旧端淘汰
        while self.distinct_rasters() > MAX_RASTER_SNAPSHOTS && !self.undo.is_empty() {
            self.undo.remove(0);
        }
    }

    fn distinct_rasters(&self) -> usize {
        let mut ptrs: Vec<*const Pixmap> = Vec::with_capacity(self.undo.len() + 1);
        ptrs.push(Arc::as_ptr(&self.base));
        for s in &self.undo {
            let p = Arc::as_ptr(&s.base);
            if !ptrs.contains(&p) {
                ptrs.push(p);
            }
        }
        ptrs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{Kind, Point, Style};

    fn blank(w: u32, h: u32) -> Pixmap {
        Pixmap::new(w, h).unwrap()
    }

    fn rect_obj(x: f32) -> Object {
        Object {
            kind: Kind::Rect {
                a: Point::new(x, 0.0),
                b: Point::new(x + 20.0, 20.0),
                radius: 0.0,
                filled: false,
            },
            style: Style::new([255, 0, 0, 255], 2.0),
        }
    }

    #[test]
    fn vector_edits_share_base_arc() {
        let mut h = CanvasHistory::new(blank(64, 64));
        let p0 = h.base_arc();
        h.begin();
        h.push(rect_obj(10.0));
        h.commit(true);
        assert!(Arc::ptr_eq(&p0, &h.base_arc()), "纯矢量编辑不应拷贝底图");
        assert!(h.is_dirty());
        assert!(h.undo());
        assert!(!h.is_dirty(), "撤销回初始态后应恢复干净");
        assert!(Arc::ptr_eq(&p0, &h.base_arc()));
    }

    #[test]
    fn raster_edit_roundtrips_with_undo_redo() {
        let mut h = CanvasHistory::new(blank(100, 80));
        h.begin();
        h.replace_base(blank(50, 40));
        h.commit(true);
        assert_eq!((h.base().width(), h.base().height()), (50, 40));
        assert!(h.undo());
        assert_eq!((h.base().width(), h.base().height()), (100, 80));
        assert!(h.redo());
        assert_eq!((h.base().width(), h.base().height()), (50, 40));
    }

    #[test]
    fn raster_history_is_bounded() {
        let mut h = CanvasHistory::new(blank(16, 16));
        for i in 0..(MAX_RASTER_SNAPSHOTS + 10) {
            h.begin();
            h.replace_base(blank(16 + (i as u32 % 4), 16));
            h.commit(true);
        }
        assert!(h.distinct_rasters() <= MAX_RASTER_SNAPSHOTS);
    }
}
