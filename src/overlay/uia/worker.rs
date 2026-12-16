// SPDX-License-Identifier: GPL-3.0-only
//! UIA 查询线程（CAP-6 二级 / ADR 0039）。
//!
//! **所有 COM 对象都在这个线程里创建与使用**，跨线程只传纯数据（`Request` / `Reply`），
//! 因此没有任何 COM 编组问题。线程的生命周期 = 一次截图会话。
//!
//! 为什么必须是独立线程：实测目标进程无响应时 `ElementFromPointBuildCache` **会阻塞 10 秒**
//! （`docs/uia-probe.md` 第四轮），同步调用覆盖层的 UI 线程等于让鼠标键盘死 10 秒。
//!
//! 树遍历算法在 `drill`（单层展开 / 候选挑选）与 `cache`（会话内窗口级懒缓存），
//! 这里只管线程、请求通道与 COM 初始化。

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{
    AutomationElementMode_Full, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, TreeScope,
    TreeScope_Children, TreeScope_Element, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_ProcessIdPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::super::wndproc::WM_SNAP_RESULT;
use super::cache::{self, SessionCache};
use super::debug;
use super::geom::Rect4;

/// 一次查询请求。
pub(super) struct Request {
    /// 代次：覆盖层只认最新一次，旧回包直接丢弃。
    pub(super) seq: u64,
    /// 期望的顶层窗口（Z 序枚举得到的那个）。
    pub(super) hwnd: isize,
    /// 屏幕物理像素。
    pub(super) x: i32,
    pub(super) y: i32,
    /// 该窗口的 DWM 扩展边框：所有元素矩形都裁到它里面（见 ADR 0039 §5）。
    pub(super) frame: Rect4,
}

/// 查询回包。
pub(super) struct Reply {
    pub(super) seq: u64,
    pub(super) hwnd: isize,
    /// 由深到浅的层级矩形（已裁到窗口边框内、已去重）。空 = 这层没有更细的信息。
    pub(super) levels: Vec<Rect4>,
    pub(super) elapsed_ms: u64,
    /// 查询失败的原因（超时 / 拒绝访问 / 无效指针…）。
    pub(super) error: Option<String>,
    /// 失败是否为超时（用于熔断：短超时下耗时不到 `SLOW_MS`，但同样不该反复问）。
    pub(super) timed_out: bool,
}

/// UIA 连接 / 事务超时（毫秒）：目标无响应时不再卡默认 10 秒。
/// 下限不能低于 150ms（Chromium 首次建无障碍树早期实测 50–75ms；issue #286 实测 159–219ms，
/// 按层批量预取后降到 ~37ms），200ms 留余量又不至于卡住交互。
const UIA_TIMEOUT_MS: u32 = 200;

/// 请求通道深度 1：覆盖层永远只留最新一条，worker 忙时旧请求直接丢。
pub(super) struct Worker {
    tx: SyncSender<Request>,
    /// 回包槽：worker 写、覆盖层在 `WM_SNAP_RESULT` 里取。
    pub(super) replies: Arc<Mutex<Option<Reply>>>,
    _thread: std::thread::JoinHandle<()>,
}

impl Worker {
    /// 起线程并**先做一次废查询预热**：实测首次查询要 20–40ms（provider 启动），
    /// 趁覆盖层淡入那 120ms 先付掉，别让用户第一次悬停撞上。
    pub(super) fn spawn(overlay: HWND) -> Self {
        let (tx, rx) = sync_channel::<Request>(1);
        let replies: Arc<Mutex<Option<Reply>>> = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&replies);
        // `HWND` 不是 `Send`：跨线程只传原生值，在 worker 里重建
        let raw = overlay.0 as isize;
        let thread = std::thread::spawn(move || {
            let overlay = HWND(raw as *mut core::ffi::c_void);
            run(rx, overlay, slot)
        });
        Self {
            tx,
            replies,
            _thread: thread,
        }
    }

    /// 投递查询（不阻塞）。返回是否真的进了通道：通道满说明 worker 正忙，
    /// 这一次直接放弃——调用方也就不该把它的代次当成「待回包」。
    pub(super) fn send(&self, req: Request) -> bool {
        self.tx.try_send(req).is_ok()
    }
}

/// worker 主循环：COM 初始化一次，之后逐条处理请求直到通道关闭。
fn run(rx: Receiver<Request>, overlay: HWND, replies: Arc<Mutex<Option<Reply>>>) {
    let Some((uia, cache, kids_cache)) = init_uia() else {
        return;
    };
    // 预热：拿一个必然失败的坐标做一次转移，让 provider 提前起来
    let _ = unsafe {
        uia.ElementFromPointBuildCache(
            POINT {
                x: i32::MIN,
                y: i32::MIN,
            },
            &cache,
        )
    };

    let mut session = SessionCache::default();
    while let Ok(req) = rx.recv() {
        let t0 = Instant::now();
        let (levels, error, timed_out) = match cache::levels_at(
            &uia,
            &cache,
            &kids_cache,
            &mut session,
            req.hwnd,
            (req.x, req.y),
            req.frame,
        ) {
            Ok(levels) => (levels, None, false),
            Err(e) => (Vec::new(), Some(e.message), e.timed_out),
        };
        let reply = Reply {
            seq: req.seq,
            hwnd: req.hwnd,
            levels,
            elapsed_ms: t0.elapsed().as_millis() as u64,
            error,
            timed_out,
        };
        debug(&format!(
            "seq={} 点({},{}) → 层级 {} 耗时 {}ms 错误 {:?}",
            reply.seq,
            req.x,
            req.y,
            reply.levels.len(),
            reply.elapsed_ms,
            reply.error
        ));
        if let Ok(mut slot) = replies.lock() {
            *slot = Some(reply);
        }
        debug(&format!("seq={} 已回包并唤醒覆盖层", req.seq));
        unsafe {
            // 唤醒覆盖层（不跨线程碰任何 Overlay 状态）
            let _ = PostMessageW(Some(overlay), WM_SNAP_RESULT, WPARAM(0), LPARAM(0));
        }
    }
}

/// COM + UIA 一次初始化（worker 线程与集成测试共用）。
///
/// 用 `CUIAutomation8`（`IUIAutomation2`）并设置 200ms 连接 / 事务超时：
/// 旧 `CUIAutomation` 的默认超时是 10 秒，目标无响应时整个 worker 会被卡住
/// （`docs/uia-probe.md` 第四轮）。
fn init_uia() -> Option<(IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCacheRequest)> {
    unsafe {
        // UIA 客户端用 MTA：不要求消息泵，且允许在 worker 线程里自由调用
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let uia: IUIAutomation2 = match unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) } {
        Ok(u) => u,
        // 初始化失败（极罕见）：退回「只有整窗」——不报错、不卡
        Err(e) => {
            debug(&format!("CoCreateInstance(CUIAutomation8) 失败：{}", e.message()));
            return None;
        }
    };
    // 设置失败（理论上 Win10+ 不会）仍继续用默认超时，功能不退化成「无控件级」
    if let Err(e) = unsafe { uia.SetConnectionTimeout(UIA_TIMEOUT_MS) } {
        debug(&format!("SetConnectionTimeout 失败：{}", e.message()));
    }
    if let Err(e) = unsafe { uia.SetTransactionTimeout(UIA_TIMEOUT_MS) } {
        debug(&format!("SetTransactionTimeout 失败：{}", e.message()));
    }
    let uia: IUIAutomation = uia.into();
    let cache = match build_cache(&uia) {
        Some(c) => c,
        None => {
            debug("CreateCacheRequest 失败");
            return None;
        }
    };
    let kids_cache = match build_kids_cache(&uia) {
        Some(c) => c,
        None => {
            debug("CreateCacheRequest(kids) 失败");
            return None;
        }
    };
    Some((uia, cache, kids_cache))
}

/// 缓存请求：一次跨进程往返取回全部需要的属性。
/// **必须是 `Full`**：`None` 模式下元素不保留 underlying element，树导航（上溯父级）会报「无效指针」。
fn build_cache(uia: &IUIAutomation) -> Option<IUIAutomationCacheRequest> {
    let filter = unsafe { uia.CreateTrueCondition() }.ok()?;
    build_request(uia, filter)
}

/// 按层批量预取的缓存请求（issue #286）：`TreeScope_Element | TreeScope_Children` +
/// `ControlViewCondition`，让一次 `BuildUpdatedCache` 就把当前节点的全部直接子元素拖回来，
/// 取代逐兄弟 `GetNextSiblingElementBuildCache`（每个兄弟一次跨进程调用）。
/// `ControlViewCondition` 与原先的 `ControlViewWalker` 是同一套筛选，否则会多出 RawView 节点。
fn build_kids_cache(uia: &IUIAutomation) -> Option<IUIAutomationCacheRequest> {
    let filter = unsafe { uia.ControlViewCondition() }.ok()?;
    let c = build_request(uia, filter);
    if let Some(c) = &c {
        // `TreeScope` 没有实现 `BitOr`，只能手写位或
        let _ = unsafe { c.SetTreeScope(TreeScope(TreeScope_Element.0 | TreeScope_Children.0)) };
    }
    c
}

fn build_request(
    uia: &IUIAutomation,
    filter: windows::Win32::UI::Accessibility::IUIAutomationCondition,
) -> Option<IUIAutomationCacheRequest> {
    unsafe {
        let c = uia.CreateCacheRequest().ok()?;
        for prop in [
            UIA_BoundingRectanglePropertyId,
            UIA_ControlTypePropertyId,
            UIA_NamePropertyId,
            UIA_ClassNamePropertyId,
            UIA_ProcessIdPropertyId,
            UIA_IsOffscreenPropertyId,
        ] {
            let _ = c.AddProperty(prop);
        }
        let _ = c.SetAutomationElementMode(AutomationElementMode_Full);
        let _ = c.SetTreeFilter(&filter);
        Some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GetClassNameW, GetTopWindow, GetWindow, GetWindowTextW, IsIconic, IsWindowVisible,
    };

    /// 真桌面集成测试（需手动触发）：逐个可见顶层窗口，取中心点跑一次下钻，
    /// 打印层级数与层级矩形。控件级不对劲时先跑它：
    /// 层级 0 = 该程序不暴露子元素（或窗口元素都拿不到），有层级 = 能下钻。
    /// 因为现在是从 `ElementFromHandle` 往下走，**即使窗口被遮住也能测**（与截图时的行为一致）。
    /// `cargo test -- --ignored --nocapture uia_query_each_window`
    #[test]
    #[ignore = "需要真实桌面"]
    fn uia_query_each_window() {
        let Some((uia, cache, kids_cache)) = init_uia() else {
            panic!("UIA 初始化失败");
        };
        let mut session = SessionCache::default();
        let mut hwnd = unsafe { GetTopWindow(None) }.unwrap_or_default();
        let mut seen = 0;
        while !hwnd.is_invalid() {
            if unsafe { IsWindowVisible(hwnd).as_bool() } && !unsafe { IsIconic(hwnd).as_bool() } {
                let class = class_of(hwnd);
                if let Some(frame) = dwm_frame(hwnd)
                    && frame.2 > 40
                    && frame.3 > 40
                {
                    let t0 = Instant::now();
                    let result = cache::levels_at(
                        &uia,
                        &cache,
                        &kids_cache,
                        &mut session,
                        hwnd.0 as isize,
                        (frame.0 + frame.2 / 2, frame.1 + frame.3 / 2),
                        frame,
                    );
                    let (levels, err) = match &result {
                        Ok(l) => (l.as_slice(), None),
                        Err(e) => (&[][..], Some(format!("{} 超时={}", e.message, e.timed_out))),
                    };
                    if !levels.is_empty() || err.is_some() {
                        println!(
                            "{} 框{}x{}@{},{} → 层级 {} {:?} 耗时 {}ms 错误 {:?}",
                            class,
                            frame.2,
                            frame.3,
                            frame.0,
                            frame.1,
                            levels.len(),
                            levels.first(),
                            t0.elapsed().as_millis(),
                            err
                        );
                    }
                    seen += 1;
                }
            }
            hwnd = match unsafe { GetWindow(hwnd, GW_HWNDNEXT) } {
                Ok(h) => h,
                Err(_) => break,
            };
        }
        println!("共 {seen} 个窗口");
    }

    /// 真桌面集成测试（需手动触发）：**浏览器里的网页元素**能不能下钻到按钮级（issue #269）。
    ///
    /// 把浏览器窗口铺满屏幕、光标停在正文里某个按钮上再跑：
    /// `cargo test -- --ignored --nocapture web_element`
    ///
    /// 判据：至少有一个浏览器窗口的层级数 > 6（越过浏览器自己的 UI 框架就说明进到 DOM 了），
    /// 且最深层矩形比整窗小。修前这里的层级恒为 1。
    #[test]
    #[ignore = "需要真实桌面 + 一个浏览器窗口"]
    fn web_element_drill_down_reaches_dom() {
        let Some((uia, cache, kids_cache)) = init_uia() else {
            panic!("UIA 初始化失败");
        };
        let mut session = SessionCache::default();
        let mut hwnd = unsafe { GetTopWindow(None) }.unwrap_or_default();
        let mut best = 0usize;
        while !hwnd.is_invalid() {
            if unsafe { IsWindowVisible(hwnd).as_bool() } && !unsafe { IsIconic(hwnd).as_bool() } {
                let class = class_of(hwnd);
                // 只测浏览器：Chromium 系（Chrome / Edge）窗口类都是 `Chrome_WidgetWin_1`
                if class.contains("Chrome_WidgetWin") {
                    let title = window_title(hwnd);
                    // **必须用 DWM 扩展边框**：跟 `snap::hit` 与下钻的口径一致，
                    // 用 `GetWindowRect` 会多出阴影，于是「与窗口等大就跳过」那条判不出来，
                    // 测试会比真实截图宽松（上一版就是这么漏掉 Edge 问题的）。
                    let Some(frame) = dwm_frame(hwnd) else {
                        continue;
                    };
                    if frame.2 > 40 && frame.3 > 40 {
                        // 采窗口内的多点：浏览器自己的工具栏会先命中，只有正文区能进 DOM
                        for (ix, iy) in [(2, 3), (4, 4), (6, 5), (4, 7)] {
                            let x = frame.0 + frame.2 * ix / 8;
                            let y = frame.1 + frame.3 * iy / 8;
                            let t0 = Instant::now();
                            let levels = cache::levels_at(
                                &uia,
                                &cache,
                                &kids_cache,
                                &mut session,
                                hwnd.0 as isize,
                                (x, y),
                                frame,
                            )
                            .unwrap_or_default();
                            println!(
                                "{class} [{title}] 点({x},{y}) → 层级 {} 耗时 {}ms 最深 {:?}",
                                levels.len(),
                                t0.elapsed().as_millis(),
                                levels.first()
                            );
                            best = best.max(levels.len());
                        }
                    }
                }
            }
            hwnd = match unsafe { GetWindow(hwnd, GW_HWNDNEXT) } {
                Ok(h) => h,
                Err(_) => break,
            };
        }
        assert!(
            best > 6,
            "浏览器里应能越过 UI 框架进到 DOM（层级 > 6），实测最多 {best} 层；\
             确认有一个浏览器窗口开着且正文不为空"
        );
    }

    fn class_of(h: HWND) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(h, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn window_title(h: HWND) -> String {
        let mut buf = [0u16; 160];
        let n = unsafe { GetWindowTextW(h, &mut buf) };
        let s = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        s.chars().take(28).collect()
    }

    /// DWM 扩展边框（与 `overlay::snap::hit` 同一口径）。
    fn dwm_frame(h: HWND) -> Option<Rect4> {
        let mut rc = RECT::default();
        unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rc).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .ok()?;
        let (w, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        (w > 0 && ht > 0).then_some((rc.left, rc.top, w, ht))
    }

    // 矩形工具（`clip` / `contains` / 客户区兜底）的用例已随实现搬到 `uia::geom`。
}
