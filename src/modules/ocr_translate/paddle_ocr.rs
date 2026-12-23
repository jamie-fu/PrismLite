//! 可选高精度离线 OCR 插件客户端（调用独立的 `ocr/prism-ocr.exe` + `models/ppocr/`）
//! - 主程序 `PrismLite.exe` 零 ONNX/ML 依赖，始终保持 ~1 MB 极致体积
//! - 检测到插件时以 `CREATE_NO_WINDOW` 静默调用，识别完毕进程立即退出、零常驻内存
//! - 未安装插件或调用失败时，调用方自动平滑回退内置 WinRT 增强 OCR

use super::overlay::LineBox;
use super::winrt_ocr::OcrResult;
use crate::gfx::wic;
use miniserde::json::{self, Number, Value};
use std::env;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 自动探测已安装的高精度 OCR 插件 `(prism_ocr_exe, det_dir, rec_dir)`
pub fn find_helper_and_models() -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut roots: Vec<PathBuf> = Vec::with_capacity(4);
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.join("ocr"));
            roots.push(dir.to_path_buf());
        }
    }
    if let Ok(appdata) = env::var("APPDATA") {
        let base = PathBuf::from(appdata).join("SnowAirLite");
        roots.push(base.join("ocr"));
        roots.push(base);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    roots.push(manifest_dir.clone());

    let exe_candidates = [
        manifest_dir
            .join("ocr-helper")
            .join("target")
            .join("release")
            .join("prism-ocr.exe"),
        manifest_dir
            .join("ocr-helper")
            .join("target")
            .join("debug")
            .join("prism-ocr.exe"),
    ];

    for root in &roots {
        let exe_path = root.join("prism-ocr.exe");
        let model_base = if is_valid_model_pair(&root.join("models").join("ppocr")) {
            Some(root.join("models").join("ppocr"))
        } else if let Some(parent) = root.parent() {
            let p = parent.join("models").join("ppocr");
            if is_valid_model_pair(&p) {
                Some(p)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(mb) = model_base {
            if exe_path.is_file() {
                return Some((exe_path, mb.join("det"), mb.join("rec")));
            }
            for dev_exe in &exe_candidates {
                if dev_exe.is_file() {
                    return Some((dev_exe.clone(), mb.join("det"), mb.join("rec")));
                }
            }
        }
    }
    None
}

/// 当前是否已安装可选高精度离线 OCR 插件
#[allow(dead_code)]
pub fn is_installed() -> bool {
    find_helper_and_models().is_some()
}

fn is_valid_model_pair(base: &Path) -> bool {
    let det = base.join("det");
    let rec = base.join("rec");
    det.join("inference.onnx").is_file()
        && det.join("inference.yml").is_file()
        && rec.join("inference.onnx").is_file()
        && rec.join("inference.yml").is_file()
}

/// 通过独立子进程执行 PP-OCRv6 高精度离线识别
pub fn recognize_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<OcrResult, String> {
    if width == 0 || height == 0 || bgra.len() < (width * height * 4) as usize {
        return Ok(OcrResult {
            full_text: String::new(),
            lines: Vec::new(),
            boxes: Vec::new(),
        });
    }

    let (helper_exe, det_dir, rec_dir) =
        find_helper_and_models().ok_or_else(|| "未安装高精度 OCR 插件".to_string())?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_png = env::temp_dir().join(format!("prism_ocr_{}_{}.png", std::process::id(), stamp));
    wic::save_bgra_to_png(&tmp_png, width, height, bgra)
        .map_err(|e| format!("写入临时 OCR 图片失败：{e}"))?;

    let output = Command::new(&helper_exe)
        .arg(&tmp_png)
        .arg(&det_dir)
        .arg(&rec_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let _ = fs::remove_file(&tmp_png);

    let out = output.map_err(|e| format!("启动 prism-ocr.exe 失败：{e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("prism-ocr 执行失败：{stderr}"));
    }

    let stdout = String::from_utf8(out.stdout).map_err(|e| format!("OCR 输出非 UTF-8：{e}"))?;
    parse_helper_json(&stdout)
}

fn parse_helper_json(raw: &str) -> Result<OcrResult, String> {
    let val: Value = json::from_str(raw.trim()).map_err(|e| format!("解析 OCR JSON 失败：{e}"))?;
    let Value::Array(arr) = val else {
        return Err("OCR 输出格式异常（非数组）".to_string());
    };

    let mut lines = Vec::with_capacity(arr.len());
    let mut boxes = Vec::with_capacity(arr.len());

    for item in arr {
        let Value::Object(obj) = item else { continue };
        let Some(Value::String(text)) = obj.get("t") else { continue };
        if text.trim().is_empty() {
            continue;
        }
        let get_i32 = |k: &str| -> i32 {
            match obj.get(k) {
                Some(Value::Number(Number::I64(n))) => *n as i32,
                Some(Value::Number(Number::U64(n))) => *n as i32,
                Some(Value::Number(Number::F64(f))) => *f as i32,
                _ => 0,
            }
        };
        let (l, t, r, b) = (get_i32("l"), get_i32("y"), get_i32("r"), get_i32("b"));
        if r > l && b > t {
            boxes.push(LineBox {
                text: text.clone(),
                left: l,
                top: t,
                right: r,
                bottom: b,
            });
        }
        lines.push(text.clone());
    }

    let full_text = lines.join("\n");
    Ok(OcrResult {
        full_text,
        lines,
        boxes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_helper_json() {
        let sample = r#"[{"t":"function test() {","l":10,"y":12,"r":180,"b":28},{"t":"return 1","l":10,"y":34,"r":90,"b":50}]"#;
        let res = parse_helper_json(sample).unwrap();
        assert_eq!(res.lines.len(), 2);
        assert_eq!(res.boxes.len(), 2);
        assert_eq!(res.full_text, "function test() {\nreturn 1");
    }
}
