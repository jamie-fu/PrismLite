//! 全量功能模块导出（M2–M5 全部就绪）：
//! - clipboard:     最近 5 条剪切板（Ctrl+C / Ctrl+V 连按换条 + FNV-1a 去重 + 置顶保护 + 图片磁盘缓存）
//! - eyecare:       硬件防蓝光（SetDeviceGammaRamp LUT）+ 20-20-20 预告卡与毛玻璃全屏遮罩
//! - search:        仿 Everything 极速找文件（NTFS MFT / 常用目录 + mmap + Alt+Space 秒搜框）
//! - capture:       区域截图（F1）+ 窗口吸附 + 放大镜取色 + 矢量标注 + 滚动长截图 + 置顶贴图
//! - record:        零 FFmpeg 录屏（F2：Media Foundation H.264 MP4 + 内置 GIF + WASAPI + 波纹）
//! - ocr_translate: WinRT 离线 OCR + 纯 Rust 二维码解码 + WinHTTP 免 Key 原位译文（Alt+C）

pub mod capture;
pub mod clipboard;
pub mod eyecare;
pub mod ocr_translate;
pub mod record;
pub mod search;
