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
    AudioCategory_Other, AudioClientProperties, IAudioCaptureClient, IAudioClient2, IAudioClient3,
    IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMOPTIONS_RAW,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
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

/// The block sizes, in frames, an output device accepts in shared mode. Windows calls
/// a block a period. Most devices offer only one size; some, such as VB-CABLE, accept
/// a range, and a smaller block means less delay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderPeriods {
    pub default: u32,
    pub min: u32,
    pub max: u32,
    /// Sizes between `min` and `max` go in steps of this many frames.
    pub step: u32,
    pub channels: usize,
    pub sample_rate: u32,
}

impl RenderPeriods {
    /// The size the device will actually use for a wanted one: within the range, on
    /// a step, never above what was asked unless that is below the minimum.
    pub fn fit(&self, wanted: u32) -> u32 {
        let wanted = wanted.clamp(self.min, self.max);
        if self.step == 0 {
            return wanted;
        }
        self.min + (wanted - self.min) / self.step * self.step
    }
}

struct OpenedRender {
    client: IAudioClient3,
    format: *mut WAVEFORMATEX,
    periods: RenderPeriods,
}

impl Drop for OpenedRender {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.format as *const _)) };
    }
}

fn open_render(endpoint_id: &str) -> Result<OpenedRender> {
    unsafe { open_render_inner(endpoint_id) }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn open_render_inner(endpoint_id: &str) -> Result<OpenedRender> {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device: IMMDevice = enumerator
        .GetDevice(&HSTRING::from(endpoint_id))
        .context("cannot find the output device")?;
    let client: IAudioClient3 = device.Activate(CLSCTX_ALL, None)?;
    let format = client.GetMixFormat()?;
    let f = &*format;
    let is_float = match f.wFormatTag {
        WAVE_FORMAT_IEEE_FLOAT => true,
        WAVE_FORMAT_EXTENSIBLE => {
            let ext = &*(format as *const WAVEFORMATEXTENSIBLE);
            std::ptr::addr_of!(ext.SubFormat).read_unaligned() == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        }
        _ => false,
    };
    let (mut default, mut step, mut min, mut max) = (0u32, 0u32, 0u32, 0u32);
    let asked = client.GetSharedModeEnginePeriod(format, &mut default, &mut step, &mut min, &mut max);
    let periods = RenderPeriods { default, min, max, step, channels: f.nChannels as usize, sample_rate: f.nSamplesPerSec };
    let opened = OpenedRender { client, format, periods };
    asked.context("the output device does not report its block sizes")?;
    if !is_float || f.wBitsPerSample != 32 {
        bail!("the output format is not 32-bit float (tag {}, {} bits)", { f.wFormatTag }, { f.wBitsPerSample });
    }
    Ok(opened)
}

/// Looks up the block sizes an output device accepts, without starting anything.
pub fn render_periods(endpoint_id: &str) -> Result<RenderPeriods> {
    open_render(endpoint_id).map(|o| o.periods)
}

/// A running output. Dropping it stops the thread.
pub struct RawRender {
    /// The block size, in frames, the device was opened with.
    pub period_frames: u32,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for RawRender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The time now on the system's performance counter, in ns: the same clock capture
/// timestamps use.
fn counter_ns(frequency: i64) -> i64 {
    let mut ticks = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
    }
    (ticks as i128 * 1_000_000_000 / frequency.max(1) as i128) as i64
}

/// Starts output with the block size closest to `wanted_frames` that the device
/// accepts. `on_block` fills each block of interleaved f32 samples and is told when,
/// on the performance counter in ns, its first frame will play. `on_error` is called
/// once if the stream dies.
pub fn start_render(
    endpoint_id: &str,
    wanted_frames: Option<u32>,
    mut on_block: impl FnMut(&mut [f32], Option<i64>) + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<RawRender> {
    let id = endpoint_id.to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32>>();

    let thread = std::thread::Builder::new().name("raw-render".into()).spawn(move || unsafe {
        let setup = (|| -> Result<(OpenedRender, IAudioRenderClient, HANDLE, u32, u32)> {
            let opened = open_render(&id)?;
            let period = opened.periods.fit(wanted_frames.unwrap_or(opened.periods.default));
            let event = CreateEventW(None, false, false, None)?;
            opened
                .client
                .InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, period, opened.format, None)?;
            opened.client.SetEventHandle(event)?;
            let buffer = opened.client.GetBufferSize()?;
            let render: IAudioRenderClient = opened.client.GetService()?;
            opened.client.Start()?;
            Ok((opened, render, event, period, buffer))
        })();
        let (opened, render, event, period, buffer) = match setup {
            Ok(v) => {
                let _ = ready_tx.send(Ok(v.3));
                v
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };

        let channels = opened.periods.channels;
        let rate = opened.periods.sample_rate as i64;
        let mut frequency = 0i64;
        let _ = QueryPerformanceFrequency(&mut frequency);
        let result = (|| -> Result<()> {
            while !stop_thread.load(Ordering::Relaxed) {
                WaitForSingleObject(event, 200);
                // Hand over one block at a time and keep at most two waiting. Filling
                // the whole device buffer would turn all of it into delay.
                loop {
                    let waiting = opened.client.GetCurrentPadding()?;
                    if waiting >= 2 * period || buffer - waiting < period {
                        break;
                    }
                    let data = render.GetBuffer(period)?;
                    let block = std::slice::from_raw_parts_mut(data as *mut f32, period as usize * channels);
                    let plays_at = counter_ns(frequency) + waiting as i64 * 1_000_000_000 / rate;
                    on_block(block, Some(plays_at));
                    render.ReleaseBuffer(period, 0)?;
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

    let period_frames = ready_rx
        .recv()
        .map_err(|_| anyhow!("the output thread ended before it started"))??;
    Ok(RawRender { period_frames, stop, thread: Some(thread) })
}

#[cfg(test)]
mod tests {
    use super::RenderPeriods;

    fn periods(min: u32, max: u32, step: u32) -> RenderPeriods {
        RenderPeriods { default: max, min, max, step, channels: 2, sample_rate: 48_000 }
    }

    #[test]
    fn a_wanted_block_size_is_fitted_to_what_the_device_accepts() {
        // VB-CABLE: anything from 128 to 480.
        let cable = periods(128, 480, 1);
        assert_eq!(cable.fit(256), 256);
        assert_eq!(cable.fit(64), 128);
        assert_eq!(cable.fit(1024), 480);
        // A device with one size only.
        assert_eq!(periods(480, 480, 480).fit(128), 480);
        // Sizes in steps of 32 from 160.
        assert_eq!(periods(160, 480, 32).fit(200), 192);
    }
}