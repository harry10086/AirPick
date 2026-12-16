// SPDX-License-Identifier: GPL-3.0-only
//! 会话内窗口级懒缓存（CAP-6 二级 / issue #286 Phase 3）：覆盖层存活期间，按窗口缓存已展开的
//! 元素树，鼠标在同一窗口内移动 / 来回微调时直接走内存，不再每次从根重跳进程。
//!
//! **只在 worker 线程里**：线程随覆盖层销毁，缓存一并释放，不留待机状态。
//! 失效策略（findings.md）：每窗口 TTL 2 秒（从建树起算，命中不续命）；最多 4 个窗口；
//! 查询出错丢弃该窗口；0 层结果不缓存（保证 Chromium 首次建树的空结果补查仍能触发）。
//! 每个窗口的**第一次**查询不建树：Chromium 收到 UIA 请求才开始建无障碍树，第一次常常
//! 只拿到半棵树，缓存它会把半棵树固化下来（ADR 0056）。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement};

use super::debug;
use super::drill::{
    DrillError, MAX_DEPTH, NODE_BUDGET, cached_children, from_error, is_offscreen, keep_candidate, pick_candidate,
    rect_of,
};
use super::geom;
use super::geom::Rect4;

/// 每个窗口条目的存活时间（毫秒级：覆盖层显示的是冻住的一帧，但页面仍可能变化）。
const TTL: Duration = Duration::from_millis(2000);
/// 最多缓存几个窗口的树（鼠标移过窗口 → 悬停另一个 → 再回来，2 个够用，留余量）。
const MAX_WINDOWS: usize = 4;

struct Node {
    el: IUIAutomationElement,
    rect: Option<Rect4>,
    offscreen: bool,
    /// `None` = 还没展开（懒）；`Some` 空 = 已确认没有子元素。
    children: Option<Vec<usize>>,
}

/// 一个窗口的元素树根（`nodes[0]` 是窗口根元素）。
struct WindowTree {
    nodes: Vec<Node>,
}

struct Entry {
    hwnd: isize,
    created: Instant,
    tree: WindowTree,
}

/// worker 线程私有的会话缓存。`primed` 记录「已经查询过一次」的窗口（第二次才开始缓存）。
#[derive(Default)]
pub(super) struct SessionCache {
    entries: Vec<Entry>,
    primed: Vec<isize>,
}

impl SessionCache {
    fn expired(&mut self) {
        let now = Instant::now();
        self.entries.retain(|e| !is_expired(e.created, now));
        // 没被缓存命中的窗口超过 64 个就丢最早的（只是「是否见过」的标记）
        if self.primed.len() > 64 {
            let cut = self.primed.len() - 32;
            self.primed.drain(..cut);
        }
    }

    fn take_entry(&mut self, hwnd: isize) -> Option<Entry> {
        let pos = self.entries.iter().position(|e| e.hwnd == hwnd)?;
        Some(self.entries.remove(pos))
    }

    fn put_entry(&mut self, entry: Entry) {
        self.entries.push(entry);
        while self.entries.len() > MAX_WINDOWS {
            self.entries.remove(0);
        }
    }
}

/// 条目是否过期（从建树起算，命中不续命）。纯函数便于单测。
fn is_expired(created: Instant, now: Instant) -> bool {
    now.saturating_duration_since(created) >= TTL
}

/// 查询入口（worker 与集成测试共用）。行为与 Phase 2 的 `levels_at` 一致，只是同一窗口的
/// 重复查询命中内存缓存；对外仍返回「由深到浅」的层级矩形。
pub(super) fn levels_at(
    uia: &IUIAutomation,
    cache: &IUIAutomationCacheRequest,
    kids_cache: &IUIAutomationCacheRequest,
    session: &mut SessionCache,
    hwnd: isize,
    point: (i32, i32),
    frame: Rect4,
) -> Result<Vec<Rect4>, DrillError> {
    session.expired();
    let cached = session.take_entry(hwnd);
    let from_cache = cached.is_some();
    let mut entry = match cached {
        Some(e) => e,
        None => Entry {
            hwnd,
            created: Instant::now(),
            tree: build_tree(uia, cache, hwnd)?,
        },
    };
    // 出错时 `entry` 直接被丢弃（`take_entry` 已把它取出）：超时 / 失败的窗口不留在缓存里
    let mut path = query_tree(&mut entry.tree, kids_cache, point, frame)?;
    let uia_layers = !path.is_empty();
    if from_cache {
        session.put_entry(entry);
    } else if session.primed.contains(&hwnd) {
        // 第二次查询才开始缓存（第一次往往是 Chromium 刚建树的半棵 / 空树）
        if uia_layers {
            session.put_entry(entry);
        }
    } else {
        session.primed.push(hwnd);
    }
    // 一点子元素都没拿到（自绘界面 / UWP 宿主）：至少给一层「客户区」
    if path.is_empty()
        && let Some(ca) = geom::client_area(hwnd, frame)
    {
        path.push(ca);
    }
    debug(&format!(
        "点({},{}) 框 {:?} → 下钻 {} 层 {:?}",
        point.0,
        point.1,
        frame,
        path.len(),
        path
    ));
    path.reverse();
    Ok(path)
}

fn build_tree(uia: &IUIAutomation, cache: &IUIAutomationCacheRequest, hwnd: isize) -> Result<WindowTree, DrillError> {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let root = match unsafe { uia.ElementFromHandleBuildCache(h, cache) } {
        Ok(e) => e,
        Err(e) => return Err(from_error(e)),
    };
    let rect = rect_of(&root);
    let offscreen = is_offscreen(&root);
    Ok(WindowTree {
        nodes: vec![Node {
            el: root,
            rect,
            offscreen,
            children: None,
        }],
    })
}

/// 与 Phase 2 的下钻同语义：由浅到深只进「含光标、面积最小」的子元素。
fn query_tree(
    tree: &mut WindowTree,
    kids_cache: &IUIAutomationCacheRequest,
    point: (i32, i32),
    frame: Rect4,
) -> Result<Vec<Rect4>, DrillError> {
    let mut path: Vec<Rect4> = Vec::new();
    let mut cur = 0usize;
    let mut budget = NODE_BUDGET;
    for _ in 0..MAX_DEPTH {
        let Some((child, rect)) = child_at(tree, kids_cache, cur, point, &mut budget)? else {
            break;
        };
        let Some(c) = geom::clip(rect, frame) else {
            break;
        };
        // 与窗口等大的层不记进层级，但继续往下（ADR 0056）
        if c.2 < frame.2 || c.3 < frame.3 {
            path.push(c);
        }
        cur = child;
    }
    Ok(path)
}

fn child_at(
    tree: &mut WindowTree,
    kids_cache: &IUIAutomationCacheRequest,
    parent: usize,
    point: (i32, i32),
    budget: &mut usize,
) -> Result<Option<(usize, Rect4)>, DrillError> {
    let children = ensure_children(tree, parent, kids_cache, budget)?;
    if children.is_empty() {
        return Ok(None);
    }
    let rects: Vec<Option<Rect4>> = children.iter().map(|&i| tree.nodes[i].rect).collect();
    let cands: Vec<usize> = (0..children.len())
        .filter(|&p| keep_candidate(rects[p], tree.nodes[children[p]].offscreen, point))
        .collect();
    let picked = pick_candidate(&cands, &rects, |p| {
        let idx = children[p];
        Ok(!ensure_children(tree, idx, kids_cache, budget)?.is_empty())
    })?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let Some(rect) = rects[picked] else {
        return Ok(None);
    };
    Ok(Some((children[picked], rect)))
}

/// 懒展开：还没取过子元素就跨进程取一次并记进树；取过直接复用。
/// 跨进程展开仍计入本查询的 `budget`（内存命中不扣）。
fn ensure_children(
    tree: &mut WindowTree,
    idx: usize,
    kids_cache: &IUIAutomationCacheRequest,
    budget: &mut usize,
) -> Result<Vec<usize>, DrillError> {
    if let Some(c) = &tree.nodes[idx].children {
        return Ok(c.clone());
    }
    let el = tree.nodes[idx].el.clone();
    let kids = match cached_children(&el, kids_cache, budget) {
        Ok(k) => k,
        Err(e) => return Err(from_error(e)),
    };
    let mut ids = Vec::with_capacity(kids.len());
    for k in kids {
        let rect = rect_of(&k);
        let offscreen = is_offscreen(&k);
        ids.push(tree.nodes.len());
        tree.nodes.push(Node {
            el: k,
            rect,
            offscreen,
            children: None,
        });
    }
    tree.nodes[idx].children = Some(ids.clone());
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 条目 TTL：到点就过期，早一点不算。
    #[test]
    fn entry_expires_after_ttl() {
        let t0 = Instant::now();
        assert!(!is_expired(t0, t0 + TTL - Duration::from_millis(1)));
        assert!(is_expired(t0, t0 + TTL));
        assert!(is_expired(t0, t0 + TTL * 2));
    }

    /// 空会话：没缓存任何条目，取一个不存在的窗口返回 `None`。
    #[test]
    fn empty_session_has_no_entries() {
        let mut s = SessionCache::default();
        assert!(s.take_entry(42).is_none());
        s.expired();
        assert!(s.entries.is_empty());
    }
}
