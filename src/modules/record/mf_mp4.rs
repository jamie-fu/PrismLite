//! Windows 原生 Media Foundation H.264 硬编 MP4 写入器（零 FFmpeg 依赖）
//! - 使用 IMFSinkWriter 硬件/系统 H.264 编码器，录制结束自动 Finalize 并 MFShutdown 释放全部内存

use std::fs;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::{
    IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_VERSION,
    IMFAttributes, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL,
    MFMediaType_Video, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFVideoFormat_H264,
    MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
};
use windows::core::PCWSTR;

pub struct Mp4SinkWriter {
    writer: IMFSinkWriter,
    stream_index: u32,
    width: u32,
    height: u32,
    frame_duration_hns: i64, // 100ns 单位
    frame_count: i64,
    mf_started: bool,
    /// 是否启用了 GPU 硬件编码器
    #[allow(dead_code)]
    pub hardware: bool,
}

impl Mp4SinkWriter {
    pub fn create(path: &Path, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let w = (width & !1).max(16);
        let h = (height & !1).max(16);
        let fps = fps.clamp(10, 60);

        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .map_err(|e| format!("MFStartup 失败: {e}"))?;

            // 码率随分辨率与帧率自适应（约 0.09 bit/像素），限制在 2–20 Mbps
            let bitrate = ((w as u64 * h as u64 * fps as u64) * 9 / 100).clamp(2_000_000, 20_000_000) as u32;

            let build = |hw: bool| -> windows::core::Result<(IMFSinkWriter, u32)> {
                let mut attrs: Option<IMFAttributes> = None;
                if hw {
                    MFCreateAttributes(&mut attrs, 2)?;
                    if let Some(a) = &attrs {
                        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
                    }
                }
                let writer =
                    MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None, attrs.as_ref())?;

                // 输出流：H.264
                let out_type = MFCreateMediaType()?;
                out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
                out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
                out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                out_type.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | (h as u64))?;
                out_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
                out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
                let stream_index = writer.AddStream(&out_type)?;

                // 输入流：32bpp RGB32 (Top-Down BGRA)
                let in_type = MFCreateMediaType()?;
                in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                in_type.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | (h as u64))?;
                in_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
                in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
                in_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
                writer.SetInputMediaType(stream_index, &in_type, None)?;

                writer.BeginWriting()?;
                Ok((writer, stream_index))
            };

            // 优先 GPU 硬编；失败则自动回退系统软编，避免部分机器绿屏/花屏/无法录制
            let (res, used_hw) = match build(true) {
                Ok(v) => (Ok(v), true),
                Err(_) => {
                    let _ = fs::remove_file(path);
                    (build(false), false)
                }
            };

            match res {
                Ok((writer, stream_index)) => Ok(Self {
                    hardware: used_hw,
                    writer,
                    stream_index,
                    width: w,
                    height: h,
                    frame_duration_hns: 10_000_000i64 / fps as i64,
                    frame_count: 0,
                    mf_started: true,
                }),
                Err(e) => {
                    let _ = MFShutdown();
                    Err(format!("初始化 Media Foundation H.264 写入器失败: {e}"))
                }
            }
        }
    }

    /// 写入一帧 Top-Down BGRA（直接按正序 Top-Down 拷贝进 IMFMediaBuffer，与正步幅一致）
    pub fn write_bgra_frame(&mut self, src_w: u32, src_h: u32, bgra: &[u8]) -> Result<(), String> {
        let w = self.width as usize;
        let h = self.height as usize;
        let row_bytes = w * 4;
        let buf_len = (row_bytes * h) as u32;
        let src_stride = (src_w as usize) * 4;
        let _ = src_h;

        unsafe {
            let media_buf = MFCreateMemoryBuffer(buf_len).map_err(|e| e.to_string())?;
            let mut dst_ptr = std::ptr::null_mut();
            media_buf
                .Lock(&mut dst_ptr, None, None)
                .map_err(|e| e.to_string())?;

            for y in 0..h {
                let s_off = y * src_stride;
                let d_off = y * row_bytes;
                if s_off + row_bytes <= bgra.len() {
                    std::ptr::copy_nonoverlapping(
                        bgra.as_ptr().add(s_off),
                        dst_ptr.add(d_off),
                        row_bytes,
                    );
                }
            }

            let _ = media_buf.Unlock();
            let _ = media_buf.SetCurrentLength(buf_len);

            let sample = MFCreateSample().map_err(|e| e.to_string())?;
            sample.AddBuffer(&media_buf).map_err(|e| e.to_string())?;
            sample
                .SetSampleTime(self.frame_count * self.frame_duration_hns)
                .map_err(|e| e.to_string())?;
            sample
                .SetSampleDuration(self.frame_duration_hns)
                .map_err(|e| e.to_string())?;

            self.writer
                .WriteSample(self.stream_index, &sample)
                .map_err(|e| format!("写入视频帧失败: {e}"))?;
            self.frame_count += 1;
            Ok(())
        }
    }

    pub fn finalize(mut self) -> Result<(), String> {
        let res = unsafe { self.writer.Finalize() }.map_err(|e| format!("封装 MP4 失败: {e}"));
        if self.mf_started {
            self.mf_started = false;
            unsafe {
                let _ = MFShutdown();
            }
        }
        res
    }
}

impl Drop for Mp4SinkWriter {
    fn drop(&mut self) {
        if self.mf_started {
            self.mf_started = false;
            unsafe {
                let _ = self.writer.Finalize();
                let _ = MFShutdown();
            }
        }
    }
}
