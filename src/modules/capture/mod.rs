//! M5 截图总控模块 (F1) —— Direct2D 纯矢量图标化专业截图体验
//! - 瞬时冻结虚拟桌面（BitBlt 抓帧）+ 窗口矩形自动吸附 + 11×7 真实像素网格放大镜 (按 C 取色)
//! - 8 手柄精确拖拽缩放选区（带真实双向光标）+ 拖拽移动 + 方向键逐像素微调 + 双击选区复制
//! - 纯矢量抗锯齿图标浮动工具栏（悬停精致中文 Tooltip）：
//!   矩形 / 箭头 / 画笔 / 真实分块马赛克 / T 文字原位输入 / 4 色调色点 / 撤销 | 贴图 / 长截图 / OCR译文 / 保存 | 取消 × / 复制 ✓
//! - 关闭即 DestroyWindow + Drop 全部位图与 Direct2D 资源

pub mod annotate;
pub mod magnifier;
pub mod pin;
pub mod scroll;

use crate::config::ToolbarConfig;
use crate::core::lifecycle::{WM_APP_CAPTURE_CLOSED, WM_APP_CAPTURE_RESULT};
use crate::core::theme::{Palette, resolve_palette, rgb, rgba};
use crate::gfx::d2d::{ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, D2dCanvas, VALIGN_CENTER};
use crate::gfx::wic;
use crate::modules::capture::annotate::{AnnotationStack, Stroke, ToolKind};
use std::mem::size_of;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_PROPERTIES, ID2D1Bitmap};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint,
    GdiFlush, GetDC, GetDIBits, HBITMAP, HDC, HGDIOBJ, InvalidateRect, PAINTSTRUCT, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_D, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT,
    VK_O, VK_RETURN, VK_RIGHT, VK_S, VK_SHIFT, VK_UP, VK_W, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    EnumWindows, GWL_EXSTYLE, GWLP_USERDATA, GetClassNameW, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HCURSOR,
    HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND,
    IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IsIconic,
    IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SetCursor, SetCursorPos,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CHAR, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE,
    WM_NCDESTROY, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

const CAPTURE_CLASS: PCWSTR = w!("SnowAirLite_CaptureOverlay_v1");
const COLOR_SWATCHES: [u32; 6] = [0xEF4444, 0xF59E0B, 0x2563EB, 0x07C160, 0x111827, 0xFFFFFF];
const THICKNESS_LEVELS: [i32; 3] = [2, 3, 6];

/// 启动用途：普通截图 vs 录屏区域框选（学原版 F2 先框选再录）
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CapturePurpose {
    Screenshot,
    RecordPick,
}

/// 截图/框选完成后回传给主控窗口的动作载荷
pub enum CaptureOutcome {
    CopyImage { width: u32, height: u32, bgra: Vec<u8> },
    PickColor(String),
    SavedFile(PathBuf),
    SendToOcr { x: i32, y: i32, width: u32, height: u32, bgra: Vec<u8> },
    StartRecordRegion { x: i32, y: i32, w: i32, h: i32 },
}

const FONT_SIZE_LEVELS: [i32; 4] = [14, 18, 24, 32];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TbBtn {
    Rect,
    Ellipse,
    ShapeGroup,
    ShapeDropdown,
    PickShapeRect,
    PickShapeEllipse,
    Arrow,
    Brush,
    StrokeGroup,
    StrokeDropdown,
    PickStrokeArrow,
    PickStrokeBrush,
    Spotlight,
    Mosaic,
    Text,
    Number,
    Eraser,
    Thickness(i32),
    TextBold,
    TextItalic,
    FontSize(i32),
    Color(usize),
    Undo,
    Redo,
    Pin,
    Scroll,
    Ocr,
    Save,
    Cancel,
    Confirm,
}

impl TbBtn {
    fn tooltip(self) -> &'static str {
        match self {
            Self::Rect => "矩形标注",
            Self::Ellipse => "椭圆标注",
            Self::ShapeGroup => "矩形 / 椭圆（点击切换）",
            Self::ShapeDropdown => "展开矩形 / 椭圆菜单",
            Self::PickShapeRect => "矩形",
            Self::PickShapeEllipse => "椭圆",
            Self::Arrow => "箭头标注",
            Self::Brush => "画笔涂鸦",
            Self::StrokeGroup => "箭头 / 画笔（点击切换）",
            Self::StrokeDropdown => "展开箭头 / 画笔菜单",
            Self::PickStrokeArrow => "箭头",
            Self::PickStrokeBrush => "画笔",
            Self::Spotlight => "聚光灯高亮（框内原图清晰，框外自动压暗）",
            Self::Mosaic => "马赛克打码",
            Self::Text => "文字标注（点击输入，拖动或方向键可调位置）",
            Self::Number => "序号圆标（点击自动递增 ①②③）",
            Self::Eraser => "橡皮擦（点击或拖过标注即可删除）",
            Self::Thickness(2) => "细线宽",
            Self::Thickness(3) => "中线宽",
            Self::Thickness(_) => "粗线宽",
            Self::TextBold => "加粗 (B)",
            Self::TextItalic => "斜体 (I)",
            Self::FontSize(14) => "小号字 (14px)",
            Self::FontSize(18) => "中号字 (18px)",
            Self::FontSize(24) => "大号字 (24px)",
            Self::FontSize(_) => "特大号 (32px)",
            Self::Color(0) => "朱红",
            Self::Color(1) => "琥珀黄",
            Self::Color(2) => "科技蓝",
            Self::Color(3) => "微信绿",
            Self::Color(4) => "纯黑",
            Self::Color(_) => "纯白",
            Self::Undo => "撤销 (Ctrl+Z)",
            Self::Redo => "重做 (Ctrl+Y)",
            Self::Pin => "置顶贴图",
            Self::Scroll => "滚动长截图",
            Self::Ocr => "离线 OCR 识字 / 译文 (O)",
            Self::Save => "保存为 PNG",
            Self::Cancel => "取消截图 (Esc)",
            Self::Confirm => "完成并复制 (Enter / 双击)",
        }
    }
}

#[derive(Clone, Copy)]
struct TbHit {
    rect: D2D_RECT_F,
    btn: TbBtn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    None,
    Selecting,
    MovingSel { ox: i32, oy: i32, orig: RECT },
    ResizingSel { handle: ResizeHandle, orig: RECT },
    MovingText { idx: usize, ox: i32, oy: i32, orig: (i32, i32), moved: bool },
    DrawingStroke,
}

struct CaptureState {
    hwnd: HWND,
    host_hwnd: HWND,
    purpose: CapturePurpose,
    save_dir: PathBuf,
    theme_mode: String,
    double_click_copy: bool,
    toolbar_cfg: ToolbarConfig,
    dpi: f32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
    screen_bgra: Vec<u8>,
    snap_rects: Vec<RECT>,
    canvas: Option<D2dCanvas>,
    bmp_screen: Option<ID2D1Bitmap>,
    mag_bmp: Option<ID2D1Bitmap>,
    mag_buf: [u8; 11 * 7 * 4],
    // 选区状态（屏幕物理像素坐标 0..vw, 0..vh）
    drag_mode: DragMode,
    has_sel: bool,
    hover_snap_rect: Option<RECT>,
    sel_start: (i32, i32),
    sel_rect: RECT,
    cursor_px: (i32, i32),
    /// 局部重绘与 60fps 帧率合并状态：彻底避免高回报率鼠标在软件 D2D 上触发消息风暴/假死
    partial: bool,
    force_full: bool,
    dirty: Vec<RECT>,
    have_frame: bool,
    painted_cur: (i32, i32),
    painted_sel: RECT,
    painted_has_sel: bool,
    painted_selecting: bool,
    last_paint: std::time::Instant,
    last_paint_dur_ms: u128,
    timer_pending: bool,
    // 工具栏交互状态（DIP 坐标）
    tb_hits: Vec<TbHit>,
    tb_box_dip: Option<D2D_RECT_F>,
    hover_btn: Option<TbBtn>,
    shape_group_tool: ToolKind,
    shape_menu_open: bool,
    stroke_group_tool: ToolKind,
    stroke_menu_open: bool,
    // 标注与原位文字输入
    ann: AnnotationStack,
    editing_text_idx: Option<usize>,
    selected_text_idx: Option<usize>,
    // 光标句柄集合
    cur_cross: HCURSOR,
    cur_hand: HCURSOR,
    cur_move: HCURSOR,
    cur_arrow: HCURSOR,
    cur_ibeam: HCURSOR,
    cur_nwse: HCURSOR,
    cur_nesw: HCURSOR,
    cur_ns: HCURSOR,
    cur_we: HCURSOR,
}

impl CaptureState {
    fn scale(&self) -> f32 {
        self.dpi.max(96.0) / 96.0
    }

    fn px_to_dip(&self, px: i32) -> f32 {
        px as f32 / self.scale()
    }

    fn ensure_gpu_bitmaps(&mut self) {
        if self.canvas.is_none() {
            if let Ok(c) = D2dCanvas::new(self.hwnd, self.dpi) {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: self.dpi,
                    dpiY: self.dpi,
                };
                let size = D2D_SIZE_U {
                    width: self.vw as u32,
                    height: self.vh as u32,
                };
                let pitch = (self.vw * 4) as u32;
                unsafe {
                    self.bmp_screen = c
                        .rt
                        .CreateBitmap(size, Some(self.screen_bgra.as_ptr() as *const _), pitch, &props)
                        .ok();
                    // 11×7 放大镜复用小位图（固定 96 DPI，单次 DrawBitmap 替代 77 次 fill_rect）
                    let mag_props = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                    };
                    self.mag_bmp = c
                        .rt
                        .CreateBitmap(
                            D2D_SIZE_U { width: 11, height: 7 },
                            Some(self.mag_buf.as_ptr() as *const _),
                            11 * 4,
                            &mag_props,
                        )
                        .ok();
                }
                self.canvas = Some(c);
            }
        }
    }

    fn normalized_sel(&self) -> RECT {
        RECT {
            left: self.sel_rect.left.min(self.sel_rect.right).clamp(0, self.vw),
            top: self.sel_rect.top.min(self.sel_rect.bottom).clamp(0, self.vh),
            right: self.sel_rect.left.max(self.sel_rect.right).clamp(0, self.vw),
            bottom: self.sel_rect.top.max(self.sel_rect.bottom).clamp(0, self.vh),
        }
    }

    /// 命中检测整条边框 ±7px 环带与 4 个角点（对标原版 CutMask::hitTest 手感）
    fn hit_resize_handle(&self, x: i32, y: i32) -> Option<ResizeHandle> {
        if !self.has_sel {
            return None;
        }
        let s = self.normalized_sel();
        let tol = (7.0 * self.scale()).round() as i32;
        if x < s.left - tol || x > s.right + tol || y < s.top - tol || y > s.bottom + tol {
            return None;
        }
        let near_l = (x - s.left).abs() <= tol;
        let near_r = (x - s.right).abs() <= tol;
        let near_t = (y - s.top).abs() <= tol;
        let near_b = (y - s.bottom).abs() <= tol;

        match (near_l, near_r, near_t, near_b) {
            (true, _, true, _) => Some(ResizeHandle::NW),
            (_, true, true, _) => Some(ResizeHandle::NE),
            (_, true, _, true) => Some(ResizeHandle::SE),
            (true, _, _, true) => Some(ResizeHandle::SW),
            (true, _, _, _) => Some(ResizeHandle::W),
            (_, true, _, _) => Some(ResizeHandle::E),
            (_, _, true, _) => Some(ResizeHandle::N),
            (_, _, _, true) => Some(ResizeHandle::S),
            _ => None,
        }
    }

    fn commit_text_edit(&mut self) {
        if let Some(idx) = self.editing_text_idx.take() {
            if idx < self.ann.strokes.len() {
                if self.ann.strokes[idx].text.trim().is_empty() {
                    self.ann.strokes.remove(idx);
                    self.selected_text_idx = None;
                } else {
                    self.selected_text_idx = Some(idx);
                }
            }
        }
    }

    fn text_box_px(&self, idx: usize) -> Option<RECT> {
        let s = self.ann.strokes.get(idx)?;
        if s.kind != ToolKind::Text || s.points.is_empty() || s.text.is_empty() {
            return None;
        }
        let (tx, ty) = s.points[0];
        let fsz = s.font_size.clamp(10, 72) as f32;
        let text_w: f32 = s
            .text
            .chars()
            .map(|ch| if ch.is_ascii() { fsz * 0.60 } else { fsz * 1.02 })
            .sum();
        let w = (text_w + 12.0).max(32.0).round() as i32;
        let h = (fsz * 1.45).max(24.0).round() as i32;
        Some(RECT {
            left: tx - 4,
            top: ty - 2,
            right: tx + w,
            bottom: ty + h + 2,
        })
    }

    fn hit_text_stroke(&self, x: i32, y: i32) -> Option<usize> {
        for i in (0..self.ann.strokes.len()).rev() {
            if let Some(r) = self.text_box_px(i) {
                if x >= r.left - 4 && x <= r.right + 4 && y >= r.top - 4 && y <= r.bottom + 4 {
                    return Some(i);
                }
            }
        }
        None
    }

    fn crop_composited(&self) -> Option<(u32, u32, Vec<u8>)> {
        let r = self.normalized_sel();
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w < 2 || h < 2 {
            return None;
        }
        let mut out = vec![0u8; (w * h * 4) as usize];
        let src_stride = (self.vw * 4) as usize;
        let dst_stride = (w * 4) as usize;
        for row in 0..h as usize {
            let s_off = (r.top as usize + row) * src_stride + (r.left as usize) * 4;
            let d_off = row * dst_stride;
            out[d_off..d_off + dst_stride]
                .copy_from_slice(&self.screen_bgra[s_off..s_off + dst_stride]);
        }
        // 预先规范化 Alpha=255，防止部分显卡/窗口抓屏的 32bpp 位图含 Alpha=0 在 PBGRA 离屏合成时发黑失真
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
        if !self.ann.strokes.is_empty()
            && !composite_annotations_d2d(
                &mut out,
                w,
                h,
                r.left,
                r.top,
                self.dpi,
                &self.ann.strokes,
                &self.screen_bgra,
                self.vw,
                self.vh,
            )
        {
            self.ann.composite_onto_bgra(&mut out, w, h, r.left, r.top);
        }
        Some((w as u32, h as u32, out))
    }

    fn finish_with(&self, outcome: CaptureOutcome) {
        let ptr = Box::into_raw(Box::new(outcome));
        unsafe {
            let _ = PostMessageW(
                Some(self.host_hwnd),
                WM_APP_CAPTURE_RESULT,
                WPARAM(ptr as usize),
                LPARAM(0),
            );
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn handle_tb_click(&mut self, btn: TbBtn) {
        self.commit_text_edit();
        if !matches!(
            btn,
            TbBtn::ShapeDropdown | TbBtn::PickShapeRect | TbBtn::PickShapeEllipse
        ) {
            self.shape_menu_open = false;
        }
        if !matches!(
            btn,
            TbBtn::StrokeDropdown | TbBtn::PickStrokeArrow | TbBtn::PickStrokeBrush
        ) {
            self.stroke_menu_open = false;
        }
        match btn {
            TbBtn::Rect => { self.selected_text_idx = None; self.shape_group_tool = ToolKind::Rect; toggle_tool(&mut self.ann.active_tool, ToolKind::Rect); }
            TbBtn::Ellipse => { self.selected_text_idx = None; self.shape_group_tool = ToolKind::Ellipse; toggle_tool(&mut self.ann.active_tool, ToolKind::Ellipse); }
            TbBtn::ShapeGroup => {
                self.selected_text_idx = None;
                toggle_tool(&mut self.ann.active_tool, self.shape_group_tool);
            }
            TbBtn::ShapeDropdown => {
                self.shape_menu_open = !self.shape_menu_open;
                self.stroke_menu_open = false;
            }
            TbBtn::PickShapeRect => {
                self.selected_text_idx = None;
                self.shape_group_tool = ToolKind::Rect;
                self.ann.active_tool = ToolKind::Rect;
                self.shape_menu_open = false;
            }
            TbBtn::PickShapeEllipse => {
                self.selected_text_idx = None;
                self.shape_group_tool = ToolKind::Ellipse;
                self.ann.active_tool = ToolKind::Ellipse;
                self.shape_menu_open = false;
            }
            TbBtn::Arrow => { self.selected_text_idx = None; self.stroke_group_tool = ToolKind::Arrow; toggle_tool(&mut self.ann.active_tool, ToolKind::Arrow); }
            TbBtn::Brush => { self.selected_text_idx = None; self.stroke_group_tool = ToolKind::Brush; toggle_tool(&mut self.ann.active_tool, ToolKind::Brush); }
            TbBtn::StrokeGroup => {
                self.selected_text_idx = None;
                toggle_tool(&mut self.ann.active_tool, self.stroke_group_tool);
            }
            TbBtn::StrokeDropdown => {
                self.stroke_menu_open = !self.stroke_menu_open;
                self.shape_menu_open = false;
            }
            TbBtn::PickStrokeArrow => {
                self.selected_text_idx = None;
                self.stroke_group_tool = ToolKind::Arrow;
                self.ann.active_tool = ToolKind::Arrow;
                self.stroke_menu_open = false;
            }
            TbBtn::PickStrokeBrush => {
                self.selected_text_idx = None;
                self.stroke_group_tool = ToolKind::Brush;
                self.ann.active_tool = ToolKind::Brush;
                self.stroke_menu_open = false;
            }
            TbBtn::Spotlight => { self.selected_text_idx = None; toggle_tool(&mut self.ann.active_tool, ToolKind::Spotlight); }
            TbBtn::Mosaic => { self.selected_text_idx = None; toggle_tool(&mut self.ann.active_tool, ToolKind::Mosaic); }
            TbBtn::Text => toggle_tool(&mut self.ann.active_tool, ToolKind::Text),
            TbBtn::Number => { self.selected_text_idx = None; toggle_tool(&mut self.ann.active_tool, ToolKind::Number); }
            TbBtn::Eraser => { self.selected_text_idx = None; toggle_tool(&mut self.ann.active_tool, ToolKind::Eraser); }
            TbBtn::Thickness(t) => {
                self.ann.active_thickness = t;
            }
            TbBtn::TextBold => {
                self.ann.active_bold = !self.ann.active_bold;
                if let Some(idx) = self.editing_text_idx.or(self.selected_text_idx) {
                    if let Some(s) = self.ann.strokes.get_mut(idx) {
                        s.bold = self.ann.active_bold;
                    }
                }
            }
            TbBtn::TextItalic => {
                self.ann.active_italic = !self.ann.active_italic;
                if let Some(idx) = self.editing_text_idx.or(self.selected_text_idx) {
                    if let Some(s) = self.ann.strokes.get_mut(idx) {
                        s.italic = self.ann.active_italic;
                    }
                }
            }
            TbBtn::FontSize(sz) => {
                self.ann.active_font_size = sz;
                if let Some(idx) = self.editing_text_idx.or(self.selected_text_idx) {
                    if let Some(s) = self.ann.strokes.get_mut(idx) {
                        s.font_size = sz;
                    }
                }
            }
            TbBtn::Color(i) => {
                self.ann.active_color = COLOR_SWATCHES[i % COLOR_SWATCHES.len()];
                if let Some(idx) = self.editing_text_idx.or(self.selected_text_idx) {
                    if let Some(s) = self.ann.strokes.get_mut(idx) {
                        s.color = self.ann.active_color;
                    }
                }
            }
            TbBtn::Undo => {
                self.ann.undo();
                if self.selected_text_idx.is_some_and(|i| i >= self.ann.strokes.len()) {
                    self.selected_text_idx = None;
                }
            }
            TbBtn::Redo => {
                self.ann.redo();
            }
            TbBtn::Pin => {
                if let Some((w, h, bgra)) = self.crop_composited() {
                    let r = self.normalized_sel();
                    let sx = self.vx + r.left;
                    let sy = self.vy + r.top;
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                    pin::create_pin_window(sx, sy, w as i32, h as i32, bgra);
                }
                return;
            }
            TbBtn::Scroll => {
                let r = self.normalized_sel();
                let sx = self.vx + r.left;
                let sy = self.vy + r.top;
                let sw = r.right - r.left;
                let sh = r.bottom - r.top;
                let host_raw = self.host_hwnd.0 as isize;
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    if let Some((w, h, bgra)) =
                        scroll::capture_scrolling_region(sx, sy, sw, sh, grab_screen_region_bgra)
                    {
                        let ptr = Box::into_raw(Box::new(CaptureOutcome::CopyImage {
                            width: w,
                            height: h,
                            bgra,
                        }));
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(host_raw as *mut std::ffi::c_void)),
                                WM_APP_CAPTURE_RESULT,
                                WPARAM(ptr as usize),
                                LPARAM(0),
                            );
                        }
                    }
                });
                return;
            }
            TbBtn::Ocr => {
                if let Some((w, h, bgra)) = self.crop_composited() {
                    let r = self.normalized_sel();
                    let (ox, oy) = (self.vx + r.left, self.vy + r.top);
                    self.finish_with(CaptureOutcome::SendToOcr { x: ox, y: oy, width: w, height: h, bgra });
                }
                return;
            }
            TbBtn::Save => {
                if let Some((w, h, bgra)) = self.crop_composited() {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let path = self.save_dir.join(format!("Capture_{ts}.png"));
                    if wic::save_bgra_to_png(&path, w, h, &bgra).is_ok() {
                        self.finish_with(CaptureOutcome::SavedFile(path));
                    }
                }
                return;
            }
            TbBtn::Cancel => {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            TbBtn::Confirm => {
                if let Some((w, h, bgra)) = self.crop_composited() {
                    self.finish_with(CaptureOutcome::CopyImage { width: w, height: h, bgra });
                }
                return;
            }
        }
        unsafe {
            self.partial = false; let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// 自适应喘息节流重绘（供高频 WM_MOUSEMOVE 使用）
    /// - 目标间隔 >= max(16ms, 上帧耗时×2)，始终保留至少一半 CPU 时间给键盘 Esc / 点击 / 松手
    /// - 返回 true 表示已超过 120ms 仍被输入饥饿，调用方应在释放 &mut self 借用后同步 UpdateWindow
    fn request_paint(&mut self, partial: bool) -> bool {
        if !partial {
            self.force_full = true;
            self.partial = false;
            self.dirty.clear();
        } else if !self.force_full {
            self.partial = true;
        }
        let min_interval = 16u128.max(self.last_paint_dur_ms.saturating_mul(2)).min(120);
        let elapsed = self.last_paint.elapsed().as_millis();
        unsafe {
            if elapsed >= 120 {
                if self.timer_pending {
                    let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(self.hwnd), 77);
                    self.timer_pending = false;
                }
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                true
            } else if elapsed >= min_interval {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
                false
            } else {
                if !self.timer_pending {
                    self.timer_pending = true;
                    let wait_ms = (min_interval - elapsed).clamp(4, 120) as u32;
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(self.hwnd), 77, wait_ms, None);
                }
                false
            }
        }
    }

    /// 离散交互（点击/松手/按键）立即全量重绘
    fn request_paint_now(&mut self) {
        unsafe {
            if self.timer_pending {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(self.hwnd), 77);
                self.timer_pending = false;
            }
            self.force_full = true;
            self.partial = false;
            self.dirty.clear();
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint(&mut self) {
        let frame_t0 = std::time::Instant::now();
        self.ensure_gpu_bitmaps();
        let pal = resolve_palette(&self.theme_mode);
        let scale = self.scale();
        let w_dip = self.vw as f32 / scale;
        let h_dip = self.vh as f32 / scale;
        let sel = self.normalized_sel();
        let sel_l = sel.left as f32 / scale;
        let sel_t = sel.top as f32 / scale;
        let sel_r = sel.right as f32 / scale;
        let sel_b = sel.bottom as f32 / scale;
        let sel_w_px = sel.right - sel.left;
        let sel_h_px = sel.bottom - sel.top;
        let is_selecting = matches!(self.drag_mode, DragMode::Selecting);

        let mut new_hits = Vec::with_capacity(20);
        let mut new_tb_box: Option<D2D_RECT_F> = None;

        let hint_hw = if self.purpose == CapturePurpose::RecordPick { 410.0 } else { 490.0 };
        let hint_hx = ((w_dip - hint_hw) * 0.5).max(12.0);
        let hint_rect = rect(hint_hx - 2.0, 12.0, hint_hx + hint_hw + 2.0, 44.0);

        let sel_same = sel.left == self.painted_sel.left
            && sel.top == self.painted_sel.top
            && sel.right == self.painted_sel.right
            && sel.bottom == self.painted_sel.bottom;

        // 局部重绘裁剪区（DIP, 是否需要绘制放大镜）；None 表示整屏
        let use_partial = self.partial && !self.force_full && self.have_frame;
        let clips: Vec<(Option<D2D_RECT_F>, bool)> = if use_partial && !self.has_sel && !self.painted_has_sel && sel_same {
            // 阶段 A：未选区仅移动十字准星与放大镜
            let mut list: Vec<(Option<D2D_RECT_F>, bool)> = Vec::with_capacity(6);
            let old_cx = self.painted_cur.0 as f32 / scale;
            let old_cy = self.painted_cur.1 as f32 / scale;
            let new_cx = self.cursor_px.0 as f32 / scale;
            let new_cy = self.cursor_px.1 as f32 / scale;
            for (cx, cy) in [(old_cx, old_cy), (new_cx, new_cy)] {
                list.push((Some(clamp_rect(rect(0.0, cy - 3.0, w_dip, cy + 3.0), w_dip, h_dip)), false));
                list.push((Some(clamp_rect(rect(cx - 3.0, 0.0, cx + 3.0, h_dip), w_dip, h_dip)), false));
            }
            let old_mag = pad_rect(
                magnifier_rect_dip(self.painted_cur.0, self.painted_cur.1, scale, w_dip, h_dip),
                3.0,
                w_dip,
                h_dip,
            );
            let new_mag = pad_rect(
                magnifier_rect_dip(self.cursor_px.0, self.cursor_px.1, scale, w_dip, h_dip),
                3.0,
                w_dip,
                h_dip,
            );
            list.push((Some(old_mag), false));
            list.push((Some(new_mag), true));
            list
        } else if use_partial && self.has_sel && self.painted_has_sel && is_selecting && self.painted_selecting {
            // 阶段 B：拖拽框选只重绘「旧选区∪新选区+尺寸胶囊」以及旧/新放大镜小块
            let old_l = self.painted_sel.left as f32 / scale;
            let old_t = self.painted_sel.top as f32 / scale;
            let old_r = self.painted_sel.right as f32 / scale;
            let old_b = self.painted_sel.bottom as f32 / scale;
            let old_pill = sel_pill_rect_dip(self.painted_sel, self.purpose, self.painted_has_sel, scale, w_dip);
            let new_pill = sel_pill_rect_dip(sel, self.purpose, self.has_sel, scale, w_dip);
            let sel_box = pad_rect(
                rect(old_l.min(sel_l), old_t.min(sel_t), old_r.max(sel_r), old_b.max(sel_b)),
                10.0,
                w_dip,
                h_dip,
            );
            let sel_dirty = clamp_rect(union_rect(sel_box, union_rect(old_pill, new_pill)), w_dip, h_dip);
            let old_mag = pad_rect(
                magnifier_rect_dip(self.painted_cur.0, self.painted_cur.1, scale, w_dip, h_dip),
                3.0,
                w_dip,
                h_dip,
            );
            let new_mag = pad_rect(
                magnifier_rect_dip(self.cursor_px.0, self.cursor_px.1, scale, w_dip, h_dip),
                3.0,
                w_dip,
                h_dip,
            );
            vec![(Some(sel_dirty), false), (Some(old_mag), false), (Some(new_mag), true)]
        } else {
            self.dirty.clear();
            vec![(None, true)]
        };
        self.partial = false;
        self.force_full = false;
        let next_painted_cur = self.cursor_px;

        let Some(c) = &self.canvas else { return };

        unsafe {
            c.rt.BeginDraw();
            for (clip, draw_mag) in clips {
            if let Some(cr) = clip {
                c.rt.PushAxisAlignedClip(&cr, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
            }

            // 1. 仅采样并拷贝裁剪子矩形的原屏像素（局部重绘不再反复整屏光栅化 2K/4K 位图）
            if let Some(scr) = &self.bmp_screen {
                let sub = clip.unwrap_or_else(|| rect(0.0, 0.0, w_dip, h_dip));
                c.draw_bitmap_nearest(scr, sub, sub);
            }

            // 2. 用 4 块像素对齐暗幕围住高亮选区（关闭逐图元 AA，软件渲染极速）
            let mask_col = rgba(0x000000, 0.52);
            if sel_w_px > 2 && sel_h_px > 2 {
                if sel_t > 0.0 {
                    c.fill_rect_aliased(rect(0.0, 0.0, w_dip, sel_t), mask_col);
                }
                if sel_b < h_dip {
                    c.fill_rect_aliased(rect(0.0, sel_b, w_dip, h_dip), mask_col);
                }
                if sel_l > 0.0 {
                    c.fill_rect_aliased(rect(0.0, sel_t, sel_l, sel_b), mask_col);
                }
                if sel_r < w_dip {
                    c.fill_rect_aliased(rect(sel_r, sel_t, w_dip, sel_b), mask_col);
                }

                // 先渲染多框叠加聚光灯暗幕（框内保留 100% 原始清晰度像素）
                let spotlights = collect_spotlight_rects(&self.ann.strokes, scale, 0, 0);
                if !spotlights.is_empty() {
                    c.fill_spotlight_mask(
                        rect(sel_l, sel_t, sel_r, sel_b),
                        &spotlights,
                        rgba(0x000000, 0.48),
                    );
                }

                // 实时渲染抗锯齿矢量标注（含真实分块马赛克预览与原位文字光标）
                for (i, s) in self.ann.strokes.iter().enumerate() {
                    let is_editing = self.editing_text_idx == Some(i);
                    let is_selected = self.selected_text_idx == Some(i);
                    draw_stroke_d2d(
                        c,
                        s,
                        scale,
                        &self.screen_bgra,
                        self.vw,
                        self.vh,
                        0,
                        0,
                        is_editing,
                        is_selected,
                        &pal,
                    );
                }

                // 选区外框（微信翠绿 #07C160 或跟随全局主题色，外白内主题色双线防深色背景隐形）
                let is_wechat = self.toolbar_cfg.style != "prism";
                // 选框与文字提示也保持清晰可读
    let frame_col = if is_wechat { rgb(0x07C160) } else { pal.accent };
                let bl = sel_l.max(1.2);
                let bt = sel_t.max(1.2);
                let br = sel_r.min((w_dip - 1.2).max(bl + 1.0));
                let bb = sel_b.min((h_dip - 1.2).max(bt + 1.0));
                c.stroke_rounded_rect(
                    rect(bl - 1.0, bt - 1.0, br + 1.0, bb + 1.0),
                    0.0,
                    1.0,
                    rgba(0xFFFFFF, 0.55),
                );
                c.stroke_rounded_rect(rect(bl, bt, br, bb), 0.0, 1.8, frame_col);

                // 8 个微信风格实心小方点缩放手柄
                if self.has_sel {
                    let mx = (sel_l + sel_r) * 0.5;
                    let my = (sel_t + sel_b) * 0.5;
                    let handles = [
                        (sel_l, sel_t),
                        (mx, sel_t),
                        (sel_r, sel_t),
                        (sel_r, my),
                        (sel_r, sel_b),
                        (mx, sel_b),
                        (sel_l, sel_b),
                        (sel_l, my),
                    ];
                    for (hx, hy) in handles {
                        let hr = rect(hx - 3.5, hy - 3.5, hx + 3.5, hy + 3.5);
                        c.fill_rounded_rect(hr, 1.0, rgb(0xFFFFFF));
                        c.stroke_rounded_rect(hr, 1.0, 1.2, frame_col);
                    }
                }

                // 左上角精简尺寸胶囊（微信同款紧凑尺寸标签）
                let pill_y = if sel_t >= 28.0 { sel_t - 24.0 } else { sel_t + 6.0 };
                let (sx0, sy0) = (self.vx + sel.left, self.vy + sel.top);
                let dim_text = if self.purpose == CapturePurpose::RecordPick && !self.has_sel {
                    format!("{sel_w_px} × {sel_h_px}  ·  框选录屏区域（Enter 全屏）")
                } else {
                    format!("X:{sx0}  Y:{sy0}   {sel_w_px}×{sel_h_px} px")
                };
                let pill_w = if self.purpose == CapturePurpose::RecordPick && !self.has_sel {
                    268.0
                } else {
                    200.0
                };
                let px = sel_l.clamp(6.0, (w_dip - pill_w - 6.0).max(6.0));
                let pill = rect(px, pill_y, px + pill_w, pill_y + 20.0);
                c.fill_rounded_rect(pill, 4.0, rgba(0x18181B, 0.84));
                c.draw_text(&dim_text, &c.font_mono, pill, rgb(0xFFFFFF), ALIGN_CENTER, VALIGN_CENTER);
            } else {
                c.fill_rect_aliased(rect(0.0, 0.0, w_dip, h_dip), mask_col);
            }

            // 未确认选区时绘制全屏 1px 十字对齐准星 + 顶部轻量操作引导条（框选后自动消失）
            if !self.has_sel && !matches!(self.drag_mode, DragMode::Selecting) {
                let gx = self.cursor_px.0 as f32 / scale;
                let gy = self.cursor_px.1 as f32 / scale;
                let guide_col = if self.toolbar_cfg.style != "prism" {
                    rgba(0x07C160, 0.55)
                } else {
                    let mut gc = pal.accent;
                    gc.a = 0.55;
                    gc
                };
                c.draw_line(0.0, gy, w_dip, gy, 1.0, guide_col);
                c.draw_line(gx, 0.0, gx, h_dip, 1.0, guide_col);

                // 仅当裁剪区与顶部引导条相交时才排版绘制文字，避免每帧重复 DirectWrite 排版
                if clip.is_none_or(|cr| rects_intersect(cr, hint_rect)) {
                    let hint_txt = if self.purpose == CapturePurpose::RecordPick {
                        "拖动框选录屏区域 · 直接按 Enter 全屏录制 · 右键 / Esc 取消"
                    } else {
                        "拖动框选截图 · 单击截当前窗口 · 方向键微调 · C 取色 · 右键 / Esc 取消"
                    };
                    let hr = rect(hint_hx, 14.0, hint_hx + hint_hw, 42.0);
                    c.fill_rounded_rect(hr, 14.0, rgba(0x18181B, 0.84));
                    c.stroke_rounded_rect(hr, 14.0, 1.0, rgba(0xFFFFFF, 0.16));
                    c.draw_text(hint_txt, &c.font_small, hr, rgb(0xF8FAFC), ALIGN_CENTER, VALIGN_CENTER);
                }
            }

            // 5. 选区确认后绘制纯矢量图标浮动工具栏（完全遵循外观页的显隐/尺寸/对齐配置）
            if self.has_sel
                && !matches!(self.drag_mode, DragMode::Selecting)
                && self.purpose == CapturePurpose::Screenshot
            {
                let (tb_r, hits) = draw_icon_toolbar(
                    c,
                    &pal,
                    w_dip,
                    h_dip,
                    sel_l,
                    sel_t,
                    sel_r,
                    sel_b,
                    &self.ann,
                    self.hover_btn,
                    self.shape_group_tool,
                    self.shape_menu_open,
                    self.stroke_group_tool,
                    self.stroke_menu_open,
                    &self.toolbar_cfg,
                );
                new_tb_box = Some(tb_r);
                new_hits = hits;
            } else if draw_mag {
                // 6. 未确认选区/框选中仅在放大镜脏区绘制 1 次 11×7 像素网格放大镜 HUD
                draw_magnifier_hud(
                    c,
                    &self.screen_bgra,
                    self.vw,
                    self.vh,
                    self.cursor_px.0,
                    self.cursor_px.1,
                    scale,
                    w_dip,
                    h_dip,
                    &pal,
                    self.mag_bmp.as_ref(),
                    &mut self.mag_buf,
                );
            }

            if clip.is_some() {
                c.rt.PopAxisAlignedClip();
            }
            }

            let res = c.rt.EndDraw(None, None);
            // 帧时间必须在 EndDraw 完成后记录，并记下本帧耗时以供自适应喘息节流使用
            let now = std::time::Instant::now();
            self.last_paint_dur_ms = now.duration_since(frame_t0).as_millis();
            self.last_paint = now;
            if res.is_err() {
                self.canvas = None;
                self.bmp_screen = None;
                self.mag_bmp = None;
                self.have_frame = false;
            } else {
                self.have_frame = true;
                self.painted_cur = next_painted_cur;
                self.painted_sel = sel;
                self.painted_has_sel = self.has_sel;
                self.painted_selecting = is_selecting;
            }
        }

        self.tb_hits = new_hits;
        self.tb_box_dip = new_tb_box;
    }
}

impl Drop for CaptureState {
    fn drop(&mut self) {
        self.mag_bmp = None;
        self.bmp_screen = None;
        self.canvas = None;
    }
}

fn toggle_tool(slot: &mut ToolKind, target: ToolKind) {
    *slot = if *slot == target {
        ToolKind::Select
    } else {
        target
    };
}

/// 抓取虚拟桌面或指定矩形区域 Top-Down 32bpp BGRA
pub fn grab_screen_region_bgra(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let hbm = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, hbm.into());
        let _ = BitBlt(mem_dc, 0, 0, w, h, Some(screen_dc), x, y, SRCCOPY);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            mem_dc,
            hbm,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        if lines > 0 { Some(buf) } else { None }
    }
}

/// 录屏专用零分配连续抓帧器：一次创建内存 DC 与 DIBSection，每帧仅 BitBlt，退出 Drop 释放
pub struct RegionGrabber {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    screen_dc: HDC,
    mem_dc: HDC,
    hbm: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
}

impl RegionGrabber {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(hbm) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(hbm.into());
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
            let old = SelectObject(mem_dc, hbm.into());
            Some(Self {
                x,
                y,
                w,
                h,
                screen_dc,
                mem_dc,
                hbm,
                old,
                bits: bits as *mut u8,
                byte_len: (w * h * 4) as usize,
            })
        }
    }

    pub fn grab_mut(&mut self) -> Option<&mut [u8]> {
        unsafe {
            if BitBlt(
                self.mem_dc,
                0,
                0,
                self.w,
                self.h,
                Some(self.screen_dc),
                self.x,
                self.y,
                SRCCOPY,
            )
            .is_err()
            {
                return None;
            }
            let _ = GdiFlush();
            Some(std::slice::from_raw_parts_mut(self.bits, self.byte_len))
        }
    }
}

impl Drop for RegionGrabber {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(self.hbm.into());
            let _ = DeleteDC(self.mem_dc);
            let _ = ReleaseDC(None, self.screen_dc);
        }
    }
}

/// 启动全屏截图或录屏区域框选会话（F1 / F2）
pub fn start_session(
    host_hwnd: HWND,
    current: &mut Option<HWND>,
    purpose: CapturePurpose,
    save_dir: PathBuf,
    theme_mode: &str,
    double_click_copy: bool,
    toolbar_cfg: ToolbarConfig,
) {
    if let Some(hwnd) = current.take() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }

    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

        let Some(screen_bgra) = grab_screen_region_bgra(vx, vy, vw, vh) else {
            return;
        };

        let mut snap_rects: Vec<RECT> = Vec::with_capacity(64);
        let _ = EnumWindows(
            Some(enum_win_cb),
            LPARAM(&mut snap_rects as *mut Vec<RECT> as isize),
        );
        for r in &mut snap_rects {
            r.left -= vx;
            r.top -= vy;
            r.right -= vx;
            r.bottom -= vy;
        }

        let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let cur_cross = LoadCursorW(None, IDC_CROSS).unwrap_or_default();
        let cur_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cur_cross);
        let cur_move = LoadCursorW(None, IDC_SIZEALL).unwrap_or(cur_cross);
        let cur_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or(cur_cross);
        let cur_ibeam = LoadCursorW(None, IDC_IBEAM).unwrap_or(cur_cross);
        let cur_nwse = LoadCursorW(None, IDC_SIZENWSE).unwrap_or(cur_cross);
        let cur_nesw = LoadCursorW(None, IDC_SIZENESW).unwrap_or(cur_cross);
        let cur_ns = LoadCursorW(None, IDC_SIZENS).unwrap_or(cur_cross);
        let cur_we = LoadCursorW(None, IDC_SIZEWE).unwrap_or(cur_cross);

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(capture_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cur_cross,
            lpszClassName: CAPTURE_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let mut pt = POINT {
            x: vx + vw / 2,
            y: vy + vh / 2,
        };
        let _ = GetCursorPos(&mut pt);
        let init_cx = (pt.x - vx).clamp(0, vw - 1);
        let init_cy = (pt.y - vy).clamp(0, vh - 1);
        let init_snap = snap_rects
            .iter()
            .find(|r| init_cx >= r.left && init_cx <= r.right && init_cy >= r.top && init_cy <= r.bottom)
            .copied();

        let state = Box::new(CaptureState {
            hwnd: HWND::default(),
            host_hwnd,
            purpose,
            save_dir,
            theme_mode: theme_mode.to_string(),
            double_click_copy,
            toolbar_cfg,
            dpi: 96.0,
            vx,
            vy,
            vw,
            vh,
            screen_bgra,
            snap_rects,
            canvas: None,
            bmp_screen: None,
            mag_bmp: None,
            mag_buf: [255u8; 11 * 7 * 4],
            drag_mode: DragMode::None,
            has_sel: false,
            hover_snap_rect: init_snap,
            sel_start: (0, 0),
            sel_rect: init_snap.unwrap_or_default(),
            cursor_px: (init_cx, init_cy),
            partial: false,
            force_full: true,
            dirty: Vec::new(),
            have_frame: false,
            painted_cur: (init_cx, init_cy),
            painted_sel: init_snap.unwrap_or_default(),
            painted_has_sel: false,
            painted_selecting: false,
            last_paint: std::time::Instant::now(),
            last_paint_dur_ms: 0,
            timer_pending: false,
            tb_hits: Vec::new(),
            tb_box_dip: None,
            hover_btn: None,
            shape_group_tool: ToolKind::Rect,
            shape_menu_open: false,
            stroke_group_tool: ToolKind::Arrow,
            stroke_menu_open: false,
            ann: AnnotationStack::new(),
            editing_text_idx: None,
            selected_text_idx: None,
            cur_cross,
            cur_hand,
            cur_move,
            cur_arrow,
            cur_ibeam,
            cur_nwse,
            cur_nesw,
            cur_ns,
            cur_we,
        });
        let ptr = Box::into_raw(state);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CAPTURE_CLASS,
            w!("SnowAirLite 截图"),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            Some(hinst.into()),
            Some(ptr as *const std::ffi::c_void),
        ) else {
            drop(Box::from_raw(ptr));
            return;
        };

        (*ptr).hwnd = hwnd;
        (*ptr).dpi = GetDpiForWindow(hwnd).max(96) as f32;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), vx, vy, vw, vh, Default::default());
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        *current = Some(hwnd);
    }
}

unsafe extern "system" fn enum_win_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        // 过滤悬浮工具窗口（避免吸附到隐形 ToolWindow）
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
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
        // 过滤自身进程窗口
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }

        // 过滤桌面壁纸/图标层与任务栏壳窗口，避免整块桌面被吸附成全屏无暗幕状态
        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf) as usize;
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return BOOL(1);
            }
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

        if got_rect
            && r.right - r.left > 48
            && r.bottom - r.top > 48
        {
            let list = &mut *(lparam.0 as *mut Vec<RECT>);
            list.push(r);
        }
        BOOL(1)
    }
}

unsafe extern "system" fn capture_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CaptureState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = &mut *ptr;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                let x_dip = state.px_to_dip(state.cursor_px.0);
                let y_dip = state.px_to_dip(state.cursor_px.1);
                let in_tb = state
                    .tb_box_dip
                    .is_some_and(|r| pt_in_rect(x_dip, y_dip, r));
                let cur = if state.hover_btn.is_some() {
                    state.cur_hand
                } else if in_tb {
                    state.cur_arrow
                } else if let Some(h) = state.hit_resize_handle(state.cursor_px.0, state.cursor_px.1) {
                    match h {
                        ResizeHandle::NW | ResizeHandle::SE => state.cur_nwse,
                        ResizeHandle::NE | ResizeHandle::SW => state.cur_nesw,
                        ResizeHandle::N | ResizeHandle::S => state.cur_ns,
                        ResizeHandle::E | ResizeHandle::W => state.cur_we,
                    }
                } else if state.has_sel && state.ann.active_tool == ToolKind::Text {
                    if state.hit_text_stroke(state.cursor_px.0, state.cursor_px.1).is_some() {
                        state.cur_move
                    } else {
                        state.cur_ibeam
                    }
                } else if state.has_sel && state.ann.active_tool == ToolKind::Select {
                    let s = state.normalized_sel();
                    let (cx, cy) = state.cursor_px;
                    if state.hit_text_stroke(cx, cy).is_some()
                        || (cx >= s.left && cx <= s.right && cy >= s.top && cy <= s.bottom)
                    {
                        state.cur_move
                    } else {
                        state.cur_cross
                    }
                } else {
                    state.cur_cross
                };
                SetCursor(Some(cur));
                LRESULT(1)
            }
            WM_CHAR => {
                if let Some(idx) = state.editing_text_idx {
                    if let Some(ch) = char::from_u32(wparam.0 as u32) {
                        if !ch.is_control() {
                            if let Some(st) = state.ann.strokes.get_mut(idx) {
                                st.text.push(ch);
                                { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                // 原位文字输入模式优先处理退格 / Enter / Esc
                if let Some(idx) = state.editing_text_idx {
                    if vk == VK_BACK.0 {
                        if let Some(st) = state.ann.strokes.get_mut(idx) {
                            st.text.pop();
                            { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                        }
                        return LRESULT(0);
                    } else if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
                        state.commit_text_edit();
                        { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                        return LRESULT(0);
                    }
                    return LRESULT(0);
                }

                if vk == VK_ESCAPE.0 {
                    if state.shape_menu_open || state.stroke_menu_open {
                        state.shape_menu_open = false;
                        state.stroke_menu_open = false;
                        state.partial = false;
                        state.dirty.clear();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else if state.selected_text_idx.is_some() {
                        state.selected_text_idx = None;
                        state.partial = false;
                        state.dirty.clear();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else {
                        let _ = DestroyWindow(hwnd);
                    }
                } else if (vk == VK_DELETE.0 || vk == VK_BACK.0) && state.selected_text_idx.is_some() {
                    if let Some(idx) = state.selected_text_idx.take() {
                        if idx < state.ann.strokes.len() {
                            state.ann.strokes.remove(idx);
                            state.partial = false;
                            state.dirty.clear();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                } else if vk == VK_C.0 && !state.has_sel {
                    let (r, g, b) = magnifier::sample_rgb(
                        &state.screen_bgra,
                        state.vw,
                        state.vh,
                        state.cursor_px.0,
                        state.cursor_px.1,
                    );
                    state.finish_with(CaptureOutcome::PickColor(magnifier::format_hex(r, g, b)));
                } else if vk == VK_RETURN.0 {
                    if state.purpose == CapturePurpose::RecordPick {
                        if state.has_sel {
                            let r = state.normalized_sel();
                            state.finish_with(CaptureOutcome::StartRecordRegion {
                                x: state.vx + r.left,
                                y: state.vy + r.top,
                                w: (r.right - r.left).max(64),
                                h: (r.bottom - r.top).max(64),
                            });
                        } else {
                            // 未框选直接 Enter：全屏录制
                            state.finish_with(CaptureOutcome::StartRecordRegion {
                                x: state.vx,
                                y: state.vy,
                                w: state.vw,
                                h: state.vh,
                            });
                        }
                    } else if state.has_sel {
                        if let Some((w, h, bgra)) = state.crop_composited() {
                            state.finish_with(CaptureOutcome::CopyImage { width: w, height: h, bgra });
                        }
                    }
                } else if vk == VK_O.0 && state.has_sel {
                    state.handle_tb_click(TbBtn::Ocr);
                } else if vk == VK_Z.0
                    && (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                {
                    let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    if shift {
                        state.ann.redo();
                    } else {
                        state.ann.undo();
                    }
                    if state.selected_text_idx.is_some_and(|i| i >= state.ann.strokes.len()) {
                        state.selected_text_idx = None;
                    }
                    { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                } else if vk == VK_Y.0
                    && (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                {
                    state.ann.redo();
                    { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                } else if let Some((dx, dy)) = match vk {
                    x if x == VK_LEFT.0 || x == VK_A.0 => Some((-1i32, 0i32)),
                    x if x == VK_RIGHT.0 || x == VK_D.0 => Some((1, 0)),
                    x if x == VK_UP.0 || x == VK_W.0 => Some((0, -1)),
                    x if x == VK_DOWN.0 || x == VK_S.0 => Some((0, 1)),
                    _ => None,
                } {
                    if state.has_sel {
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let s = state.normalized_sel();
                        if let Some(t_idx) = state.selected_text_idx {
                            if let Some(st) = state.ann.strokes.get_mut(t_idx) {
                                if !st.points.is_empty() {
                                    let step = if shift { 10 } else if ctrl { 1 } else { 2 };
                                    let (ox, oy) = st.points[0];
                                    st.points[0] = (
                                        (ox + dx * step).clamp(s.left, (s.right - 8).max(s.left)),
                                        (oy + dy * step).clamp(s.top, (s.bottom - 12).max(s.top)),
                                    );
                                }
                            }
                        } else {
                            // 方向键 / WASD 1px 像素级微调选区：普通=平移、Shift=扩缩右下边、Ctrl=扩缩左上边
                            state.sel_rect = if shift {
                            RECT {
                                left: s.left,
                                top: s.top,
                                right: (s.right + dx).clamp(s.left + 8, state.vw),
                                bottom: (s.bottom + dy).clamp(s.top + 8, state.vh),
                            }
                        } else if ctrl {
                            RECT {
                                left: (s.left + dx).clamp(0, (s.right - 8).max(0)),
                                top: (s.top + dy).clamp(0, (s.bottom - 8).max(0)),
                                right: s.right,
                                bottom: s.bottom,
                            }
                        } else {
                            let w = s.right - s.left;
                            let h = s.bottom - s.top;
                            let nl = (s.left + dx).clamp(0, (state.vw - w).max(0));
                            let nt = (s.top + dy).clamp(0, (state.vh - h).max(0));
                            RECT {
                                left: nl,
                                top: nt,
                                right: nl + w,
                                bottom: nt + h,
                            }
                        };
                        }
                        { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                    } else {
                        // 未框选（放大镜取色）阶段：1px 精准挪动十字准星与光标
                        let nx = (state.cursor_px.0 + dx).clamp(0, (state.vw - 1).max(0));
                        let ny = (state.cursor_px.1 + dy).clamp(0, (state.vh - 1).max(0));
                        state.cursor_px = (nx, ny);
                        let _ = SetCursorPos(state.vx + nx, state.vy + ny);
                        let _ = state.request_paint(true);
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                if state.editing_text_idx.is_some() {
                    state.commit_text_edit();
                    { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                } else if state.has_sel {
                    state.has_sel = false;
                    state.shape_menu_open = false;
                    state.stroke_menu_open = false;
                    state.ann.clear();
                    state.ann.active_tool = ToolKind::Select;
                    state.hover_btn = None;
                    { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                } else {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let x_dip = state.px_to_dip(x);
                let y_dip = state.px_to_dip(y);
                if state
                    .tb_box_dip
                    .is_some_and(|r| pt_in_rect(x_dip, y_dip, r))
                {
                    if state.shape_menu_open || state.stroke_menu_open {
                        state.shape_menu_open = false;
                        state.stroke_menu_open = false;
                        state.partial = false;
                        state.dirty.clear();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if state.has_sel && matches!(state.ann.active_tool, ToolKind::Text | ToolKind::Select) {
                    if let Some(hit_idx) = state.hit_text_stroke(x, y) {
                        state.ann.active_tool = ToolKind::Text;
                        state.editing_text_idx = Some(hit_idx);
                        state.selected_text_idx = Some(hit_idx);
                        state.partial = false;
                        state.dirty.clear();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        return LRESULT(0);
                    }
                }
                state.commit_text_edit();
                if state.has_sel && state.double_click_copy {
                    if let Some((w, h, bgra)) = state.crop_composited() {
                        state.finish_with(CaptureOutcome::CopyImage { width: w, height: h, bgra });
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let x_dip = state.px_to_dip(x);
                let y_dip = state.px_to_dip(y);

                // 1. 优先命中图标工具栏
                if let Some(hit) = state
                    .tb_hits
                    .iter()
                    .find(|h| pt_in_rect(x_dip, y_dip, h.rect))
                    .copied()
                {
                    state.handle_tb_click(hit.btn);
                    return LRESULT(0);
                }
                if state
                    .tb_box_dip
                    .is_some_and(|r| pt_in_rect(x_dip, y_dip, r))
                {
                    if state.shape_menu_open || state.stroke_menu_open {
                        state.shape_menu_open = false;
                        state.stroke_menu_open = false;
                        state.partial = false;
                        state.dirty.clear();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }

                // 点击工具栏和下拉菜单之外时自动收起「矩形/椭圆」「箭头/画笔」菜单
                if state.shape_menu_open || state.stroke_menu_open {
                    state.shape_menu_open = false;
                    state.stroke_menu_open = false;
                    state.partial = false;
                    state.dirty.clear();
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }

                // 2. 8 手柄精确拖拽缩放（任何工具下拖角点都能微调选区！）
                if let Some(handle) = state.hit_resize_handle(x, y) {
                    state.commit_text_edit();
                    state.drag_mode = DragMode::ResizingSel {
                        handle,
                        orig: state.normalized_sel(),
                    };
                    return LRESULT(0);
                }

                // 3. 已确认选区时的标注或平移
                if state.has_sel {
                    let s = state.normalized_sel();
                    let in_sel = x >= s.left && x <= s.right && y >= s.top && y <= s.bottom;
                    if matches!(state.ann.active_tool, ToolKind::Text | ToolKind::Select) {
                        if let Some(hit_idx) = state.hit_text_stroke(x, y) {
                            state.commit_text_edit();
                            if hit_idx < state.ann.strokes.len() && !state.ann.strokes[hit_idx].points.is_empty() {
                                let orig = state.ann.strokes[hit_idx].points[0];
                                state.selected_text_idx = Some(hit_idx);
                                state.drag_mode = DragMode::MovingText {
                                    idx: hit_idx,
                                    ox: x,
                                    oy: y,
                                    orig,
                                    moved: false,
                                };
                                state.partial = false;
                                state.dirty.clear();
                                let _ = InvalidateRect(Some(hwnd), None, false);
                                return LRESULT(0);
                            }
                        }
                    }
                    state.commit_text_edit();
                    if state.ann.active_tool == ToolKind::Text && in_sel {
                        state.selected_text_idx = None;
                        state.ann.push_stroke(Stroke {
                            kind: ToolKind::Text,
                            color: state.ann.active_color,
                            thickness: state.ann.active_thickness,
                            points: vec![(x, y)],
                            text: String::new(),
                            number: 0,
                            bold: state.ann.active_bold,
                            italic: state.ann.active_italic,
                            font_size: state.ann.active_font_size,
                        });
                        state.editing_text_idx = Some(state.ann.strokes.len() - 1);
                    } else if state.ann.active_tool == ToolKind::Number && in_sel {
                        let num = state.ann.next_number();
                        state.ann.push_stroke(Stroke {
                            kind: ToolKind::Number,
                            color: state.ann.active_color,
                            thickness: state.ann.active_thickness,
                            points: vec![(x, y)],
                            text: String::new(),
                            number: num,
                            bold: false,
                            italic: false,
                            font_size: 20,
                        });
                    } else if state.ann.active_tool == ToolKind::Eraser {
                        if in_sel {
                            state.ann.erase_at(x, y);
                        }
                    } else if state.ann.active_tool != ToolKind::Select {
                        state.drag_mode = DragMode::DrawingStroke;
                        state.ann.push_stroke(Stroke {
                            kind: state.ann.active_tool,
                            color: state.ann.active_color,
                            thickness: state.ann.active_thickness,
                            points: vec![(x, y)],
                            text: String::new(),
                            number: 0,
                            bold: false,
                            italic: false,
                            font_size: 20,
                        });
                    } else if in_sel {
                        state.selected_text_idx = None;
                        state.drag_mode = DragMode::MovingSel {
                            ox: x,
                            oy: y,
                            orig: s,
                        };
                    } else {
                        state.selected_text_idx = None;
                        state.ann.clear();
                        state.drag_mode = DragMode::Selecting;
                        state.sel_start = (x, y);
                        state.sel_rect = RECT {
                            left: x,
                            top: y,
                            right: x,
                            bottom: y,
                        };
                    }
                } else {
                    state.drag_mode = DragMode::Selecting;
                    state.sel_start = (x, y);
                    // 保留当前悬停吸附高亮直到拖出 >4px，防止点击微抖把窗口框变成 1px 小点
                    if state.hover_snap_rect.is_none() {
                        state.has_sel = true;
                        state.sel_rect = RECT {
                            left: x,
                            top: y,
                            right: x,
                            bottom: y,
                        };
                    }
                }
                { state.partial = false; state.dirty.clear(); let _ = InvalidateRect(Some(hwnd), None, false); }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let old_sel = state.sel_rect;
                state.cursor_px = (x, y);
                let mut erased = false;
                if state.has_sel && state.ann.active_tool == ToolKind::Eraser && (wparam.0 & 1) != 0 {
                    let s = state.normalized_sel();
                    if x >= s.left && x <= s.right && y >= s.top && y <= s.bottom && state.ann.erase_at(x, y) {
                        erased = true;
                    }
                }
                let x_dip = state.px_to_dip(x);
                let y_dip = state.px_to_dip(y);

                match state.drag_mode {
                    DragMode::Selecting => {
                        let dx = (x - state.sel_start.0).abs();
                        let dy = (y - state.sel_start.1).abs();
                        if dx >= 4 || dy >= 4 {
                            state.has_sel = true;
                            state.hover_snap_rect = None;
                            state.sel_rect = RECT {
                                left: state.sel_start.0,
                                top: state.sel_start.1,
                                right: x,
                                bottom: y,
                            };
                        }
                    }
                    DragMode::MovingSel { ox, oy, orig } => {
                        let w = orig.right - orig.left;
                        let h = orig.bottom - orig.top;
                        let nl = (orig.left + (x - ox)).clamp(0, (state.vw - w).max(0));
                        let nt = (orig.top + (y - oy)).clamp(0, (state.vh - h).max(0));
                        state.sel_rect = RECT {
                            left: nl,
                            top: nt,
                            right: nl + w,
                            bottom: nt + h,
                        };
                    }
                    DragMode::ResizingSel { handle, orig } => {
                        let mut r = orig;
                        match handle {
                            ResizeHandle::NW => {
                                r.left = x;
                                r.top = y;
                            }
                            ResizeHandle::N => r.top = y,
                            ResizeHandle::NE => {
                                r.right = x;
                                r.top = y;
                            }
                            ResizeHandle::E => r.right = x,
                            ResizeHandle::SE => {
                                r.right = x;
                                r.bottom = y;
                            }
                            ResizeHandle::S => r.bottom = y,
                            ResizeHandle::SW => {
                                r.left = x;
                                r.bottom = y;
                            }
                            ResizeHandle::W => r.left = x,
                        }
                        state.sel_rect = r;
                    }
                    DragMode::MovingText { idx, ox, oy, orig, moved } => {
                        let moved_now = moved || (x - ox).abs() >= 3 || (y - oy).abs() >= 3;
                        if moved_now {
                            let s = state.normalized_sel();
                            if let Some(st) = state.ann.strokes.get_mut(idx) {
                                if !st.points.is_empty() {
                                    st.points[0] = (
                                        (orig.0 + (x - ox)).clamp(s.left, (s.right - 8).max(s.left)),
                                        (orig.1 + (y - oy)).clamp(s.top, (s.bottom - 12).max(s.top)),
                                    );
                                }
                            }
                        }
                        state.drag_mode = DragMode::MovingText {
                            idx,
                            ox,
                            oy,
                            orig,
                            moved: moved_now,
                        };
                    }
                    DragMode::DrawingStroke => {
                        if let Some(last) = state.ann.strokes.last_mut() {
                            if last.kind == ToolKind::Brush {
                                // 过滤 <2px 的冗余微抖点，防止画笔堆积数千顶点拖慢重绘
                                let push = last.points.last().is_none_or(|&(lx, ly)| {
                                    (x - lx).abs() + (y - ly).abs() >= 2
                                });
                                if push {
                                    last.points.push((x, y));
                                }
                            } else if last.points.len() >= 2 {
                                if let Some(p) = last.points.last_mut() {
                                    *p = (x, y);
                                }
                            } else {
                                last.points.push((x, y));
                            }
                        }
                    }
                    DragMode::None => {
                        if !state.has_sel {
                            if let Some(found) = state.snap_rects.iter().find(|r| {
                                x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
                            }) {
                                state.hover_snap_rect = Some(*found);
                                state.sel_rect = *found;
                            } else {
                                state.hover_snap_rect = None;
                                state.sel_rect = RECT::default();
                            }
                        } else {
                            let next_hover = state
                                .tb_hits
                                .iter()
                                .find(|h| pt_in_rect(x_dip, y_dip, h.rect))
                                .map(|h| h.btn);
                            if next_hover == state.hover_btn {
                                return LRESULT(0);
                            }
                            state.hover_btn = next_hover;
                        }
                    }
                }
                let sel_same = old_sel.left == state.sel_rect.left
                    && old_sel.top == state.sel_rect.top
                    && old_sel.right == state.sel_rect.right
                    && old_sel.bottom == state.sel_rect.bottom;
                // 全部鼠标移动场景统一走自适应喘息节流，物理杜绝高回报率鼠标引发假死
                let can_partial = !erased
                    && state.have_frame
                    && ((matches!(state.drag_mode, DragMode::None) && !state.has_sel && sel_same)
                        || (matches!(state.drag_mode, DragMode::Selecting)
                            && state.has_sel
                            && state.painted_has_sel
                            && state.painted_selecting));
                let need_sync = state.request_paint(can_partial);
                // 释放 &mut CaptureState 借用后再同步 UpdateWindow，避免重入 WM_PAINT 造成别名借用
                let _ = state;
                if need_sync {
                    let _ = windows::Win32::Graphics::Gdi::UpdateWindow(hwnd);
                }
                LRESULT(0)
            }
            windows::Win32::UI::WindowsAndMessaging::WM_TIMER if wparam.0 == 77 => {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), 77);
                state.timer_pending = false;
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if matches!(state.drag_mode, DragMode::Selecting) {
                    let dx = (x - state.sel_start.0).abs();
                    let dy = (y - state.sel_start.1).abs();
                    if dx < 4 && dy < 4 {
                        if let Some(found) = state.hover_snap_rect.or_else(|| {
                            state
                                .snap_rects
                                .iter()
                                .find(|r| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                                .copied()
                        }) {
                            state.sel_rect = found;
                            state.has_sel = true;
                        }
                    } else {
                        state.sel_rect = state.normalized_sel();
                        state.has_sel = true;
                    }
                    state.hover_snap_rect = None;

                    // RecordPick 模式下框选完成直接进入录屏（带高亮外边界框 + 悬浮录屏工具条）
                    if state.purpose == CapturePurpose::RecordPick && state.has_sel {
                        let r = state.normalized_sel();
                        if r.right - r.left >= 16 && r.bottom - r.top >= 16 {
                            state.drag_mode = DragMode::None;
                            state.finish_with(CaptureOutcome::StartRecordRegion {
                                x: state.vx + r.left,
                                y: state.vy + r.top,
                                w: r.right - r.left,
                                h: r.bottom - r.top,
                            });
                            return LRESULT(0);
                        }
                    }
                } else if let DragMode::MovingText { idx, moved, .. } = state.drag_mode {
                    if !moved && state.ann.active_tool == ToolKind::Text {
                        state.editing_text_idx = Some(idx);
                    }
                    state.selected_text_idx = Some(idx);
                } else if matches!(state.drag_mode, DragMode::DrawingStroke) {
                    // 过滤单点误触或极小拖拽产生的无效图形，避免污染撤销栈
                    let drop_empty = state.ann.strokes.last().is_some_and(|s| {
                        matches!(
                            s.kind,
                            ToolKind::Rect
                                | ToolKind::Ellipse
                                | ToolKind::Arrow
                                | ToolKind::Mosaic
                                | ToolKind::Spotlight
                        ) && (s.points.len() < 2
                            || {
                                let (x0, y0) = s.points[0];
                                let (x1, y1) = s.points[s.points.len() - 1];
                                (x1 - x0).abs() < 2 && (y1 - y0).abs() < 2
                            })
                    });
                    if drop_empty {
                        state.ann.strokes.pop();
                    }
                } else if matches!(state.drag_mode, DragMode::ResizingSel { .. }) {
                    state.sel_rect = state.normalized_sel();
                }
                state.drag_mode = DragMode::None;
                state.request_paint_now();
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                state.paint();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                if state.timer_pending {
                    let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), 77);
                }
                let host = state.host_hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                let _ = PostMessageW(Some(host), WM_APP_CAPTURE_CLOSED, WPARAM(0), LPARAM(0));
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ============================================================================
// Direct2D 纯矢量图标工具栏 + 实时像素网格放大镜 + 真实马赛克/文字标注预览
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_icon_toolbar(
    c: &D2dCanvas,
    pal: &Palette,
    w_dip: f32,
    h_dip: f32,
    sel_l: f32,
    sel_t: f32,
    sel_r: f32,
    sel_b: f32,
    ann: &AnnotationStack,
    hover: Option<TbBtn>,
    shape_group_tool: ToolKind,
    shape_menu_open: bool,
    stroke_group_tool: ToolKind,
    stroke_menu_open: bool,
    tb_cfg: &ToolbarConfig,
) -> (D2D_RECT_F, Vec<TbHit>) {
    let is_visible = |id: &str| !tb_cfg.hidden_ids.iter().any(|h| h == id);
    let btn_sz = match tb_cfg.size.as_str() {
        "sm" => 28.0f32,
        "lg" => 38.0f32,
        _ => 32.0f32,
    };
    let gap = 3.0f32;
    let tb_h = btn_sz + 10.0;
    let drop_w = 14.0f32;

    // 矩形+椭圆、箭头+画笔 同时可见时，对称收纳为微信式「当前图标 + ⌄」下拉组合按钮
    let show_rect = is_visible("rect");
    let show_ellipse = is_visible("ellipse");
    let group_shape = show_rect && show_ellipse;
    let show_arrow = is_visible("arrow");
    let show_pen = is_visible("pen");
    let group_stroke = show_arrow && show_pen;

    // 动态计算实际可见工具栏精确宽度（与下方 cx 步进完全一致）
    let action_ids = [
        ("pin", TbBtn::Pin),
        ("scroll", TbBtn::Scroll),
        ("ocr", TbBtn::Ocr),
        ("save", TbBtn::Save),
    ];
    let mut calc_w = 7.0f32;
    if group_shape {
        calc_w += btn_sz + drop_w + gap;
    } else if show_rect || show_ellipse {
        calc_w += btn_sz + gap;
    }
    if group_stroke {
        calc_w += btn_sz + drop_w + gap;
    } else if show_arrow || show_pen {
        calc_w += btn_sz + gap;
    }
    for id in ["spotlight", "mosaic", "text", "number", "eraser"] {
        if is_visible(id) {
            calc_w += btn_sz + gap;
        }
    }
    let vis_undo = is_visible("undo");
    let vis_act = action_ids.iter().filter(|(id, _)| is_visible(id)).count();
    if vis_undo {
        calc_w += (btn_sz + gap) * 2.0; // 撤销 + 重做
    }
    if vis_act > 0 {
        calc_w += 8.0 + vis_act as f32 * (btn_sz + gap);
    }
    calc_w += 8.0 + (btn_sz + gap) + (btn_sz + 6.0) + 7.0;
    let tb_w = calc_w.max(120.0);
    let accent_col = if tb_cfg.style != "prism" {
        rgb(0x07C160)
    } else {
        pal.accent
    };
    let accent_fg = if tb_cfg.style != "prism" {
        rgb(0xFFFFFF)
    } else {
        pal.primary_btn_fg
    };

    let raw_x = match tb_cfg.align.as_str() {
        "left" => sel_l,
        "center" => (sel_l + sel_r - tb_w) * 0.5,
        _ => (sel_r - tb_w).max(sel_l),
    };
    let x0 = raw_x.clamp(10.0, (w_dip - tb_w - 10.0).max(10.0));
    let place_below = sel_b + tb_h + 16.0 <= h_dip;
    let y0 = if place_below {
        sel_b + 10.0
    } else if sel_t - tb_h - 16.0 >= 0.0 {
        sel_t - tb_h - 10.0
    } else {
        (sel_b - tb_h - 10.0).max(10.0)
    };

    let tb_box = rect(x0, y0, x0 + tb_w, y0 + tb_h);
    c.fill_rounded_rect(
        rect(tb_box.left, tb_box.top + 2.0, tb_box.right, tb_box.bottom + 3.0),
        11.0,
        rgba(0x000000, 0.22),
    );
    c.fill_rounded_rect(tb_box, 10.0, pal.card_bg);
    c.stroke_rounded_rect(tb_box, 10.0, 1.0, pal.card_border);

    let mut hits = Vec::with_capacity(18);
    let mut cx = x0 + 7.0;
    let cy = y0 + 5.0;

    let push_icon_btn = |cx: &mut f32,
                         hits: &mut Vec<TbHit>,
                         btn: TbBtn,
                         active: bool,
                         fg_override: Option<D2D1_COLOR_F>,
                         fill_override: Option<D2D1_COLOR_F>,
                         width: f32| {
        let r = rect(*cx, cy, *cx + width, cy + btn_sz);
        let is_hover = hover == Some(btn);
        if let Some(bg) = fill_override {
            c.fill_rounded_rect(r, 7.0, bg);
        } else if active {
            c.fill_rounded_rect(r, 7.0, accent_col);
        } else if is_hover {
            c.fill_rounded_rect(r, 7.0, pal.rail_item_hover_bg);
        }
        let icon_col = if active || fill_override.is_some() {
            accent_fg
        } else if let Some(ov) = fg_override {
            ov
        } else if is_hover {
            pal.text_primary
        } else {
            pal.text_body
        };
        draw_toolbar_glyph(c, btn, r, icon_col);
        hits.push(TbHit { rect: r, btn });
        *cx += width + gap;
    };

    // 1) 矢量标注工具图标（可配置显隐；矩形/椭圆 与 箭头/画笔 均可见时对称下拉收纳）
    let draw_group_btn = |cx: &mut f32,
                              hits: &mut Vec<TbHit>,
                              main_btn: TbBtn,
                              drop_btn: TbBtn,
                              tool: ToolKind,
                              icon_id: &str,
                              open: bool|
     -> D2D_RECT_F {
        let group_w = btn_sz + drop_w;
        let main_r = rect(*cx, cy, *cx + btn_sz, cy + btn_sz);
        let drop_r = rect(main_r.right, cy, *cx + group_w, cy + btn_sz);
        let full_r = rect(*cx, cy, *cx + group_w, cy + btn_sz);
        let active = ann.active_tool == tool;
        let h_main = hover == Some(main_btn);
        let h_drop = hover == Some(drop_btn);

        if active {
            c.fill_rounded_rect(main_r, 7.0, accent_col);
            if h_drop || open {
                c.fill_rounded_rect(drop_r, 6.0, pal.rail_item_hover_bg);
            }
        } else if h_main || h_drop || open {
            c.fill_rounded_rect(full_r, 7.0, pal.rail_item_hover_bg);
        }

        let main_col = if active {
            accent_fg
        } else if h_main {
            pal.text_primary
        } else {
            pal.text_body
        };
        draw_capture_tool_icon(c, icon_id, main_r, main_col);

        let chev_col = if h_drop || open {
            pal.text_primary
        } else {
            pal.text_muted
        };
        let chx = (drop_r.left + drop_r.right) * 0.5 - 0.5;
        let chy = (drop_r.top + drop_r.bottom) * 0.5;
        if open {
            c.draw_line(chx - 3.2, chy + 1.6, chx, chy - 1.8, 1.35, chev_col);
            c.draw_line(chx, chy - 1.8, chx + 3.2, chy + 1.6, 1.35, chev_col);
        } else {
            c.draw_line(chx - 3.2, chy - 1.5, chx, chy + 1.8, 1.35, chev_col);
            c.draw_line(chx, chy + 1.8, chx + 3.2, chy - 1.5, 1.35, chev_col);
        }

        hits.push(TbHit { rect: main_r, btn: main_btn });
        hits.push(TbHit { rect: drop_r, btn: drop_btn });
        *cx += group_w + gap;
        full_r
    };

    let shape_group_rect = if group_shape {
        let icon_id = if shape_group_tool == ToolKind::Ellipse { "ellipse" } else { "rect" };
        Some(draw_group_btn(
            &mut cx,
            &mut hits,
            TbBtn::ShapeGroup,
            TbBtn::ShapeDropdown,
            shape_group_tool,
            icon_id,
            shape_menu_open,
        ))
    } else {
        if show_rect {
            push_icon_btn(&mut cx, &mut hits, TbBtn::Rect, ann.active_tool == ToolKind::Rect, None, None, btn_sz);
        } else if show_ellipse {
            push_icon_btn(&mut cx, &mut hits, TbBtn::Ellipse, ann.active_tool == ToolKind::Ellipse, None, None, btn_sz);
        }
        None
    };

    let stroke_group_rect = if group_stroke {
        let icon_id = if stroke_group_tool == ToolKind::Brush { "pen" } else { "arrow" };
        Some(draw_group_btn(
            &mut cx,
            &mut hits,
            TbBtn::StrokeGroup,
            TbBtn::StrokeDropdown,
            stroke_group_tool,
            icon_id,
            stroke_menu_open,
        ))
    } else {
        if show_arrow {
            push_icon_btn(&mut cx, &mut hits, TbBtn::Arrow, ann.active_tool == ToolKind::Arrow, None, None, btn_sz);
        } else if show_pen {
            push_icon_btn(&mut cx, &mut hits, TbBtn::Brush, ann.active_tool == ToolKind::Brush, None, None, btn_sz);
        }
        None
    };

    for &(id, btn, active) in &[
        ("spotlight", TbBtn::Spotlight, ann.active_tool == ToolKind::Spotlight),
        ("mosaic", TbBtn::Mosaic, ann.active_tool == ToolKind::Mosaic),
        ("text", TbBtn::Text, ann.active_tool == ToolKind::Text),
        ("number", TbBtn::Number, ann.active_tool == ToolKind::Number),
        ("eraser", TbBtn::Eraser, ann.active_tool == ToolKind::Eraser),
    ] {
        if is_visible(id) {
            push_icon_btn(&mut cx, &mut hits, btn, active, None, None, btn_sz);
        }
    }

    // 2) 撤销 / 重做
    if vis_undo {
        let undo_col = if ann.strokes.is_empty() {
            Some(pal.text_muted)
        } else {
            None
        };
        push_icon_btn(&mut cx, &mut hits, TbBtn::Undo, false, undo_col, None, btn_sz);
        let redo_col = if ann.redo_strokes.is_empty() {
            Some(pal.text_muted)
        } else {
            None
        };
        push_icon_btn(&mut cx, &mut hits, TbBtn::Redo, false, redo_col, None, btn_sz);
    }

    // 3) 扩展功能图标组
    if vis_act > 0 {
        c.draw_line(cx + 2.0, y0 + 10.0, cx + 2.0, y0 + tb_h - 10.0, 1.0, pal.divider);
        cx += 8.0;
        for &(id, btn) in &action_ids {
            if is_visible(id) {
                push_icon_btn(&mut cx, &mut hits, btn, false, None, None, btn_sz);
            }
        }
    }

    c.draw_line(cx + 2.0, y0 + 10.0, cx + 2.0, y0 + tb_h - 10.0, 1.0, pal.divider);
    cx += 8.0;

    // 4) 取消 ×（红）与 确认完成 ✓（微信翠绿 / SnowAir 科技蓝实色高亮按钮）
    push_icon_btn(&mut cx, &mut hits, TbBtn::Cancel, false, Some(rgb(0xEF4444)), None, btn_sz);
    push_icon_btn(&mut cx, &mut hits, TbBtn::Confirm, false, None, Some(accent_col), btn_sz + 6.0);

    // 5) 下拉收纳菜单（「矩形/椭圆」或「箭头/画笔」，展开时避开二级属性条）
    let active_menu: Option<(D2D_RECT_F, ToolKind, [(TbBtn, &str, &str, ToolKind); 2])> =
        if group_shape && shape_menu_open {
            shape_group_rect.map(|r| {
                (
                    r,
                    shape_group_tool,
                    [
                        (TbBtn::PickShapeRect, "rect", "矩形", ToolKind::Rect),
                        (TbBtn::PickShapeEllipse, "ellipse", "椭圆", ToolKind::Ellipse),
                    ],
                )
            })
        } else if group_stroke && stroke_menu_open {
            stroke_group_rect.map(|r| {
                (
                    r,
                    stroke_group_tool,
                    [
                        (TbBtn::PickStrokeArrow, "arrow", "箭头", ToolKind::Arrow),
                        (TbBtn::PickStrokeBrush, "pen", "画笔", ToolKind::Brush),
                    ],
                )
            })
        } else {
            None
        };
    let menu_shown = active_menu.is_some();
    if let Some((anchor, cur_tool, items)) = active_menu {
        let menu_w = 122.0f32;
        let row_h = 36.0f32;
        let menu_h = row_h * 2.0 + 10.0;
        let mx = anchor.left.clamp(10.0, (w_dip - menu_w - 10.0).max(10.0));
        let my = if place_below && y0 + tb_h + menu_h + 12.0 <= h_dip {
            y0 + tb_h + 6.0
        } else {
            (y0 - menu_h - 6.0).max(8.0)
        };
        let menu_box = rect(mx, my, mx + menu_w, my + menu_h);
        c.fill_rounded_rect(
            rect(menu_box.left, menu_box.top + 2.0, menu_box.right, menu_box.bottom + 4.0),
            10.0,
            rgba(0x000000, 0.22),
        );
        c.fill_rounded_rect(menu_box, 9.0, pal.card_bg);
        c.stroke_rounded_rect(menu_box, 9.0, 1.0, pal.card_border);

        for (i, &(btn, icon_id, label, kind)) in items.iter().enumerate() {
            let ry = my + 5.0 + i as f32 * row_h;
            let rr = rect(mx + 5.0, ry, mx + menu_w - 5.0, ry + row_h - 2.0);
            let is_sel = cur_tool == kind;
            let is_hov = hover == Some(btn);
            if is_hov {
                c.fill_rounded_rect(rr, 7.0, pal.rail_item_hover_bg);
            } else if is_sel {
                c.fill_rounded_rect(rr, 7.0, pal.accent_soft_bg);
            }
            let col = if is_sel { accent_col } else { pal.text_primary };
            draw_capture_tool_icon(c, icon_id, rect(rr.left + 4.0, rr.top, rr.left + 32.0, rr.bottom), col);
            c.draw_text(
                label,
                &c.font_body,
                rect(rr.left + 36.0, rr.top, rr.right - 8.0, rr.bottom),
                col,
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
            hits.push(TbHit { rect: rr, btn });
        }
    }

    // 6) 二级属性条：文字工具展示 B/I + 4 档字号 + 6 色板；其余标注工具展示 3 档线宽 + 6 色板
    let sub_h = 34.0f32;
    let is_text = ann.active_tool == ToolKind::Text;
    let show_sub = !menu_shown
        && !matches!(
            ann.active_tool,
            ToolKind::Select | ToolKind::Eraser | ToolKind::Spotlight
        );
    if show_sub {
        let left_w = if is_text {
            2.0 * 24.0 + 8.0 + FONT_SIZE_LEVELS.len() as f32 * 24.0
        } else {
            3.0 * 24.0
        };
        let sub_w = left_w + 12.0 + COLOR_SWATCHES.len() as f32 * 22.0 + 16.0;
        let sub_x = x0.clamp(10.0, (w_dip - sub_w - 10.0).max(10.0));
        let sub_y = if place_below && y0 + tb_h + sub_h + 12.0 <= h_dip {
            y0 + tb_h + 6.0
        } else {
            (y0 - sub_h - 6.0).max(8.0)
        };
        let sub_box = rect(sub_x, sub_y, sub_x + sub_w, sub_y + sub_h);
        c.fill_rounded_rect(
            rect(sub_box.left, sub_box.top + 1.5, sub_box.right, sub_box.bottom + 2.5),
            9.0,
            rgba(0x000000, 0.20),
        );
        c.fill_rounded_rect(sub_box, 8.0, pal.card_bg);
        c.stroke_rounded_rect(sub_box, 8.0, 1.0, pal.card_border);

        let mut sx = sub_x + 8.0;
        let smy = sub_y + sub_h * 0.5;
        if is_text {
            for (btn, label, active) in [
                (TbBtn::TextBold, "B", ann.active_bold),
                (TbBtn::TextItalic, "I", ann.active_italic),
            ] {
                let hr = rect(sx, sub_y + 3.0, sx + 22.0, sub_y + sub_h - 3.0);
                if active {
                    c.fill_rounded_rect(hr, 6.0, pal.accent_soft_bg);
                } else if hover == Some(btn) {
                    c.fill_rounded_rect(hr, 6.0, pal.rail_item_hover_bg);
                }
                c.draw_text_styled(
                    label,
                    13.0,
                    btn == TbBtn::TextBold,
                    btn == TbBtn::TextItalic,
                    hr,
                    if active { accent_col } else { pal.text_body },
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
                hits.push(TbHit { rect: hr, btn });
                sx += 24.0;
            }
            c.draw_line(sx + 2.0, sub_y + 8.0, sx + 2.0, sub_y + sub_h - 8.0, 1.0, pal.divider);
            sx += 8.0;
            for &sz in &FONT_SIZE_LEVELS {
                let btn = TbBtn::FontSize(sz);
                let hr = rect(sx, sub_y + 3.0, sx + 22.0, sub_y + sub_h - 3.0);
                let sel = ann.active_font_size == sz;
                if sel {
                    c.fill_rounded_rect(hr, 6.0, pal.accent_soft_bg);
                } else if hover == Some(btn) {
                    c.fill_rounded_rect(hr, 6.0, pal.rail_item_hover_bg);
                }
                c.draw_text(
                    &sz.to_string(),
                    &c.font_small,
                    hr,
                    if sel { accent_col } else { pal.text_body },
                    ALIGN_CENTER,
                    VALIGN_CENTER,
                );
                hits.push(TbHit { rect: hr, btn });
                sx += 24.0;
            }
        } else {
            for &th in &THICKNESS_LEVELS {
                let btn = TbBtn::Thickness(th);
                let hr = rect(sx, sub_y + 3.0, sx + 22.0, sub_y + sub_h - 3.0);
                let sel = ann.active_thickness == th;
                let hov = hover == Some(btn);
                if sel || hov {
                    c.fill_rounded_rect(hr, 6.0, pal.rail_item_hover_bg);
                }
                let r_dot = match th {
                    2 => 2.8,
                    3 => 4.4,
                    _ => 6.4,
                };
                let mx = sx + 11.0;
                c.fill_rounded_rect(
                    rect(mx - r_dot, smy - r_dot, mx + r_dot, smy + r_dot),
                    r_dot,
                    if sel { accent_col } else { pal.text_body },
                );
                hits.push(TbHit { rect: hr, btn });
                sx += 24.0;
            }
        }

        c.draw_line(sx + 3.0, sub_y + 8.0, sx + 3.0, sub_y + sub_h - 8.0, 1.0, pal.divider);
        sx += 10.0;

        for (idx, &hex) in COLOR_SWATCHES.iter().enumerate() {
            let btn = TbBtn::Color(idx);
            let hr = rect(sx, sub_y + 3.0, sx + 20.0, sub_y + sub_h - 3.0);
            let sel = ann.active_color == hex;
            let dot_r = if sel || hover == Some(btn) { 6.6 } else { 5.2 };
            let mx = sx + 10.0;
            let dot = rect(mx - dot_r, smy - dot_r, mx + dot_r, smy + dot_r);
            c.fill_rounded_rect(dot, dot_r, rgb(hex));
            if hex == 0xFFFFFF {
                c.stroke_rounded_rect(dot, dot_r, 1.0, rgba(0x64748B, 0.55));
            }
            if sel {
                c.stroke_rounded_rect(
                    rect(mx - 8.2, smy - 8.2, mx + 8.2, smy + 8.2),
                    8.2,
                    1.5,
                    accent_col,
                );
            }
            hits.push(TbHit { rect: hr, btn });
            sx += 22.0;
        }
    }

    // 7) 鼠标悬停中文 Tooltip
    if let Some(hbtn) = hover {
        if !matches!(
            hbtn,
            TbBtn::PickShapeRect
                | TbBtn::PickShapeEllipse
                | TbBtn::PickStrokeArrow
                | TbBtn::PickStrokeBrush
        ) {
            if let Some(hit) = hits.iter().find(|h| h.btn == hbtn) {
                let label = if hbtn == TbBtn::ShapeGroup {
                    if shape_group_tool == ToolKind::Ellipse {
                        "椭圆标注（点击右侧箭头切换）"
                    } else {
                        "矩形标注（点击右侧箭头切换）"
                    }
                } else if hbtn == TbBtn::StrokeGroup {
                    if stroke_group_tool == ToolKind::Brush {
                        "画笔涂鸦（点击右侧箭头切换）"
                    } else {
                        "箭头标注（点击右侧箭头切换）"
                    }
                } else {
                    hbtn.tooltip()
                };
                let tip_w = (label.chars().count() as f32 * 10.2 + 20.0).clamp(56.0, 240.0);
                let tip_h = 24.0;
                let cx_btn = (hit.rect.left + hit.rect.right) * 0.5;
                let tx = (cx_btn - tip_w * 0.5).clamp(8.0, (w_dip - tip_w - 8.0).max(8.0));
                let ty = if place_below && !show_sub && !menu_shown && y0 + tb_h + tip_h + 10.0 <= h_dip {
                    y0 + tb_h + 6.0
                } else {
                    (y0 - tip_h - 6.0).max(6.0)
                };
                let tip_r = rect(tx, ty, tx + tip_w, ty + tip_h);
                c.fill_rounded_rect(tip_r, 6.0, rgba(0x18181B, 0.92));
                c.draw_text(label, &c.font_small, tip_r, rgb(0xFFFFFF), ALIGN_CENTER, VALIGN_CENTER);
            }
        }
    }

    (tb_box, hits)
}

fn draw_toolbar_glyph(c: &D2dCanvas, btn: TbBtn, r: D2D_RECT_F, col: D2D1_COLOR_F) {
    let id = match btn {
        TbBtn::Rect => "rect",
        TbBtn::Ellipse => "ellipse",
        TbBtn::Arrow => "arrow",
        TbBtn::Brush => "pen",
        TbBtn::Spotlight => "spotlight",
        TbBtn::Mosaic => "mosaic",
        TbBtn::Text => "text",
        TbBtn::Number => "number",
        TbBtn::Eraser => "eraser",
        TbBtn::Undo => "undo",
        TbBtn::Redo => "redo",
        TbBtn::Pin => "pin",
        TbBtn::Scroll => "scroll",
        TbBtn::Ocr => "ocr",
        TbBtn::Save => "save",
        TbBtn::Cancel => "cancel",
        TbBtn::Confirm => "confirm",
        TbBtn::ShapeGroup
        | TbBtn::ShapeDropdown
        | TbBtn::PickShapeRect
        | TbBtn::PickShapeEllipse
        | TbBtn::StrokeGroup
        | TbBtn::StrokeDropdown
        | TbBtn::PickStrokeArrow
        | TbBtn::PickStrokeBrush
        | TbBtn::Color(_)
        | TbBtn::Thickness(_)
        | TbBtn::TextBold
        | TbBtn::TextItalic
        | TbBtn::FontSize(_) => return,
    };
    draw_capture_tool_icon(c, id, r, col);
}

/// 公共 Direct2D 矢量截图工具图标绘制（同时供截图浮动工具栏与设置页「外观主题」所见即所得复用）
pub fn draw_capture_tool_icon(c: &D2dCanvas, id: &str, r: D2D_RECT_F, col: D2D1_COLOR_F) {
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;

    match id {
        "rect" => {
            c.stroke_rounded_rect(rect(cx - 6.5, cy - 5.5, cx + 6.5, cy + 5.5), 2.0, 1.6, col);
        }
        "ellipse" => {
            c.stroke_ellipse(rect(cx - 6.8, cy - 5.2, cx + 6.8, cy + 5.2), 1.6, col);
        }
        "arrow" => {
            // 微信风精致舒展的斜向箭头图标
            c.draw_line(cx - 5.5, cy + 5.5, cx + 5.0, cy - 5.0, 1.55, col);
            c.draw_line(cx + 5.2, cy - 5.2, cx + 0.2, cy - 4.8, 1.55, col);
            c.draw_line(cx + 5.2, cy - 5.2, cx + 4.8, cy - 0.2, 1.55, col);
        }
        "pen" => {
            c.draw_line(cx - 5.5, cy + 5.5, cx + 4.5, cy - 4.5, 2.2, col);
            c.draw_line(cx - 6.5, cy + 6.5, cx - 3.0, cy + 5.5, 1.5, col);
            c.draw_line(cx + 2.5, cy - 6.5, cx + 6.5, cy - 2.5, 1.6, col);
        }
        "spotlight" => {
            // 聚光灯高亮图标：四角取景框 + 中心高亮小圆
            let l = cx - 6.0;
            let r = cx + 6.0;
            let t = cy - 5.5;
            let b = cy + 5.5;
            let seg = 3.5;
            c.draw_line(l, t, l + seg, t, 1.55, col);
            c.draw_line(l, t, l, t + seg, 1.55, col);
            c.draw_line(r, t, r - seg, t, 1.55, col);
            c.draw_line(r, t, r, t + seg, 1.55, col);
            c.draw_line(l, b, l + seg, b, 1.55, col);
            c.draw_line(l, b, l, b - seg, 1.55, col);
            c.draw_line(r, b, r - seg, b, 1.55, col);
            c.draw_line(r, b, r, b - seg, 1.55, col);
            c.fill_rounded_rect(rect(cx - 2.6, cy - 2.6, cx + 2.6, cy + 2.6), 2.6, col);
        }
        "mosaic" => {
            let cell = 4.2;
            let sx = cx - cell * 1.5;
            let sy = cy - cell * 1.5;
            for gy in 0..3 {
                for gx in 0..3 {
                    if (gx + gy) % 2 == 0 {
                        let gr = rect(
                            sx + gx as f32 * cell + 0.4,
                            sy + gy as f32 * cell + 0.4,
                            sx + (gx + 1) as f32 * cell - 0.4,
                            sy + (gy + 1) as f32 * cell - 0.4,
                        );
                        c.fill_rounded_rect(gr, 0.8, col);
                    }
                }
            }
            c.stroke_rounded_rect(
                rect(sx - 0.5, sy - 0.5, sx + cell * 3.0 + 0.5, sy + cell * 3.0 + 0.5),
                1.5,
                1.1,
                col,
            );
        }
        "text" => {
            c.draw_line(cx - 5.8, cy - 5.8, cx + 5.8, cy - 5.8, 1.8, col);
            c.draw_line(cx - 5.8, cy - 5.8, cx - 5.8, cy - 3.2, 1.5, col);
            c.draw_line(cx + 5.8, cy - 5.8, cx + 5.8, cy - 3.2, 1.5, col);
            c.draw_line(cx, cy - 5.8, cx, cy + 6.0, 1.8, col);
            c.draw_line(cx - 2.6, cy + 6.0, cx + 2.6, cy + 6.0, 1.5, col);
        }
        "eraser" => {
            // 斜置橡皮块 + 底线
            c.draw_line(cx - 6.0, cy + 2.0, cx - 1.0, cy - 5.0, 1.7, col);
            c.draw_line(cx - 1.0, cy - 5.0, cx + 6.0, cy, 1.7, col);
            c.draw_line(cx + 6.0, cy, cx + 1.0, cy + 6.0, 1.7, col);
            c.draw_line(cx + 1.0, cy + 6.0, cx - 6.0, cy + 2.0, 1.7, col);
            c.draw_line(cx - 3.2, cy - 0.7, cx + 3.2, cy + 3.2, 1.4, col);
        }
        "number" => {
            c.stroke_rounded_rect(rect(cx - 6.5, cy - 6.5, cx + 6.5, cy + 6.5), 6.5, 1.5, col);
            c.draw_line(cx, cy - 3.5, cx, cy + 3.5, 1.6, col);
            c.draw_line(cx - 2.0, cy - 2.0, cx, cy - 3.5, 1.4, col);
        }
        "undo" => {
            c.draw_line(cx - 6.0, cy - 1.5, cx + 2.5, cy - 1.5, 1.6, col);
            c.draw_line(cx - 6.0, cy - 1.5, cx - 2.2, cy - 5.2, 1.6, col);
            c.draw_line(cx - 6.0, cy - 1.5, cx - 2.2, cy + 2.2, 1.6, col);
            c.draw_line(cx + 2.5, cy - 1.5, cx + 5.8, cy + 1.5, 1.6, col);
            c.draw_line(cx + 5.8, cy + 1.5, cx + 5.8, cy + 4.5, 1.6, col);
            c.draw_line(cx + 5.8, cy + 4.5, cx - 1.5, cy + 4.5, 1.6, col);
        }
        "redo" => {
            c.draw_line(cx + 6.0, cy - 1.5, cx - 2.5, cy - 1.5, 1.6, col);
            c.draw_line(cx + 6.0, cy - 1.5, cx + 2.2, cy - 5.2, 1.6, col);
            c.draw_line(cx + 6.0, cy - 1.5, cx + 2.2, cy + 2.2, 1.6, col);
            c.draw_line(cx - 2.5, cy - 1.5, cx - 5.8, cy + 1.5, 1.6, col);
            c.draw_line(cx - 5.8, cy + 1.5, cx - 5.8, cy + 4.5, 1.6, col);
            c.draw_line(cx - 5.8, cy + 4.5, cx + 1.5, cy + 4.5, 1.6, col);
        }
        "pin" => {
            c.draw_line(cx - 4.0, cy - 6.0, cx + 4.0, cy - 6.0, 1.7, col);
            c.draw_line(cx - 2.8, cy - 6.0, cx - 2.8, cy - 0.5, 1.4, col);
            c.draw_line(cx + 2.8, cy - 6.0, cx + 2.8, cy - 0.5, 1.4, col);
            c.draw_line(cx - 5.5, cy - 0.5, cx + 5.5, cy - 0.5, 1.8, col);
            c.draw_line(cx, cy - 0.5, cx, cy + 6.5, 1.6, col);
        }
        "scroll" => {
            c.stroke_rounded_rect(rect(cx - 5.5, cy - 6.5, cx + 5.5, cy + 6.5), 2.0, 1.3, col);
            c.draw_line(cx, cy - 3.8, cx, cy + 3.8, 1.4, col);
            c.draw_line(cx, cy - 3.8, cx - 2.4, cy - 1.4, 1.4, col);
            c.draw_line(cx, cy - 3.8, cx + 2.4, cy - 1.4, 1.4, col);
            c.draw_line(cx, cy + 3.8, cx - 2.4, cy + 1.4, 1.4, col);
            c.draw_line(cx, cy + 3.8, cx + 2.4, cy + 1.4, 1.4, col);
        }
        "ocr" => {
            c.draw_line(cx - 6.5, cy - 3.8, cx + 0.5, cy - 3.8, 1.4, col);
            c.draw_line(cx - 3.0, cy - 6.2, cx - 3.0, cy - 3.8, 1.4, col);
            c.draw_line(cx - 5.5, cy - 3.8, cx - 0.8, cy + 3.2, 1.4, col);
            c.draw_line(cx - 0.5, cy - 3.8, cx - 5.5, cy + 3.2, 1.4, col);
            c.draw_line(cx + 1.2, cy + 6.2, cx + 4.0, cy - 0.8, 1.4, col);
            c.draw_line(cx + 6.8, cy + 6.2, cx + 4.0, cy - 0.8, 1.4, col);
            c.draw_line(cx + 2.2, cy + 3.8, cx + 5.8, cy + 3.8, 1.3, col);
        }
        "save" => {
            c.draw_line(cx, cy - 6.0, cx, cy + 2.5, 1.6, col);
            c.draw_line(cx, cy + 2.5, cx - 3.5, cy - 1.0, 1.6, col);
            c.draw_line(cx, cy + 2.5, cx + 3.5, cy - 1.0, 1.6, col);
            c.draw_line(cx - 6.0, cy + 2.5, cx - 6.0, cy + 6.0, 1.6, col);
            c.draw_line(cx - 6.0, cy + 6.0, cx + 6.0, cy + 6.0, 1.6, col);
            c.draw_line(cx + 6.0, cy + 6.0, cx + 6.0, cy + 2.5, 1.6, col);
        }
        "cancel" => {
            c.draw_line(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, 1.8, col);
            c.draw_line(cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0, 1.8, col);
        }
        "confirm" => {
            c.draw_line(cx - 5.5, cy + 0.5, cx - 1.5, cy + 4.8, 2.0, col);
            c.draw_line(cx - 1.5, cy + 4.8, cx + 6.0, cy - 4.5, 2.0, col);
        }
        _ => {}
    }
}

/// 收集所有聚光灯高亮框（DIP 坐标），用于几何差集挖空
fn collect_spotlight_rects(strokes: &[Stroke], scale: f32, ox: i32, oy: i32) -> Vec<D2D_RECT_F> {
    strokes
        .iter()
        .filter(|s| s.kind == ToolKind::Spotlight && s.points.len() >= 2)
        .filter_map(|s| {
            let (x0, y0) = s.points[0];
            let (x1, y1) = *s.points.last().unwrap();
            let lx = (x0.min(x1) - ox) as f32 / scale;
            let rx = (x0.max(x1) - ox) as f32 / scale;
            let ty = (y0.min(y1) - oy) as f32 / scale;
            let by = (y0.max(y1) - oy) as f32 / scale;
            if rx >= lx + 2.0 && by >= ty + 2.0 {
                Some(rect(lx, ty, rx, by))
            } else {
                None
            }
        })
        .collect()
}

/// 使用 Direct2D + WIC 离屏渲染将标注以亚像素抗锯齿合成到裁剪后的 BGRA 缓冲（与预览 100% 一致）
#[allow(clippy::too_many_arguments)]
fn composite_annotations_d2d(
    out: &mut [u8],
    w: i32,
    h: i32,
    ox: i32,
    oy: i32,
    dpi: f32,
    strokes: &[Stroke],
    screen_bgra: &[u8],
    vw: i32,
    vh: i32,
) -> bool {
    if w <= 0 || h <= 0 || out.len() < (w * h * 4) as usize {
        return false;
    }
    let stride = (w * 4) as u32;
    let scale = dpi.max(96.0) / 96.0;
    unsafe {
        let Ok(factory): windows::core::Result<IWICImagingFactory> =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let Ok(wic_bmp) = factory.CreateBitmapFromMemory(
            w as u32,
            h as u32,
            &GUID_WICPixelFormat32bppPBGRA,
            stride,
            out,
        ) else {
            return false;
        };
        // 显式对齐 WIC 位图与 Direct2D 渲染目标的 DPI，确保高分屏标注导出清晰锐利、无缩放偏移
        let _ = wic_bmp.SetResolution(dpi as f64, dpi as f64);
        let Ok(canvas) = D2dCanvas::from_wic_bitmap(&wic_bmp, dpi) else {
            return false;
        };
        canvas.rt.BeginDraw();
        let spotlights = collect_spotlight_rects(strokes, scale, ox, oy);
        if !spotlights.is_empty() {
            canvas.fill_spotlight_mask(
                rect(0.0, 0.0, w as f32 / scale, h as f32 / scale),
                &spotlights,
                rgba(0x000000, 0.48),
            );
        }
        let export_pal = Palette::LIGHT;
        for s in strokes {
            draw_stroke_d2d(&canvas, s, scale, screen_bgra, vw, vh, ox, oy, false, false, &export_pal);
        }
        if canvas.rt.EndDraw(None, None).is_err() {
            return false;
        }
        drop(canvas);
        if wic_bmp.CopyPixels(std::ptr::null(), stride, out).is_err() {
            return false;
        }
        // 保持 32bpp BGRA 完全不透明，避免抗锯齿边缘 Alpha 影响 CF_DIB / PNG
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
        true
    }
}

/// 实时绘制 Direct2D 抗锯齿标注（同时供全屏预览与离屏高画质导出复用）
#[allow(clippy::too_many_arguments)]
fn draw_stroke_d2d(
    c: &D2dCanvas,
    s: &Stroke,
    scale: f32,
    screen_bgra: &[u8],
    vw: i32,
    vh: i32,
    ox: i32,
    oy: i32,
    is_editing: bool,
    is_selected: bool,
    pal: &Palette,
) {
    if s.points.is_empty() {
        return;
    }
    let col = rgb(s.color);
    let sw = s.thickness.clamp(1, 10) as f32;
    match s.kind {
        ToolKind::Rect if s.points.len() >= 2 => {
            let (x0, y0) = s.points[0];
            let (x1, y1) = *s.points.last().unwrap();
            c.stroke_rounded_rect(
                rect(
                    (x0.min(x1) - ox) as f32 / scale,
                    (y0.min(y1) - oy) as f32 / scale,
                    (x0.max(x1) - ox) as f32 / scale,
                    (y0.max(y1) - oy) as f32 / scale,
                ),
                2.5,
                sw,
                col,
            );
        }
        ToolKind::Ellipse if s.points.len() >= 2 => {
            let (x0, y0) = s.points[0];
            let (x1, y1) = *s.points.last().unwrap();
            c.stroke_ellipse(
                rect(
                    (x0.min(x1) - ox) as f32 / scale,
                    (y0.min(y1) - oy) as f32 / scale,
                    (x0.max(x1) - ox) as f32 / scale,
                    (y0.max(y1) - oy) as f32 / scale,
                ),
                sw,
                col,
            );
        }
        ToolKind::Arrow if s.points.len() >= 2 => {
            // 微信风丝滑渐宽燕尾箭头：细尖圆润起笔 -> 平滑渐宽杆身 -> 内凹燕尾 -> 饱满箭翼
            let ax = (s.points[0].0 - ox) as f32 / scale;
            let ay = (s.points[0].1 - oy) as f32 / scale;
            let bx = (s.points.last().unwrap().0 - ox) as f32 / scale;
            let by = (s.points.last().unwrap().1 - oy) as f32 / scale;
            let dx = bx - ax;
            let dy = by - ay;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 2.0 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let nx = -uy;
            let ny = ux;

            let k = match s.thickness {
                1..=2 => 0.85f32,
                3..=4 => 1.1f32,
                _ => 1.45f32,
            };
            let head_len = (18.0 * k).min(len * 0.52).max(6.0);
            let wing_w = head_len * 0.48;
            let notch_len = head_len * 0.78;
            let neck_w = (sw * 0.85).max(2.0).min(wing_w * 0.42);
            let tail_w = (sw * 0.28).max(0.75).min(neck_w * 0.55);

            let poly = [
                D2D_POINT_2F {
                    x: ax + nx * tail_w,
                    y: ay + ny * tail_w,
                },
                D2D_POINT_2F {
                    x: bx - ux * notch_len + nx * neck_w,
                    y: by - uy * notch_len + ny * neck_w,
                },
                D2D_POINT_2F {
                    x: bx - ux * head_len + nx * wing_w,
                    y: by - uy * head_len + ny * wing_w,
                },
                D2D_POINT_2F { x: bx, y: by },
                D2D_POINT_2F {
                    x: bx - ux * head_len - nx * wing_w,
                    y: by - uy * head_len - ny * wing_w,
                },
                D2D_POINT_2F {
                    x: bx - ux * notch_len - nx * neck_w,
                    y: by - uy * notch_len - ny * neck_w,
                },
                D2D_POINT_2F {
                    x: ax - nx * tail_w,
                    y: ay - ny * tail_w,
                },
            ];
            c.fill_rounded_rect(
                rect(ax - tail_w, ay - tail_w, ax + tail_w, ay + tail_w),
                tail_w,
                col,
            );
            c.fill_polygon(&poly, col);
        }
        ToolKind::Brush if s.points.len() >= 2 => {
            let pts: Vec<D2D_POINT_2F> = s
                .points
                .iter()
                .map(|&(px, py)| D2D_POINT_2F {
                    x: (px - ox) as f32 / scale,
                    y: (py - oy) as f32 / scale,
                })
                .collect();
            c.draw_polyline(&pts, sw, col);
        }
        ToolKind::Spotlight if s.points.len() >= 2 => {
            // 聚光灯高亮框本体已在 fill_spotlight_mask 挖空，这里仅描一圈克制的细亮白边框
            let (x0, y0) = s.points[0];
            let (x1, y1) = *s.points.last().unwrap();
            c.stroke_rounded_rect(
                rect(
                    (x0.min(x1) - ox) as f32 / scale,
                    (y0.min(y1) - oy) as f32 / scale,
                    (x0.max(x1) - ox) as f32 / scale,
                    (y0.max(y1) - oy) as f32 / scale,
                ),
                2.0,
                1.2,
                rgba(0xFFFFFF, 0.78),
            );
        }
        ToolKind::Mosaic if s.points.len() >= 2 => {
            let (x0, y0) = s.points[0];
            let (x1, y1) = *s.points.last().unwrap();
            let lx = x0.min(x1).clamp(0, vw - 1);
            let rx = x0.max(x1).clamp(0, vw - 1);
            let ty = y0.min(y1).clamp(0, vh - 1);
            let by = y0.max(y1).clamp(0, vh - 1);
            if rx <= lx || by <= ty {
                return;
            }
            let block = match s.thickness {
                1..=2 => 6i32,
                3..=4 => 10i32,
                _ => 16i32,
            };
            // 生成低分辨率小位图 + 单次最近邻 DrawBitmap，大面积马赛克告别数万次 fill_rect 卡死
            let gw = ((rx - lx + block - 1) / block).max(1);
            let gh = ((by - ty + block - 1) / block).max(1);
            let mut grid = vec![255u8; (gw * gh * 4) as usize];
            for gy in 0..gh {
                let sy0 = ty + gy * block;
                let sy1 = (sy0 + block).min(by);
                let cy = (sy0 + sy1) / 2;
                for gx in 0..gw {
                    let sx0 = lx + gx * block;
                    let sx1 = (sx0 + block).min(rx);
                    let cx = (sx0 + sx1) / 2;
                    let (r, g, b) = magnifier::sample_rgb(screen_bgra, vw, vh, cx, cy);
                    let i = ((gy * gw + gx) * 4) as usize;
                    grid[i] = b;
                    grid[i + 1] = g;
                    grid[i + 2] = r;
                    grid[i + 3] = 255;
                }
            }
            let dst = rect(
                (lx - ox) as f32 / scale,
                (ty - oy) as f32 / scale,
                (rx - ox) as f32 / scale,
                (by - oy) as f32 / scale,
            );
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp_opt = unsafe {
                c.rt.CreateBitmap(
                    D2D_SIZE_U {
                        width: gw as u32,
                        height: gh as u32,
                    },
                    Some(grid.as_ptr() as *const _),
                    (gw * 4) as u32,
                    &props,
                )
                .ok()
            };
            if let Some(bmp) = bmp_opt {
                c.draw_bitmap_nearest(&bmp, dst, rect(0.0, 0.0, gw as f32, gh as f32));
            } else {
                for gy in 0..gh {
                    let sy0 = ty + gy * block;
                    let sy1 = (sy0 + block).min(by);
                    for gx in 0..gw {
                        let sx0 = lx + gx * block;
                        let sx1 = (sx0 + block).min(rx);
                        let i = ((gy * gw + gx) * 4) as usize;
                        let hex = ((grid[i + 2] as u32) << 16)
                            | ((grid[i + 1] as u32) << 8)
                            | (grid[i] as u32);
                        c.fill_rect_aliased(
                            rect(
                                (sx0 - ox) as f32 / scale,
                                (sy0 - oy) as f32 / scale,
                                (sx1 - ox) as f32 / scale,
                                (sy1 - oy) as f32 / scale,
                            ),
                            rgb(hex),
                        );
                    }
                }
            }
        }
        ToolKind::Text => {
            let tx = (s.points[0].0 - ox) as f32 / scale;
            let ty = (s.points[0].1 - oy) as f32 / scale;
            let fsz = (s.font_size.clamp(10, 72) as f32) / scale;
            let display = if is_editing {
                if s.text.is_empty() {
                    "输入文字...".to_string()
                } else {
                    format!("{}|", s.text)
                }
            } else {
                s.text.clone()
            };
            let text_w: f32 = display
                .chars()
                .map(|ch| if ch.is_ascii() { fsz * 0.60 } else { fsz * 1.02 })
                .sum();
            let box_w = if is_editing {
                (text_w + 20.0).max(88.0)
            } else {
                (text_w + 12.0).max(32.0)
            };
            let box_h = (fsz * 1.45).max(24.0);
            let tr = rect(tx - 4.0, ty - 2.0, tx + box_w, ty + box_h + 2.0);
            if is_editing {
                c.fill_rounded_rect(tr, 5.0, rgba(0x18181B, 0.76));
                c.stroke_rounded_rect(tr, 5.0, 1.2, col);
            } else if is_selected {
                c.fill_rounded_rect(tr, 5.0, rgba(0x18181B, 0.22));
                c.stroke_rounded_rect(tr, 5.0, 1.2, pal.accent);
            }
            c.draw_text_styled(
                &display,
                fsz,
                s.bold,
                s.italic,
                rect(tx, ty, tx + box_w, ty + box_h),
                if is_editing && s.text.is_empty() {
                    rgba(0xFFFFFF, 0.65)
                } else {
                    col
                },
                ALIGN_LEFT,
                VALIGN_CENTER,
            );
        }
        ToolKind::Number => {
            let cx = (s.points[0].0 - ox) as f32 / scale;
            let cy = (s.points[0].1 - oy) as f32 / scale;
            let nr = rect(cx - 12.0, cy - 12.0, cx + 12.0, cy + 12.0);
            c.fill_rounded_rect(nr, 12.0, col);
            c.draw_text(
                &s.number.to_string(),
                &c.font_body_medium,
                nr,
                rgb(0xFFFFFF),
                ALIGN_CENTER,
                VALIGN_CENTER,
            );
        }
        _ => {}
    }
}

/// 计算放大镜 HUD 精确包围盒（DIP），绘制与局部脏区裁剪共用同一来源以防残影
#[inline]
fn magnifier_rect_dip(cx_px: i32, cy_px: i32, scale: f32, w_dip: f32, h_dip: f32) -> D2D_RECT_F {
    let hud_w = 11.0 * 14.0;
    let hud_h = 7.0 * 14.0 + 52.0;
    let cur_x = cx_px as f32 / scale;
    let cur_y = cy_px as f32 / scale;
    let x0 = if cur_x + 20.0 + hud_w <= w_dip - 8.0 {
        cur_x + 20.0
    } else {
        (cur_x - hud_w - 20.0).max(8.0)
    };
    let y0 = if cur_y + 20.0 + hud_h <= h_dip - 8.0 {
        cur_y + 20.0
    } else {
        (cur_y - hud_h - 20.0).max(8.0)
    };
    rect(x0, y0, x0 + hud_w, y0 + hud_h)
}

/// 计算选区左上角尺寸胶囊矩形（DIP）
fn sel_pill_rect_dip(sel: RECT, purpose: CapturePurpose, has_sel: bool, scale: f32, w_dip: f32) -> D2D_RECT_F {
    let sel_l = sel.left as f32 / scale;
    let sel_t = sel.top as f32 / scale;
    let pill_y = if sel_t >= 28.0 { sel_t - 24.0 } else { sel_t + 6.0 };
    let pill_w = if purpose == CapturePurpose::RecordPick && !has_sel {
        268.0
    } else {
        200.0
    };
    let px = sel_l.clamp(6.0, (w_dip - pill_w - 6.0).max(6.0));
    rect(px - 2.0, pill_y - 2.0, px + pill_w + 2.0, pill_y + 22.0)
}

/// 专业 11×7 像素网格放大镜 + 实时 HEX/RGB 取色卡片
#[allow(clippy::too_many_arguments)]
fn draw_magnifier_hud(
    c: &D2dCanvas,
    bgra: &[u8],
    vw: i32,
    vh: i32,
    cx_px: i32,
    cy_px: i32,
    scale: f32,
    w_dip: f32,
    h_dip: f32,
    pal: &Palette,
    mag_bmp: Option<&ID2D1Bitmap>,
    mag_buf: &mut [u8; 11 * 7 * 4],
) {
    let cols = 11i32;
    let rows = 7i32;
    let cell = 14.0f32;
    let hud_w = cols as f32 * cell;
    let grid_h = rows as f32 * cell;

    let card = magnifier_rect_dip(cx_px, cy_px, scale, w_dip, h_dip);
    let x0 = card.left;
    let y0 = card.top;
    c.fill_rounded_rect(card, 8.0, rgba(0x18181B, 0.94));

    let half_c = cols / 2;
    let half_r = rows / 2;
    if let Some(bmp) = mag_bmp {
        // 单次 CopyFromMemory + 最近邻 DrawBitmap 替代 77 次 fill_rect
        for ry in 0..rows {
            for rx in 0..cols {
                let (r, g, b) = magnifier::sample_rgb(
                    bgra,
                    vw,
                    vh,
                    cx_px + rx - half_c,
                    cy_px + ry - half_r,
                );
                let i = ((ry * cols + rx) * 4) as usize;
                mag_buf[i] = b;
                mag_buf[i + 1] = g;
                mag_buf[i + 2] = r;
                mag_buf[i + 3] = 255;
            }
        }
        unsafe {
            let _ = bmp.CopyFromMemory(None, mag_buf.as_ptr() as *const _, (cols * 4) as u32);
        }
        c.draw_bitmap_nearest(
            bmp,
            rect(x0, y0, x0 + hud_w, y0 + grid_h),
            rect(0.0, 0.0, cols as f32, rows as f32),
        );
    } else {
        for ry in 0..rows {
            for rx in 0..cols {
                let (r, g, b) = magnifier::sample_rgb(
                    bgra,
                    vw,
                    vh,
                    cx_px + rx - half_c,
                    cy_px + ry - half_r,
                );
                let pr = rect(
                    x0 + rx as f32 * cell,
                    y0 + ry as f32 * cell,
                    x0 + (rx + 1) as f32 * cell,
                    y0 + (ry + 1) as f32 * cell,
                );
                let hex = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                c.fill_rect_aliased(pr, rgb(hex));
            }
        }
    }

    let grid_line = rgba(0xFFFFFF, 0.12);
    for i in 1..cols {
        let gx = x0 + i as f32 * cell;
        c.draw_line(gx, y0, gx, y0 + grid_h, 0.6, grid_line);
    }
    for j in 1..rows {
        let gy = y0 + j as f32 * cell;
        c.draw_line(x0, gy, x0 + hud_w, gy, 0.6, grid_line);
    }
    let center_box = rect(
        x0 + half_c as f32 * cell,
        y0 + half_r as f32 * cell,
        x0 + (half_c + 1) as f32 * cell,
        y0 + (half_r + 1) as f32 * cell,
    );
    // 放大镜底卡始终为深色（#18181B），若当前强调色过深（如浅色模式下的石墨曜黑），自动提亮为银白保证对比度
    let lum = 0.2126 * pal.accent.r + 0.7152 * pal.accent.g + 0.0722 * pal.accent.b;
    let hud_accent = if lum < 0.25 { rgb(0xE4E4E7) } else { pal.accent };
    c.stroke_rounded_rect(center_box, 0.0, 1.8, hud_accent);

    let (r, g, b) = magnifier::sample_rgb(bgra, vw, vh, cx_px, cy_px);
    let hex = magnifier::format_hex(r, g, b);
    let color_u32 = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    let iy = y0 + grid_h;

    c.draw_text(
        &format!("{cx_px}, {cy_px}"),
        &c.font_mono,
        rect(x0 + 8.0, iy + 4.0, x0 + hud_w - 8.0, iy + 22.0),
        rgb(0x94A3B8),
        ALIGN_LEFT,
        VALIGN_CENTER,
    );
    c.draw_text(
        "按 C 取色",
        &c.font_small,
        rect(x0 + 8.0, iy + 4.0, x0 + hud_w - 8.0, iy + 22.0),
        hud_accent,
        ALIGN_RIGHT,
        VALIGN_CENTER,
    );

    let sw = rect(x0 + 8.0, iy + 28.0, x0 + 21.0, iy + 41.0);
    c.fill_rounded_rect(sw, 3.0, rgb(color_u32));
    c.stroke_rounded_rect(sw, 3.0, 1.0, rgba(0xFFFFFF, 0.4));
    c.draw_text(
        &hex,
        &c.font_mono,
        rect(x0 + 27.0, iy + 24.0, x0 + hud_w - 8.0, iy + 45.0),
        rgb(0xFFFFFF),
        ALIGN_LEFT,
        VALIGN_CENTER,
    );

    let mut hud_border = hud_accent;
    hud_border.a = 0.55;
    c.stroke_rounded_rect(card, 8.0, 1.0, hud_border);
}

#[inline]
fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[inline]
fn pt_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
fn clamp_rect(r: D2D_RECT_F, w_dip: f32, h_dip: f32) -> D2D_RECT_F {
    let left = r.left.clamp(0.0, w_dip);
    let top = r.top.clamp(0.0, h_dip);
    let right = r.right.clamp(left, w_dip);
    let bottom = r.bottom.clamp(top, h_dip);
    D2D_RECT_F { left, top, right, bottom }
}

#[inline]
fn pad_rect(r: D2D_RECT_F, pad: f32, w_dip: f32, h_dip: f32) -> D2D_RECT_F {
    clamp_rect(rect(r.left - pad, r.top - pad, r.right + pad, r.bottom + pad), w_dip, h_dip)
}

#[inline]
fn union_rect(a: D2D_RECT_F, b: D2D_RECT_F) -> D2D_RECT_F {
    rect(
        a.left.min(b.left),
        a.top.min(b.top),
        a.right.max(b.right),
        a.bottom.max(b.bottom),
    )
}

#[inline]
fn rects_intersect(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}
