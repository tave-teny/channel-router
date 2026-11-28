//! Opens a Windows capture device in RAW mode.
//!
//! By default Windows applies voice processing (noise suppression and the like) to
//! capture devices, and a multi-channel interface can end up looking like a 2-channel
//! one. RAW mode skips that processing and delivers the channels the device really
//! sends. (iRig HD X: 2 channels by default, 3 channels in RAW.)

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use anyhow::{anyhow, bail, Context, Result};
use windows::core::{GUID, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AudioCategory_Other, AudioClientProperties, IAudioCaptureClient, IAudioClient2,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMOPTIONS_RAW,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// The format a device offers in RAW mode.
#[derive(Clone, Copy, Debug)]
pub struct RawFormat {
    pub channels: usize,
    pub sample_rate: u32,
}

struct Opened {
    client: IAudioClient2,
    format: *mut WAVEFORMATEX,
    info: RawFormat,
}

impl Drop for Opened {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.format as *const _)) };
    }
}

/// Puts the device into RAW mode and reads the resulting format. Does not start a
/// stream yet.
fn open(endpoint_id: &str) -> Result<Opened> {
    unsafe { open_inner(endpoint_id) }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn open_inner(endpoint_id: &str) -> Result<Opened> {
    // On an already initialized thread this returns a failure code, which is fine.
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device: IMMDevice = enumerator
        .GetDevice(&HSTRING::from(endpoint_id))
        .context("cannot find the input device")?;
    let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None)?;
    let props = AudioClientProperties {
        cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
        bIsOffload: false.into(),
        eCategory: AudioCategory_Other,
        Options: AUDCLNT_STREAMOPTIONS_RAW,
    };
    client
        .SetClientProperties(&props)
        .context("this device does not accept RAW mode")?;

    let format = client.GetMixFormat()?;
    let f = &*format;
    let is_float = match f.wFormatTag {
        WAVE_FORMAT_IEEE_FLOAT => true,
        WAVE_FORMAT_EXTENSIBLE => {
            let ext = &*(format as *const WAVEFORMATEXTENSIBLE);
            let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        }
        _ => false,
    };
    let info = RawFormat { channels: f.nChannels as usize, sample_rate: f.nSamplesPerSec };
    let opened = Opened { client, format, info };
    if !is_float || f.wBitsPerSample != 32 {
        bail!("the RAW mode format is not 32-bit float (tag {}, {} bits)", { f.wFormatTag }, { f.wBitsPerSample });
    }
    Ok(opened)
}

/// Looks up only the channel count and sample rate the device has in RAW mode.
pub fn raw_format(endpoint_id: &str) -> Result<RawFormat> {
    open(endpoint_id).map(|o| o.info)
}

/// A running RAW capture. Dropping it stops the thread.
pub struct RawCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for RawCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts RAW capture. `on_block` receives blocks of interleaved f32 samples and the
/// time, in ns on the system's performance counter, at which the first frame of the
/// block was captured. `on_error` is called once if the stream dies.
pub fn start(
    endpoint_id: &str,
    mut on_block: impl FnMut(&[f32], Option<i64>) + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<RawCapture> {
    let id = endpoint_id.to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

    let thread = std::thread::Builder::new().name("raw-capture".into()).spawn(move || unsafe {
        // COM objects are only used on the thread that created them, so even opening
        // the device happens here.
        let setup = (|| -> Result<(Opened, IAudioCaptureClient, HANDLE)> {
            let opened = open(&id)?;
            let event = CreateEventW(None, false, false, None)?;
            opened.client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                2_000_000, // 200 ms, in 100 ns units
                0,
                opened.format,
                None,
            )?;
            opened.client.SetEventHandle(event)?;
            let capture: IAudioCaptureClient = opened.client.GetService()?;
            opened.client.Start()?;
            Ok((opened, capture, event))
        })();
        let (opened, capture, event) = match setup {
            Ok(v) => {
                let _ = ready_tx.send(Ok(()));
                v
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };

        let channels = opened.info.channels;
        let mut silence: Vec<f32> = Vec::new();
        let result = (|| -> Result<()> {
            while !stop_thread.load(Ordering::Relaxed) {
                WaitForSingleObject(event, 200);
                while capture.GetNextPacketSize()? > 0 {
                    let mut data = std::ptr::null_mut::<u8>();
                    let (mut frames, mut flags) = (0u32, 0u32);
                    // The position comes in 100 ns units and marks the first frame.
                    let mut qpc_position = 0u64;
                    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc_position))?;
                    let capture_ns = (qpc_position != 0).then(|| qpc_position as i64 * 100);
                    let n = frames as usize * channels;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        silence.resize(n, 0.0);
                        on_block(&silence, capture_ns);
                    } else {
                        on_block(std::slice::from_raw_parts(data as *const f32, n), capture_ns);
                    }
                    capture.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        })();
        let _ = opened.client.Stop();
        let _ = CloseHandle(event);
        if let Err(e) = result {
            on_error(format!("{e:#}"));
        }
    })?;

    ready_rx
        .recv()
        .map_err(|_| anyhow!("the RAW capture thread ended before it started"))??;
    Ok(RawCapture { stop, thread: Some(thread) })
}
