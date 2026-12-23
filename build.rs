//! 构建脚本：
//! 1. 用纯 Rust 4x4 超采样光栅化原创蓝白折纸棱镜 Logo（FeatherPrismLogo），生成多尺寸 ICO
//! 2. 生成 Win10/11 PerMonitorV2 DPI Awareness 应用清单（manifest）
//! 3. 自动探测 Windows SDK 的 rc.exe 将图标与清单编译为 .res 链接进最终可执行文件

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR 未设置"));

    // 1. 生成原创蓝白折纸棱镜 ICO（16 / 32 / 48 / 64 / 128）
    let ico_bytes = build_prism_ico(&[16, 32, 48, 64, 128]);
    let ico_path = out_dir.join("app_icon.ico");
    fs::write(&ico_path, &ico_bytes).expect("写入 app_icon.ico 失败");

    // 2. 生成 PerMonitorV2 + Win10/11 兼容性 Manifest
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.2.0.0" processorArchitecture="amd64" name="PrismLite" type="win32"/>
  <description>PrismLite (棱光) - Ultra-Lightweight Native Rust Utility Suite</description>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;
    let manifest_path = out_dir.join("snowair-lite.manifest");
    fs::write(&manifest_path, manifest_xml).expect("写入 manifest 失败");

    // 3. 编写 .rc（图标 + Manifest + 完整 VERSIONINFO 元数据），兼容 rc.exe (MSVC) 与 windres.exe (MinGW/GNU)
    let rc_content = format!(
        r#"1 ICON "{}"
1 24 "{}"

1 VERSIONINFO
FILEVERSION 0,2,0,0
PRODUCTVERSION 0,2,0,0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "jamie-fu (Open Source)\0"
            VALUE "FileDescription", "PrismLite - Ultra-Lightweight Native Rust Desktop Utility Suite\0"
            VALUE "FileVersion", "0.2.0.0\0"
            VALUE "InternalName", "PrismLite\0"
            VALUE "LegalCopyright", "Copyright (c) 2026 jamie-fu (MIT License)\0"
            VALUE "OriginalFilename", "PrismLite.exe\0"
            VALUE "ProductName", "PrismLite\0"
            VALUE "ProductVersion", "0.2.0.0\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        escape_rc_path(&ico_path),
        escape_rc_path(&manifest_path),
    );
    let rc_path = out_dir.join("app.rc");
    fs::write(&rc_path, rc_content).expect("写入 app.rc 失败");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        let obj_path = out_dir.join("app_res.o");
        if let Some(windres) = find_windres() {
            let mut cmd = Command::new(&windres);
            cmd.arg("--use-temp-file")
                .arg("-i")
                .arg(&rc_path)
                .arg("-O")
                .arg("coff")
                .arg("-o")
                .arg(&obj_path);
            // 确保 windres 使用自身目录的 cpp/gcc 预处理器，避免被 rustup self-contained gcc 干扰
            if let Some(bin_dir) = windres.parent() {
                let path_old = env::var("PATH").unwrap_or_default();
                cmd.env("PATH", format!("{};{}", bin_dir.display(), path_old));
            }
            let status = cmd.status();
            if matches!(status, Ok(s) if s.success()) && obj_path.is_file() {
                println!("cargo:rustc-link-arg={}", obj_path.display());
                return;
            } else {
                println!("cargo:warning=windres 编译图标资源失败: {:?}", status);
            }
        }
    }

    let res_path = out_dir.join("app.res");
    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status();
        if matches!(status, Ok(s) if s.success()) {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
    }
}

fn find_windres() -> Option<PathBuf> {
    if let Some(p) = find_in_path("windres.exe") {
        return Some(p);
    }
    if let Ok(local_app) = env::var("LOCALAPPDATA") {
        let pkg_dir = PathBuf::from(local_app).join("Microsoft\\WinGet\\Packages");
        if let Ok(entries) = fs::read_dir(pkg_dir) {
            for e in entries.flatten() {
                let cand = e.path().join("mingw64\\bin\\windres.exe");
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path_var = env::var("PATH").ok()?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn escape_rc_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

/// 在 PATH 及标准 Windows Kits 10 目录中寻找最新版本的 x64 rc.exe
fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let kits_bin = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if !kits_bin.is_dir() {
        return None;
    }

    let mut versions: Vec<PathBuf> = fs::read_dir(&kits_bin)
        .ok()?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    for ver_dir in versions {
        let x64_rc = ver_dir.join("x64").join("rc.exe");
        if x64_rc.is_file() {
            return Some(x64_rc);
        }
    }

    let root_x64 = kits_bin.join("x64").join("rc.exe");
    if root_x64.is_file() {
        return Some(root_x64);
    }
    None
}

/// 判断点是否在凸/简单多边形内部（射线法）
fn point_in_polygon(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersects =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// 用 4x4 超采样光栅化原创透明底折纸棱镜 Logo（viewBox 0..28）
/// - 纯透明背景悬浮双翼折纸，无白色底托，适配浅/深色桌面与任务栏
/// - 主翼填充深海钴蓝 #2563EB，次翼填充天青亮蓝 #38BDF8
fn rasterize_prism_bgra(size: u32) -> Vec<u8> {
    // 将双翼适度放大铺满画布 (2.5..25.5)，无白底时视觉饱满清晰
    let blade1: &[(f32, f32)] = &[(2.5, 20.5), (14.5, 2.2), (19.5, 11.2), (8.2, 25.5)];
    let blade2: &[(f32, f32)] = &[(11.8, 25.5), (25.5, 8.2), (25.5, 18.2), (17.0, 25.5)];

    let mut out = vec![0u8; (size * size * 4) as usize];
    let sub = 4u32;
    let total_samples = (sub * sub) as f32;

    for y in 0..size {
        for x in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..sub {
                for sx in 0..sub {
                    let fx = (x as f32 + (sx as f32 + 0.5) / sub as f32) * (28.0 / size as f32);
                    let fy = (y as f32 + (sy as f32 + 0.5) / sub as f32) * (28.0 / size as f32);

                    let mut sr = 0.0f32;
                    let mut sg = 0.0f32;
                    let mut sb = 0.0f32;
                    let mut sa = 0.0f32;

                    // 先画主叶片 #2563EB (37, 99, 235)
                    if point_in_polygon(fx, fy, blade1) {
                        sr = 37.0;
                        sg = 99.0;
                        sb = 235.0;
                        sa = 1.0;
                    }
                    // 再画次叶片 #38BDF8 (56, 189, 248)
                    if point_in_polygon(fx, fy, blade2) {
                        sr = 56.0;
                        sg = 189.0;
                        sb = 248.0;
                        sa = 1.0;
                    }

                    acc_r += sr * sa;
                    acc_g += sg * sa;
                    acc_b += sb * sa;
                    acc_a += sa;
                }
            }

            let alpha = acc_a / total_samples;
            let idx = ((y * size + x) * 4) as usize;
            if alpha > 0.001 {
                let r = (acc_r / acc_a).clamp(0.0, 255.0) as u8;
                let g = (acc_g / acc_a).clamp(0.0, 255.0) as u8;
                let b = (acc_b / acc_a).clamp(0.0, 255.0) as u8;
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                out[idx] = b;
                out[idx + 1] = g;
                out[idx + 2] = r;
                out[idx + 3] = a;
            }
        }
    }
    out
}

/// 将指定尺寸集合打包为标准 Windows .ico（32-bit DIB 格式，零外部依赖）
fn build_prism_ico(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());
    for &sz in sizes {
        images.push((sz, build_ico_dib_entry(sz)));
    }

    let count = images.len() as u16;
    let mut ico = Vec::new();
    // ICONDIR header (6 bytes)
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type = 1 (ICO)
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (images.len() as u32) * 16;
    for (sz, data) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        ico.push(dim); // width
        ico.push(dim); // height
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bit count
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        ico.extend_from_slice(&data);
    }
    ico
}

fn build_ico_dib_entry(size: u32) -> Vec<u8> {
    let pixels = rasterize_prism_bgra(size);
    let and_stride = ((size + 31) / 32) * 4;
    let and_size = and_stride * size;
    let xor_size = size * size * 4;

    let mut dib = Vec::with_capacity(40 + (xor_size + and_size) as usize);
    // BITMAPINFOHEADER (40 bytes)
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&(xor_size + and_size).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // XOR mask: bottom-up BGRA
    for y in (0..size).rev() {
        let row_start = (y * size * 4) as usize;
        let row_end = row_start + (size * 4) as usize;
        dib.extend_from_slice(&pixels[row_start..row_end]);
    }

    // AND mask: bottom-up 1bpp (alpha == 0 时置 1 表示透明)
    for y in (0..size).rev() {
        let mut row = vec![0u8; and_stride as usize];
        for x in 0..size {
            let a = pixels[((y * size + x) * 4 + 3) as usize];
            if a == 0 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        dib.extend_from_slice(&row);
    }

    dib
}
