//! 延迟初始化的 Direct2D1 + DirectWrite 上下文
//! 严格遵循「按需创建、关闭即 Drop」原则：闲时常驻进程不会加载任何 Direct2D 渲染目标

use crate::core::theme::Palette;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_CAP_STYLE_ROUND, D2D1_COMBINE_MODE_EXCLUDE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_DEFAULT, D2D1CreateFactory, ID2D1Bitmap, ID2D1DeviceContext,
    ID2D1Factory, ID2D1Geometry, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Imaging::IWICBitmap;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, PCWSTR, Result, w};

/// 绑定到单个窗口生命周期的 Direct2D + DirectWrite 绘图器；窗口销毁时整块 Drop 释放全部 COM 资源
pub struct D2dCanvas {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub rt: ID2D1RenderTarget,
    hwnd_rt: Option<ID2D1HwndRenderTarget>,
    pub brush: ID2D1SolidColorBrush,
    round_stroke: Option<ID2D1StrokeStyle>,
    // 常用字体格式（纯 Windows 原生 Microsoft YaHei UI / Consolas，零字体打包体积）
    pub font_brand: IDWriteTextFormat,
    pub font_title: IDWriteTextFormat,
    pub font_nav: IDWriteTextFormat,
    pub font_body: IDWriteTextFormat,
    /// 单行正文格式：强制不换行并按像素宽度自动补省略号（…）
    pub font_body_ellipsis: IDWriteTextFormat,
    pub font_body_medium: IDWriteTextFormat,
    pub font_small: IDWriteTextFormat,
    /// 超紧凑单行角标字体（9.5px，不换行，专用于快捷键角标）
    pub font_badge: IDWriteTextFormat,
    pub font_mono: IDWriteTextFormat,
}

impl D2dCanvas {
    pub fn new(hwnd: HWND, dpi: f32) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let width = (rc.right - rc.left).max(1) as u32;
            let height = (rc.bottom - rc.top).max(1) as u32;

            // 轻量 2D 界面使用 SOFTWARE 渲染目标：避免加载数十 MB 显卡驱动 DLL 与 20+ GPU 驱动线程
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width, height },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };

            let hwnd_rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            let rt: ID2D1RenderTarget = hwnd_rt.cast()?;
            Self::init_with_rt(factory, dwrite, rt, Some(hwnd_rt), dpi)
        }
    }

    /// 创建基于 WIC 离屏位图的 Direct2D 渲染画布（用于高画质抗锯齿导出合成，用完即 Drop）
    pub fn from_wic_bitmap(wic_bmp: &IWICBitmap, dpi: f32) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let rt = factory.CreateWicBitmapRenderTarget(wic_bmp, &rt_props)?;
            Self::init_with_rt(factory, dwrite, rt, None, dpi)
        }
    }

    unsafe fn init_with_rt(
        factory: ID2D1Factory,
        dwrite: IDWriteFactory,
        rt: ID2D1RenderTarget,
        hwnd_rt: Option<ID2D1HwndRenderTarget>,
        dpi: f32,
    ) -> Result<Self> {
        unsafe {
            rt.SetDpi(dpi, dpi);
            // 显式锁死最高质量几何抗锯齿，防止箭头/圆角/斜线在部分环境下退化为锯齿
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_DEFAULT);
            let brush = rt.CreateSolidColorBrush(&Palette::LIGHT.text_primary, None)?;
            let round_stroke = factory
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 2.0,
                        ..Default::default()
                    },
                    None,
                )
                .ok();

            let font_brand = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                14.0,
                false,
            )?;
            let font_title = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                16.0,
                false,
            )?;
            let font_nav = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_MEDIUM,
                13.0,
                false,
            )?;
            let font_body = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.5,
                true,
            )?;
            let font_body_ellipsis = make_ellipsis_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.5,
            )?;
            let font_body_medium = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_MEDIUM,
                12.5,
                false,
            )?;
            let font_small = make_format(
                &dwrite,
                w!("Microsoft YaHei UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.0,
                true,
            )?;
            let font_badge = make_ellipsis_format(
                &dwrite,
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_NORMAL,
                9.5,
            )?;
            let font_mono = make_format(
                &dwrite,
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.5,
                false,
            )?;

            Ok(Self {
                factory,
                dwrite,
                rt,
                hwnd_rt,
                brush,
                round_stroke,
                font_brand,
                font_title,
                font_nav,
                font_body,
                font_body_ellipsis,
                font_body_medium,
                font_small,
                font_badge,
                font_mono,
            })
        }
    }

    pub fn resize(&self, width_px: u32, height_px: u32) {
        if let Some(hrt) = &self.hwnd_rt {
            unsafe {
                let _ = hrt.Resize(&D2D_SIZE_U {
                    width: width_px.max(1),
                    height: height_px.max(1),
                });
            }
        }
    }

    /// 绘制位图：1:1 原尺寸时使用最近邻保持点对点锐利，缩放时优先使用双三次高质量插值
    pub fn draw_bitmap_scaled(
        &self,
        bmp: &ID2D1Bitmap,
        dst: D2D_RECT_F,
        src: D2D_RECT_F,
        is_exact_1to1: bool,
    ) {
        unsafe {
            if is_exact_1to1 {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    Some(&src),
                );
            } else if let Ok(dc) = self.rt.cast::<ID2D1DeviceContext>() {
                dc.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    Some(&src),
                    None,
                );
            } else {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&dst),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&src),
                );
            }
        }
    }

    pub fn set_dpi(&self, dpi: f32) {
        unsafe {
            self.rt.SetDpi(dpi, dpi);
        }
    }

    pub fn fill_rect(&self, rect: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&color);
            self.rt.FillRectangle(&rect, &self.brush);
        }
    }

    /// 像素对齐矩形快填（关闭逐图元抗锯齿，适合大面积暗幕/色块，完后恢复高质量抗锯齿）
    pub fn fill_rect_aliased(&self, rect: D2D_RECT_F, color: D2D1_COLOR_F) {
        unsafe {
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            self.brush.SetColor(&color);
            self.rt.FillRectangle(&rect, &self.brush);
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    /// 点对点最近邻绘制位图子区域（专供截图局部脏区恢复与 11×7 放大镜位图）
    pub fn draw_bitmap_nearest(&self, bmp: &ID2D1Bitmap, dst: D2D_RECT_F, src: D2D_RECT_F) {
        unsafe {
            self.rt.DrawBitmap(
                bmp,
                Some(&dst),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                Some(&src),
            );
        }
    }

    /// 多框聚光灯暗幕：用几何差集一次性挖空所有高亮框，框内保持 100% 原始清晰度像素且不重叠压暗
    pub fn fill_spotlight_mask(&self, bounds: D2D_RECT_F, cutouts: &[D2D_RECT_F], color: D2D1_COLOR_F) {
        if cutouts.is_empty() {
            return;
        }
        unsafe {
            let Ok(base) = self.factory.CreateRectangleGeometry(&bounds) else {
                return;
            };
            let Ok(mut cur): Result<ID2D1Geometry> = base.cast() else {
                return;
            };
            for hole in cutouts {
                if hole.right <= hole.left + 1.0 || hole.bottom <= hole.top + 1.0 {
                    continue;
                }
                let Ok(hole_geo) = self.factory.CreateRectangleGeometry(hole) else {
                    continue;
                };
                let Ok(next_path) = self.factory.CreatePathGeometry() else {
                    continue;
                };
                let Ok(sink) = next_path.Open() else {
                    continue;
                };
                let combined = cur.CombineWithGeometry(
                    &hole_geo,
                    D2D1_COMBINE_MODE_EXCLUDE,
                    None,
                    0.25,
                    &sink,
                );
                let _ = sink.Close();
                if combined.is_ok() {
                    if let Ok(next_geo) = next_path.cast::<ID2D1Geometry>() {
                        cur = next_geo;
                    }
                }
            }
            self.brush.SetColor(&color);
            self.rt.FillGeometry(&cur, &self.brush, None);
        }
    }

    /// 绘制「雪棱轻玻」标志性顶部径向氛围光晕（冰川蓝 / 日落琥珀平滑切换）
    pub fn fill_radial_aura(
        &self,
        rect: D2D_RECT_F,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        inner: D2D1_COLOR_F,
        outer: D2D1_COLOR_F,
    ) {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: inner,
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: outer,
                },
            ];
            let Ok(stop_col) =
                self.rt
                    .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: rx.max(1.0),
                radiusY: ry.max(1.0),
            };
            if let Ok(rbrush) = self.rt.CreateRadialGradientBrush(&props, None, &stop_col) {
                self.rt.FillRectangle(&rect, &rbrush);
            }
        }
    }

    pub fn fill_rounded_rect(&self, rect: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&color);
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            self.rt.FillRoundedRectangle(&rr, &self.brush);
        }
    }

    pub fn stroke_rounded_rect(
        &self,
        rect: D2D_RECT_F,
        radius: f32,
        stroke_width: f32,
        color: D2D1_COLOR_F,
    ) {
        unsafe {
            self.brush.SetColor(&color);
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            self.rt
                .DrawRoundedRectangle(&rr, &self.brush, stroke_width, None);
        }
    }

    pub fn stroke_ellipse(
        &self,
        rect: D2D_RECT_F,
        stroke_width: f32,
        color: D2D1_COLOR_F,
    ) {
        unsafe {
            self.brush.SetColor(&color);
            let el = D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: (rect.left + rect.right) * 0.5,
                    y: (rect.top + rect.bottom) * 0.5,
                },
                radiusX: ((rect.right - rect.left) * 0.5).max(0.5),
                radiusY: ((rect.bottom - rect.top) * 0.5).max(0.5),
            };
            self.rt.DrawEllipse(&el, &self.brush, stroke_width, None);
        }
    }

    pub fn draw_line(
        &self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke_width: f32,
        color: D2D1_COLOR_F,
    ) {
        unsafe {
            self.brush.SetColor(&color);
            self.rt.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &self.brush,
                stroke_width,
                None,
            );
        }
    }

    /// 一次性提交整条圆角圆头折线（画笔涂鸦专供，比逐段 DrawLine 快 10 倍以上且无断节）
    pub fn draw_polyline(&self, pts: &[D2D_POINT_2F], stroke_width: f32, color: D2D1_COLOR_F) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.brush.SetColor(&color);
                self.rt
                    .DrawGeometry(&geo, &self.brush, stroke_width, self.round_stroke.as_ref());
            }
        }
    }

    pub fn push_clip(&self, rect: D2D_RECT_F) {
        unsafe {
            self.rt
                .PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
    }

    /// 使用 DirectWrite 精确测量文本在给定最大折行宽度下的真实排版宽高 (width_dip, height_dip)
    pub fn measure_text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        max_width: f32,
    ) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, 18.0);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mw = max_width.max(16.0);
        unsafe {
            let _ = format.SetTextAlignment(ALIGN_LEFT);
            let _ = format.SetParagraphAlignment(VALIGN_TOP);
            if let Ok(layout) = self.dwrite.CreateTextLayout(&wide, format, mw, 100_000.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut m).is_ok() {
                    let w = m.widthIncludingTrailingWhitespace.max(m.width).min(mw);
                    let h = m.height.max(18.0);
                    return (w, h);
                }
            }
        }
        // 极端兜底估算
        let approx_lines = ((text.chars().count() as f32 * 13.0) / mw).ceil().max(1.0);
        (mw, approx_lines * 20.0)
    }

    pub fn draw_text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        rect: D2D_RECT_F,
        color: D2D1_COLOR_F,
        align: DWRITE_TEXT_ALIGNMENT,
        valign: DWRITE_PARAGRAPH_ALIGNMENT,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let _ = format.SetTextAlignment(align);
            let _ = format.SetParagraphAlignment(valign);
            self.brush.SetColor(&color);
            self.rt.DrawText(
                &wide,
                format,
                &rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }

    pub fn draw_text_styled(
        &self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        rect: D2D_RECT_F,
        color: D2D1_COLOR_F,
        align: DWRITE_TEXT_ALIGNMENT,
        valign: DWRITE_PARAGRAPH_ALIGNMENT,
    ) {
        let weight = if bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let style = if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        unsafe {
            if let Ok(fmt) = self.dwrite.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                size.clamp(10.0, 72.0),
                w!("zh-CN"),
            ) {
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                self.draw_text(text, &fmt, rect, color, align, valign);
            }
        }
    }

    /// 100% 矢量还原原创蓝白折纸棱镜 Logo（FeatherPrismLogo，viewBox 0..28）
    pub fn draw_prism_logo(&self, x: f32, y: f32, size: f32, pal: &Palette) {
        let scale = size / 28.0;
        let blade1 = [
            D2D_POINT_2F {
                x: x + 5.0 * scale,
                y: y + 19.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 14.5 * scale,
                y: y + 4.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 18.5 * scale,
                y: y + 11.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 9.5 * scale,
                y: y + 23.5 * scale,
            },
        ];
        let blade2 = [
            D2D_POINT_2F {
                x: x + 12.5 * scale,
                y: y + 23.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 23.0 * scale,
                y: y + 9.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 23.0 * scale,
                y: y + 17.5 * scale,
            },
            D2D_POINT_2F {
                x: x + 16.5 * scale,
                y: y + 23.5 * scale,
            },
        ];

        self.fill_polygon(&blade1, pal.accent);
        self.fill_polygon(&blade2, pal.accent_blade2);
    }

    pub fn fill_polygon(&self, pts: &[D2D_POINT_2F], color: D2D1_COLOR_F) {
        if pts.len() < 3 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.brush.SetColor(&color);
                self.rt.FillGeometry(&geo, &self.brush, None);
            }
        }
    }

    /// 绘制原型同款极简药丸开关 (CleanSwitch: 36x20 DIP)
    pub fn draw_switch(
        &self,
        rect: D2D_RECT_F,
        checked: bool,
        active_color: D2D1_COLOR_F,
        pal: &Palette,
    ) {
        let h = rect.bottom - rect.top;
        let r = h * 0.5;
        let track_color = if checked {
            active_color
        } else {
            pal.switch_off
        };
        self.fill_rounded_rect(rect, r, track_color);

        let pad = 2.0;
        let knob_d = h - pad * 2.0;
        let knob_x = if checked {
            rect.right - pad - knob_d
        } else {
            rect.left + pad
        };
        let knob = D2D_RECT_F {
            left: knob_x,
            top: rect.top + pad,
            right: knob_x + knob_d,
            bottom: rect.top + pad + knob_d,
        };
        let lum = 0.299 * active_color.r + 0.587 * active_color.g + 0.114 * active_color.b;
        let knob_col = if checked && lum > 0.72 {
            D2D1_COLOR_F {
                r: 0.094,
                g: 0.094,
                b: 0.106,
                a: 1.0,
            }
        } else {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            }
        };
        self.fill_rounded_rect(knob, knob_d * 0.5, knob_col);
    }
}

/// 文本对齐快捷常量重导出
pub const ALIGN_LEFT: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_LEADING;
pub const ALIGN_CENTER: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_CENTER;
pub const ALIGN_RIGHT: DWRITE_TEXT_ALIGNMENT = DWRITE_TEXT_ALIGNMENT_TRAILING;
#[allow(dead_code)]
pub const VALIGN_TOP: DWRITE_PARAGRAPH_ALIGNMENT = DWRITE_PARAGRAPH_ALIGNMENT_NEAR;
pub const VALIGN_CENTER: DWRITE_PARAGRAPH_ALIGNMENT = DWRITE_PARAGRAPH_ALIGNMENT_CENTER;

unsafe fn make_format(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
    wrap: bool,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = dwrite.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        })?;
        Ok(fmt)
    }
}

/// 创建单行不换行 + DirectWrite 原生字符级省略号（…）裁剪的文本格式
unsafe fn make_ellipsis_format(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let fmt = make_format(dwrite, family, weight, size, false)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let sign = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
        fmt.SetTrimming(&trimming, &sign)?;
        Ok(fmt)
    }
}
