//! PrismLite 可选高精度离线 OCR 助手 (`prism-ocr.exe`)
//! 用法: prism-ocr.exe <image_path> <det_model_dir> <rec_model_dir>
//! 输出: JSON 数组 [{"t":"...", "l":0, "y":0, "r":100, "b":20}, ...] 到 stdout

use image::{DynamicImage, Rgb, RgbImage};
use miniserde::json;
use pure_onnx_ocr::OcrEngineBuilder;
use std::env;
use std::process;

const BORDER_PAD_PX: u32 = 16;

struct DetItem {
    text: String,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

fn estimate_border_rgb(img: &RgbImage) -> [u8; 3] {
    let (w, h) = img.dimensions();
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut cnt = 0u64;
    for y in 0..h {
        let on_y = y == 0 || y + 1 == h;
        for x in 0..w {
            if !on_y && x != 0 && x + 1 != w {
                continue;
            }
            let p = img.get_pixel(x, y);
            r_sum += p[0] as u64;
            g_sum += p[1] as u64;
            b_sum += p[2] as u64;
            cnt += 1;
        }
    }
    if cnt == 0 {
        [255, 255, 255]
    } else {
        [(r_sum / cnt) as u8, (g_sum / cnt) as u8, (b_sum / cnt) as u8]
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 4 {
        eprintln!("Usage: prism-ocr <image_path> <det_dir> <rec_dir>");
        process::exit(2);
    }
    let img_path = &args[1];
    let det_dir = &args[2];
    let rec_dir = &args[3];

    let src = match image::open(img_path) {
        Ok(i) => i.to_rgb8(),
        Err(e) => {
            eprintln!("load image failed: {e}");
            process::exit(1);
        }
    };

    let (orig_w, orig_h) = src.dimensions();
    let border = estimate_border_rgb(&src);
    let pad = BORDER_PAD_PX;
    let mut padded = RgbImage::from_pixel(orig_w + pad * 2, orig_h + pad * 2, Rgb(border));
    for (x, y, px) in src.enumerate_pixels() {
        padded.put_pixel(x + pad, y + pad, *px);
    }

    let engine = match OcrEngineBuilder::new()
        .det_model_dir(det_dir)
        .rec_model_dir(rec_dir)
        .build()
    {
        Ok(e) => e,
        Err(e) => {
            eprintln!("build engine failed: {e}");
            process::exit(1);
        }
    };

    let results = match engine.run_from_image(&DynamicImage::ImageRgb8(padded)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("inference failed: {e}");
            process::exit(1);
        }
    };

    let pad_f = pad as f32;
    let mut items: Vec<DetItem> = Vec::with_capacity(results.len());
    for item in results {
        let text = item.text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, 0f32, 0f32);
        for p in item.bounding_box.exterior().points() {
            l = l.min(p.x() as f32 - pad_f);
            t = t.min(p.y() as f32 - pad_f);
            r = r.max(p.x() as f32 - pad_f);
            b = b.max(p.y() as f32 - pad_f);
        }
        if r > l && b > t {
            items.push(DetItem {
                text,
                l: l.max(0.0),
                t: t.max(0.0),
                r: r.min(orig_w as f32),
                b: b.min(orig_h as f32),
            });
        }
    }

    // 按垂直中心聚类成水平行，行内按 X 排序
    items.sort_by(|a, b| {
        let ca = (a.t + a.b) * 0.5;
        let cb = (b.t + b.b) * 0.5;
        ca.partial_cmp(&cb)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.l.partial_cmp(&b.l).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut groups: Vec<Vec<DetItem>> = Vec::new();
    for it in items {
        let cy = (it.t + it.b) * 0.5;
        let ih = (it.b - it.t).max(1.0);
        let mut hit = None;
        for (gi, g) in groups.iter().enumerate().rev() {
            let avg_cy = g.iter().map(|x| (x.t + x.b) * 0.5).sum::<f32>() / g.len() as f32;
            let avg_h = g.iter().map(|x| (x.b - x.t).max(1.0)).sum::<f32>() / g.len() as f32;
            if (cy - avg_cy).abs() <= avg_h.max(ih) * 0.5 {
                hit = Some(gi);
                break;
            }
        }
        if let Some(gi) = hit {
            groups[gi].push(it);
        } else {
            groups.push(vec![it]);
        }
    }

    groups.sort_by(|ga, gb| {
        let ya = ga.iter().map(|x| x.t).sum::<f32>() / ga.len() as f32;
        let yb = gb.iter().map(|x| x.t).sum::<f32>() / gb.len() as f32;
        ya.partial_cmp(&yb).unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut json_items = Vec::with_capacity(groups.len());
    for mut g in groups {
        g.sort_by(|a, b| a.l.partial_cmp(&b.l).unwrap_or(std::cmp::Ordering::Equal));
        let mut text = String::new();
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, 0f32, 0f32);
        for (i, it) in g.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            text.push_str(&it.text);
            l = l.min(it.l);
            t = t.min(it.t);
            r = r.max(it.r);
            b = b.max(it.b);
        }
        if !text.trim().is_empty() {
            json_items.push(format!(
                r#"{{"t":{},"l":{},"y":{},"r":{},"b":{}}}"#,
                json::to_string(&text),
                l.floor() as i32,
                t.floor() as i32,
                r.ceil() as i32,
                b.ceil() as i32
            ));
        }
    }

    println!("[{}]", json_items.join(","));
}
