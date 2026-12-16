// SPDX-License-Identifier: GPL-3.0-only
//! UIA 树的共用工具（CAP-6 二级 / ADR 0039 / ADR 0056）：一次跨进程取回子元素、
//! 候选筛选与并列分支挑选、超时错误识别。向下钻取（含会话缓存）在 `cache`。
//!
//! **不在这里做任何 COM 初始化**——`IUIAutomation` 等对象由调用方（`worker` 线程）持有，
//! 这里只跑纯遍历逻辑，所以是同步的、可单测的（除 COM 元素本身）。
//!
//! 改这里的共用逻辑时要同步改 `examples/dom-probe.rs` 的 `dig`：探针靠复制这段逻辑来复现
//! 真实行为（它量的是**无缓存**单次路径，与 `cache.rs` 的 `query_tree` 同语义），两边不同步时
//! 探针会给出**假绿灯**（issue #269 就是这么漏掉 Edge 问题的）。

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Accessibility::{IUIAutomationCacheRequest, IUIAutomationElement, UIA_E_TIMEOUT};
use windows::core::HRESULT;

use super::geom;
use super::geom::Rect4;

/// 向下最多钻几层（实测 Chromium 到按钮级要 14–16 层，见 `docs/uia-probe.md` 第七轮）。
pub(super) const MAX_DEPTH: usize = 16;
/// 一次下钻最多发起几次跨进程取子元素调用（`BuildUpdatedCache`）。
/// 按层批量预取后一层只需 1 次调用，**不再按元素个数计**——旧的 400 节点上限
/// 会在兄弟很多的容器上提前截断：光标所在元素还没扫到就停在外层容器（issue #286）。
pub(super) const NODE_BUDGET: usize = 400;
/// 面积并列时最多试几个兄弟分支（只为避开同尺寸的合成层，见 `pick_candidate`）。
const TIE_TRIES: usize = 4;

/// 下钻失败（通常是超时）：带上可读描述与「是否超时」。
/// 只有超时会在覆盖层侧触发熔断，其它错误仍按原来的空结果处理。
pub(super) struct DrillError {
    pub(super) message: String,
    pub(super) timed_out: bool,
}

impl std::fmt::Debug for DrillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// 判断 HRESULT 是否是超时：
/// - `UIA_E_TIMEOUT`（0x80131505，.NET 风格的 TimeoutException）
/// - `HRESULT_FROM_WIN32(ERROR_TIMEOUT)`（0x800705B4，实测无响应窗口返回的是这个，
///   `docs/uia-probe.md` 第四轮日志里那条「由于超时时间已过」就是它）
fn is_timeout(code: HRESULT) -> bool {
    let raw = code.0 as u32;
    raw == UIA_E_TIMEOUT || raw == 0x8007_05B4
}

pub(super) fn from_error(e: windows::core::Error) -> DrillError {
    DrillError {
        timed_out: is_timeout(e.code()),
        message: format!("{}（0x{:08X}）", e.message(), e.code().0 as u32),
    }
}

/// 一次跨进程调用取回 `parent` 的全部直接子元素（`TreeScope_Element | TreeScope_Children`
/// + `ControlViewCondition`，与 `ControlViewWalker` 同一套筛选，issue #286 按层批量预取）。
/// 没有子元素时 `GetCachedChildren` 返回空指针（windows-rs 层表现为 `code == 0` 的 Err），
/// 当作空列表，不当成失败。
pub(super) fn cached_children(
    parent: &IUIAutomationElement,
    kids_cache: &IUIAutomationCacheRequest,
    budget: &mut usize,
) -> Result<Vec<IUIAutomationElement>, windows::core::Error> {
    if *budget == 0 {
        return Ok(Vec::new());
    }
    *budget -= 1;
    let updated = unsafe { parent.BuildUpdatedCache(kids_cache) }?;
    let arr = match unsafe { updated.GetCachedChildren() } {
        Ok(a) => a,
        Err(e) if e.code() == HRESULT(0) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let n = unsafe { arr.Length() }.unwrap_or(0).max(0) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if let Ok(el) = unsafe { arr.GetElement(i as i32) } {
            out.push(el);
        }
    }
    Ok(out)
}

/// 候选筛选的纯函数部分（issue #285）：包含光标且不报告离屏。`rect` 为 `None` 或
/// `offscreen` 为真都排除；单测直接跑这里，不依赖 COM。
pub(super) fn keep_candidate(rect: Option<Rect4>, offscreen: bool, point: (i32, i32)) -> bool {
    !offscreen && rect.is_some_and(|r| geom::contains(r, point))
}

/// 从候选下标里挑一个（纯函数，issue #285）：**只在面积最小的一组里**挑能继续下钻的，
/// 都不行就取第一个（面积最小那个本身仍是一档有效层级）；`first` 也必须参与下钻检查，
/// 否则两个等大兄弟都能下钻时会漏掉它。不跨组回退——那只把「更细」换成「更粗」。
/// `can_drill` 返回 `Result`：探测超时等错误上抛，不当作「没子元素」。
pub(super) fn pick_candidate(
    cands: &[usize],
    rects: &[Option<Rect4>],
    mut can_drill: impl FnMut(usize) -> Result<bool, DrillError>,
) -> Result<Option<usize>, DrillError> {
    let Some(smallest) = cands.iter().filter_map(|&i| rects[i].map(area)).min() else {
        return Ok(None);
    };
    let tied: Vec<usize> = cands
        .iter()
        .copied()
        .filter(|&i| rects[i].is_some_and(|r| area(r) == smallest))
        .collect();
    for &i in tied.iter().take(TIE_TRIES) {
        if can_drill(i)? {
            return Ok(Some(i));
        }
    }
    Ok(tied.first().copied())
}

fn area((_, _, w, h): Rect4) -> i64 {
    w as i64 * h as i64
}

pub(super) fn rect_of(el: &IUIAutomationElement) -> Option<Rect4> {
    unsafe {
        let rc: RECT = el.CachedBoundingRectangle().ok()?;
        Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
    }
}

/// 缓存属性里查 `IsOffscreen`：查询失败（provider 不支持 / 未缓存）当作可见。
pub(super) fn is_offscreen(el: &IUIAutomationElement) -> bool {
    unsafe { el.CachedIsOffscreen().map(|v| v.as_bool()).unwrap_or(false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两种超时错误码都认（实测窗口返回 0x800705B4，不是 UIA_E_TIMEOUT）。
    #[test]
    fn timeout_codes_both_recognized() {
        assert!(is_timeout(HRESULT(UIA_E_TIMEOUT as i32)));
        assert!(is_timeout(HRESULT(0x8007_05B4u32 as i32)));
        assert!(!is_timeout(HRESULT(0x8007_0005u32 as i32))); // E_ACCESSDENIED
    }

    /// 离屏节点不参与候选（issue #285）：即使它的矩形压着光标，也不能把可见控件压掉。
    #[test]
    fn offscreen_node_is_not_a_candidate() {
        let hit = Some((10, 10, 50, 20));
        assert!(keep_candidate(hit, false, (20, 20)), "可见且含光标应保留");
        assert!(!keep_candidate(hit, true, (20, 20)), "离屏必须排除");
        assert!(!keep_candidate(hit, false, (500, 500)), "不含光标排除");
        assert!(!keep_candidate(None, false, (20, 20)), "没矩形排除");
    }

    /// 并列分支挑选（issue #285）：`first` 也要试能否下钻，两个等大兄弟都能钻时不能漏掉它。
    #[test]
    fn first_tied_branch_is_also_probed_for_children() {
        let ok = |f: fn(usize) -> bool| move |i: usize| Ok(f(i));
        let ok_all = |_| Ok(true);
        let rects = vec![Some((0, 0, 40, 20)), Some((0, 0, 40, 20)), Some((0, 0, 80, 80))];
        // 两个等大兄弟（0、1）都能下钻 → 选第一个，不跳过它选第二个
        assert_eq!(pick_candidate(&[0, 1, 2], &rects, ok_all).unwrap(), Some(0));
        // 只有第二个能下钻 → 选第二个
        assert_eq!(pick_candidate(&[0, 1, 2], &rects, ok(|i| i == 1)).unwrap(), Some(1));
        // 都不能下钻 → 取面积最小的第一个（不回退到更大的 2）
        assert_eq!(pick_candidate(&[0, 1, 2], &rects, ok(|_| false)).unwrap(), Some(0));
        // 但面积更小的另一个组优先（不跨组）
        let rects2 = vec![Some((0, 0, 80, 80)), Some((0, 0, 40, 20))];
        assert_eq!(pick_candidate(&[0, 1], &rects2, ok_all).unwrap(), Some(1));
        // 探测超时上抛，不静默回退到 tied.first()
        let err = pick_candidate(&[0, 1], &rects, |_| {
            Err(DrillError {
                message: "timeout".into(),
                timed_out: true,
            })
        });
        assert!(err.is_err(), "探测超时必须上抛");
    }
}
