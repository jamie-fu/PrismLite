//! 微信同款智能窗口与 UI 区域自动吸附引擎
//! - 阶段 1（同步，< 2ms）：收集全部显示器整屏兜底矩形 + Z-Order 可见顶层窗口（含任务栏）+ Win32 子控件
//! - 阶段 2（后台异步，不阻塞主线程）：通过 Windows 原生 UI Automation 采集当前屏可见窗口内部的子面板/正文/侧栏/卡片/按钮等 UI 区块，分批通过 PostMessage 回传
//! - 命中策略：严格按顶层窗口 Z-Order 遮挡不穿透，优先命中鼠标下最小合理区域，并支持滚轮在子区域↔父容器↔整窗之间逐级切换

use std::collections::VecDeque;
use std::mem::size_of;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

/// 单个可见顶层窗口及其内部可吸附子区域（均为虚拟桌面相对物理像素坐标 0..vw, 0..vh）
#[derive(Clone, Debug)]
pub struct SnapWindow {
    pub hwnd_raw: isize,
    pub rect: RECT,
    pub children: Vec<RECT>,
}

/// 屏幕吸附索引：顶层窗口按 Z-Order 从前到后排列，monitors 用于桌面空白处整屏兜底
#[derive(Clone, Debug, Default)]
pub struct SnapIndex {
    pub windows: Vec<SnapWindow>,
    pub monitors: Vec<RECT>,
}

/// 后台 UIA 采集增量回传载荷：(hwnd_raw, 新采集到的相对坐标子区域列表)
pub struct SnapUiaBatch {
    pub updates: Vec<(isize, Vec<RECT>)>,
}

impl SnapIndex {
    /// 同步瞬间采集（< 2ms）：显示器矩形 + Z-Order 顶层窗口（含任务栏）+ Win32 子控件
    pub fn collect_fast(vx: i32, vy: i32, vw: i32, vh: i32) -> Self {
        let mut monitors = collect_monitors(vx, vy, vw, vh);
        if monitors.is_empty() {
            monitors.push(RECT {
                left: 0,
                top: 0,
                right: vw,
                bottom: vh,
            });
        }

        let mut windows: Vec<SnapWindow> = Vec::with_capacity(48);
        let mut ctx = EnumTopCtx {
            vx,
            vy,
            vw,
            vh,
            self_pid: std::process::id(),
            windows: &mut windows,
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_top_win_cb),
                LPARAM(&mut ctx as *mut EnumTopCtx as isize),
            );
        }

        // 对前 20 个可见顶层窗口同步补充 Win32 子窗口矩形（极快，< 1ms）
        for win in windows.iter_mut().take(20) {
            let hwnd = HWND(win.hwnd_raw as *mut std::ffi::c_void);
            let mut cctx = EnumChildCtx {
                vx,
                vy,
                parent_rect: win.rect,
                out: &mut win.children,
            };
            unsafe {
                let _ = EnumChildWindows(
                    Some(hwnd),
                    Some(enum_child_win_cb),
                    LPARAM(&mut cctx as *mut EnumChildCtx as isize),
                );
            }
            dedup_child_rects(&mut win.children, win.rect);
        }

        Self { windows, monitors }
    }

    /// 合并后台线程 UIA 采集到的子区域
    pub fn merge_uia_batch(&mut self, batch: SnapUiaBatch) {
        for (hwnd_raw, rects) in batch.updates {
            if let Some(win) = self.windows.iter_mut().find(|w| w.hwnd_raw == hwnd_raw) {
                win.children.extend(rects);
                dedup_child_rects(&mut win.children, win.rect);
            }
        }
    }

    /// 严格按 Z-Order 不穿透命中光标下的区域；depth_offset=0 为最小合理区域，增大则逐级扩大至父容器/整窗
    pub fn hit_at(&self, x: i32, y: i32, depth_offset: usize) -> Option<RECT> {
        let candidates = self.candidates_at(x, y);
        if candidates.is_empty() {
            return None;
        }
        let idx = depth_offset.min(candidates.len() - 1);
        Some(candidates[idx])
    }

    /// 返回当前光标所在最前窗口下按面积从小到大排列的候选吸附区域列表
    pub fn candidates_at(&self, x: i32, y: i32) -> Vec<RECT> {
        // 1. 按 Z-Order 找到第一个覆盖 (x, y) 的顶层窗口（严格不穿透被遮挡的下层窗口）
        if let Some(win) = self.windows.iter().find(|w| pt_in_rect_i32(x, y, w.rect)) {
            let mut list: Vec<RECT> = win
                .children
                .iter()
                .copied()
                .filter(|r| pt_in_rect_i32(x, y, *r))
                .collect();
            list.push(win.rect);
            list.sort_by_key(|r| rect_area(*r));
            dedup_sorted_rects(&mut list);
            return list;
        }

        // 2. 空白桌面兜底：返回鼠标所在的整个显示器区域
        if let Some(mon) = self.monitors.iter().find(|m| pt_in_rect_i32(x, y, **m)) {
            return vec![*mon];
        }
        self.monitors.first().copied().into_iter().collect()
    }

    /// 启动短命后台线程，利用 Windows 原生 UI Automation 深度补充可见窗口内部的子区域
    /// - 优先采集当前鼠标所在窗口（第 1 批，约 15~40ms 立即推送），再补全其余同屏可见窗口（第 2 批）
    pub fn spawn_uia_enrichment(
        &self,
        capture_hwnd: HWND,
        msg_id: u32,
        vx: i32,
        vy: i32,
        init_cx: i32,
        init_cy: i32,
    ) {
        if self.windows.is_empty() {
            return;
        }
        // 挑出鼠标当前命中的顶层窗口放最前面，加上其余前 5 个可见顶层窗口
        let mut targets: Vec<(isize, RECT)> = Vec::with_capacity(6);
        let focus_idx = self
            .windows
            .iter()
            .position(|w| pt_in_rect_i32(init_cx, init_cy, w.rect));
        if let Some(fi) = focus_idx {
            let w = &self.windows[fi];
            targets.push((w.hwnd_raw, w.rect));
        }
        for (i, w) in self.windows.iter().enumerate() {
            if Some(i) == focus_idx {
                continue;
            }
            if targets.len() >= 6 {
                break;
            }
            targets.push((w.hwnd_raw, w.rect));
        }

        let cap_raw = capture_hwnd.0 as isize;
        std::thread::spawn(move || {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let did_init = hr.is_ok();
                let uia: windows::core::Result<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
                if let Ok(uia) = uia {
                    let t_total = Instant::now();
                    let mut rest_updates: Vec<(isize, Vec<RECT>)> = Vec::new();
                    for (idx, &(hwnd_raw, win_rect)) in targets.iter().enumerate() {
                        if !IsWindow(Some(HWND(cap_raw as *mut std::ffi::c_void))).as_bool() {
                            break;
                        }
                        let elapsed_total = t_total.elapsed();
                        if idx > 0 && elapsed_total >= Duration::from_millis(180) {
                            break;
                        }
                        let per_win_budget = if idx == 0 {
                            Duration::from_millis(85)
                        } else {
                            Duration::from_millis(45)
                        };
                        let focus_pt = if idx == 0 {
                            Some((init_cx, init_cy))
                        } else {
                            None
                        };
                        let rects = collect_uia_window_rects(
                            &uia,
                            HWND(hwnd_raw as *mut std::ffi::c_void),
                            vx,
                            vy,
                            win_rect,
                            focus_pt,
                            per_win_budget,
                            if idx == 0 { 240 } else { 110 },
                        );
                        if idx == 0 {
                            // 第 1 批（鼠标所在前台窗口）立即回传，确保几乎零等待即可框选内部 UI 区块
                            if !rects.is_empty() {
                                post_batch(cap_raw, msg_id, vec![(hwnd_raw, rects)]);
                            }
                        } else if !rects.is_empty() {
                            rest_updates.push((hwnd_raw, rects));
                        }
                    }
                    if !rest_updates.is_empty()
                        && IsWindow(Some(HWND(cap_raw as *mut std::ffi::c_void))).as_bool()
                    {
                        post_batch(cap_raw, msg_id, rest_updates);
                    }
                }
                if did_init {
                    CoUninitialize();
                }
            }
        });
    }
}

unsafe fn post_batch(cap_raw: isize, msg_id: u32, updates: Vec<(isize, Vec<RECT>)>) {
    let ptr = Box::into_raw(Box::new(SnapUiaBatch { updates }));
    let res = unsafe {
        PostMessageW(
            Some(HWND(cap_raw as *mut std::ffi::c_void)),
            msg_id,
            WPARAM(ptr as usize),
            LPARAM(0),
        )
    };
    if res.is_err() {
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

/// 基于目标窗口句柄直接遍历 UIA 树（完全不受置顶截图遮罩窗口干扰）
/// - 若提供 focus_pt（初始光标位置），包含光标的子节点会优先插队并允许深入至 14 层，精准命中深层网页/IDE 卡片
#[allow(clippy::too_many_arguments)]
unsafe fn collect_uia_window_rects(
    uia: &IUIAutomation,
    hwnd: HWND,
    vx: i32,
    vy: i32,
    parent_rect: RECT,
    focus_pt: Option<(i32, i32)>,
    budget: Duration,
    max_nodes: usize,
) -> Vec<RECT> {
    let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
        return Vec::new();
    };
    let Ok(walker) = (unsafe { uia.ControlViewWalker() }) else {
        return Vec::new();
    };

    let t0 = Instant::now();
    let mut out = Vec::with_capacity(64);
    let mut queue: VecDeque<(IUIAutomationElement, u8, bool)> = VecDeque::with_capacity(64);
    queue.push_back((root, 0, focus_pt.is_some()));
    let mut visited = 0usize;

    while let Some((elem, depth, mut on_focus_path)) = queue.pop_front() {
        if visited >= max_nodes || t0.elapsed() >= budget {
            break;
        }
        visited += 1;

        if depth > 0 {
            let offscreen = unsafe { elem.CurrentIsOffscreen() }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if offscreen {
                continue;
            }
            if let Ok(br) = unsafe { elem.CurrentBoundingRectangle() } {
                if let Some(rel) = clip_to_parent(
                    RECT {
                        left: br.left - vx,
                        top: br.top - vy,
                        right: br.right - vx,
                        bottom: br.bottom - vy,
                    },
                    parent_rect,
                    20,
                    18,
                ) {
                    on_focus_path = focus_pt.is_some_and(|(fx, fy)| pt_in_rect_i32(fx, fy, rel));
                    out.push(rel);
                } else {
                    // 节点完全在父窗口之外或过小，不再展开其子树
                    continue;
                }
            }
        }

        let depth_limit = if on_focus_path { 14 } else { 8 };
        if depth >= depth_limit {
            continue;
        }

        let mut child_opt = unsafe { walker.GetFirstChildElement(&elem) }.ok();
        let mut sib_count = 0usize;
        while let Some(child) = child_opt {
            if visited + queue.len() >= max_nodes * 2 || sib_count >= 40 || t0.elapsed() >= budget {
                break;
            }
            sib_count += 1;
            let next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
            // 位于光标聚焦路径上的子节点优先插队展开，加速挖掘深层网页/IDE 区域
            if on_focus_path {
                queue.push_front((child, depth + 1, true));
            } else {
                queue.push_back((child, depth + 1, false));
            }
            child_opt = next;
        }
    }

    dedup_child_rects(&mut out, parent_rect);
    out
}

fn collect_monitors(vx: i32, vy: i32, vw: i32, vh: i32) -> Vec<RECT> {
    struct MonCtx {
        vx: i32,
        vy: i32,
        vw: i32,
        vh: i32,
        out: Vec<RECT>,
    }
    unsafe extern "system" fn mon_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut MonCtx);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let r = RECT {
                    left: (mi.rcMonitor.left - ctx.vx).clamp(0, ctx.vw),
                    top: (mi.rcMonitor.top - ctx.vy).clamp(0, ctx.vh),
                    right: (mi.rcMonitor.right - ctx.vx).clamp(0, ctx.vw),
                    bottom: (mi.rcMonitor.bottom - ctx.vy).clamp(0, ctx.vh),
                };
                if r.right - r.left >= 64 && r.bottom - r.top >= 64 {
                    ctx.out.push(r);
                }
            }
            BOOL(1)
        }
    }
    let mut ctx = MonCtx {
        vx,
        vy,
        vw,
        vh,
        out: Vec::with_capacity(4),
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(mon_cb),
            LPARAM(&mut ctx as *mut MonCtx as isize),
        );
    }
    ctx.out
}

struct EnumTopCtx<'a> {
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
    self_pid: u32,
    windows: &'a mut Vec<SnapWindow>,
}

unsafe extern "system" fn enum_top_win_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ctx = &mut *(lparam.0 as *mut EnumTopCtx);

        // 过滤自身进程窗口
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.self_pid {
            return BOOL(1);
        }

        // 过滤桌面壁纸/图标层（空白桌面由显示器整屏兜底），但保留任务栏 Shell_TrayWnd 供吸附
        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf) as usize;
        let cls = if cls_len > 0 {
            String::from_utf16_lossy(&cls_buf[..cls_len])
        } else {
            String::new()
        };
        if matches!(
            cls.as_str(),
            "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }
        let is_taskbar = matches!(cls.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd");

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        // 过滤鼠标穿透透明覆盖层与非任务栏悬浮工具窗
        if (ex_style & WS_EX_TRANSPARENT.0) != 0 && (ex_style & WS_EX_LAYERED.0) != 0 {
            return BOOL(1);
        }
        if !is_taskbar && (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }

        // 过滤 Win10/11 被 DWM 隐藏的 UWP / 其他虚拟桌面 Cloaked 窗口
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut std::ffi::c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let mut r = RECT::default();
        let got_rect = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut std::ffi::c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut r).is_ok();

        if got_rect {
            let rel = RECT {
                left: (r.left - ctx.vx).clamp(0, ctx.vw),
                top: (r.top - ctx.vy).clamp(0, ctx.vh),
                right: (r.right - ctx.vx).clamp(0, ctx.vw),
                bottom: (r.bottom - ctx.vy).clamp(0, ctx.vh),
            };
            if rel.right - rel.left >= 24 && rel.bottom - rel.top >= 24 {
                ctx.windows.push(SnapWindow {
                    hwnd_raw: hwnd.0 as isize,
                    rect: rel,
                    children: Vec::new(),
                });
            }
        }
        BOOL(1)
    }
}

struct EnumChildCtx<'a> {
    vx: i32,
    vy: i32,
    parent_rect: RECT,
    out: &'a mut Vec<RECT>,
}

unsafe extern "system" fn enum_child_win_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let ctx = &mut *(lparam.0 as *mut EnumChildCtx);
        if ctx.out.len() >= 96 {
            return BOOL(0);
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            let rel = RECT {
                left: r.left - ctx.vx,
                top: r.top - ctx.vy,
                right: r.right - ctx.vx,
                bottom: r.bottom - ctx.vy,
            };
            if let Some(clipped) = clip_to_parent(rel, ctx.parent_rect, 18, 18) {
                ctx.out.push(clipped);
            }
        }
        BOOL(1)
    }
}

#[inline]
fn pt_in_rect_i32(x: i32, y: i32, r: RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

#[inline]
fn rect_area(r: RECT) -> i64 {
    ((r.right - r.left).max(0) as i64) * ((r.bottom - r.top).max(0) as i64)
}

#[inline]
fn rects_nearly_equal(a: RECT, b: RECT, tol: i32) -> bool {
    (a.left - b.left).abs() <= tol
        && (a.top - b.top).abs() <= tol
        && (a.right - b.right).abs() <= tol
        && (a.bottom - b.bottom).abs() <= tol
}

fn clip_to_parent(r: RECT, parent: RECT, min_w: i32, min_h: i32) -> Option<RECT> {
    let clipped = RECT {
        left: r.left.max(parent.left),
        top: r.top.max(parent.top),
        right: r.right.min(parent.right),
        bottom: r.bottom.min(parent.bottom),
    };
    if clipped.right - clipped.left >= min_w && clipped.bottom - clipped.top >= min_h {
        Some(clipped)
    } else {
        None
    }
}

fn dedup_child_rects(children: &mut Vec<RECT>, parent: RECT) {
    // 去掉与父窗口几乎重合的包装层，保留真正有层次感的子区域
    children.retain(|r| !rects_nearly_equal(*r, parent, 4));
    children.sort_by_key(|r| rect_area(*r));
    dedup_sorted_rects(children);
}

fn dedup_sorted_rects(list: &mut Vec<RECT>) {
    let mut kept: Vec<RECT> = Vec::with_capacity(list.len());
    for r in list.drain(..) {
        if !kept.iter().any(|k| rects_nearly_equal(*k, r, 4)) {
            kept.push(r);
        }
    }
    *list = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        }
    }

    #[test]
    fn z_order_does_not_bleed_through_and_wheel_steps_levels() {
        let idx = SnapIndex {
            windows: vec![
                SnapWindow {
                    hwnd_raw: 1,
                    rect: mk(100, 100, 900, 700),
                    children: vec![
                        mk(120, 120, 320, 680), // 侧边栏
                        mk(130, 150, 300, 210), // 侧边栏里的卡片
                    ],
                },
                SnapWindow {
                    hwnd_raw: 2,
                    rect: mk(0, 0, 1920, 1080),
                    children: vec![mk(140, 160, 200, 190)], // 被遮挡底层窗口的小按钮，绝不能穿透
                },
            ],
            monitors: vec![mk(0, 0, 1920, 1080)],
        };

        // 默认命中前窗里的最小子卡片，不会被底窗更小的按钮抢走
        assert_eq!(idx.hit_at(160, 170, 0), Some(mk(130, 150, 300, 210)));
        // 滚轮向上切一层 -> 侧边栏
        assert_eq!(idx.hit_at(160, 170, 1), Some(mk(120, 120, 320, 680)));
        // 再切一层 -> 整个前窗
        assert_eq!(idx.hit_at(160, 170, 2), Some(mk(100, 100, 900, 700)));
        // 超过层级夹紧到整窗
        assert_eq!(idx.hit_at(160, 170, 99), Some(mk(100, 100, 900, 700)));
    }

    #[test]
    fn desktop_blank_falls_back_to_monitor() {
        let idx = SnapIndex {
            windows: vec![SnapWindow {
                hwnd_raw: 1,
                rect: mk(200, 200, 600, 500),
                children: vec![],
            }],
            monitors: vec![mk(0, 0, 1920, 1080), mk(1920, 0, 3840, 1080)],
        };
        assert_eq!(idx.hit_at(50, 50, 0), Some(mk(0, 0, 1920, 1080)));
        assert_eq!(idx.hit_at(2100, 400, 0), Some(mk(1920, 0, 3840, 1080)));
    }
}
