//! M5：高精度离线 PP-OCRv6（pure-onnx-ocr）+ WinRT 兜底 OCR / 二维码 / 免 Key 译文 / 任意框输入即译

pub mod input_replace;
pub mod overlay;
pub mod paddle_ocr;
pub mod popup;
pub mod qr;
pub mod translator;
pub mod winrt_ocr;
