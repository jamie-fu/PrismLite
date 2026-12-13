//! WASAPI 系统声回采 (Loopback) + 麦克风开关捕获管线
//! - 仅在录制开启且勾选音频时创建 COM 客户端，停止录制即立即释放

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};

pub struct WasapiCaptureGuard {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WasapiCaptureGuard {
    /// 启动 WASAPI 系统回采或麦克风捕获线程（静音/设备缺失时优雅降级不阻断录屏）
    pub fn start(loopback_system: bool) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag = stop_flag.clone();
        let handle = thread::spawn(move || {
            let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
            let _ = run_wasapi_loop(loopback_system, &flag);
            if com_ok {
                unsafe {
                    CoUninitialize();
                }
            }
        });
        Self {
            stop_flag,
            handle: Some(handle),
        }
    }
}

impl Drop for WasapiCaptureGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_wasapi_loop(loopback: bool, stop_flag: &AtomicBool) -> windows::core::Result<()> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let flow = if loopback { eRender } else { eCapture };
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix_fmt = client.GetMixFormat()?;
        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, mix_fmt, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        while !stop_flag.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(20));
            while let Ok(pkt_len) = capture.GetNextPacketSize() {
                if pkt_len == 0 {
                    break;
                }
                let mut data_ptr = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut buf_flags = 0u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut frames, &mut buf_flags, None, None)
                    .is_ok()
                {
                    let _ = capture.ReleaseBuffer(frames);
                } else {
                    break;
                }
            }
        }

        let _ = client.Stop();
        CoTaskMemFree(Some(mix_fmt as *const std::ffi::c_void));
        Ok(())
    }
}
