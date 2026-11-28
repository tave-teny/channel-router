//! The routing engine shared by the command-line tool and the GUI.
//!
//! It opens one input device and one output device, takes the chosen input channels
//! and writes them to channels 1 and 2 of the output.

use std::any::Any;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, StreamConfig};

/// What the engine knows about a device before opening it.
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub index: usize,
    pub name: String,
    /// Channel count the router will see. On Windows this is the RAW mode count for
    /// inputs, which can be higher than what other apps see.
    pub channels: usize,
    pub sample_rate: u32,
    /// Channel count in the default (non-RAW) mode.
    pub default_channels: usize,
    /// True when the input is opened in RAW mode.
    pub raw: bool,
    /// Set when the device cannot be opened.
    pub error: Option<String>,
}

pub fn device_name(d: &Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "(unnamed)".into())
}

pub fn input_devices() -> Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    Ok(host
        .input_devices()?
        .enumerate()
        .map(|(index, d)| {
            let name = device_name(&d);
            match d.default_input_config() {
                Ok(c) => {
                    let default_channels = c.channels() as usize;
                    match raw_endpoint(&d, false) {
                        Some((_, (channels, sample_rate))) => DeviceInfo {
                            index, name, channels, sample_rate, default_channels, raw: true, error: None,
                        },
                        None => DeviceInfo {
                            index, name, channels: default_channels, sample_rate: c.sample_rate(),
                            default_channels, raw: false, error: None,
                        },
                    }
                }
                Err(e) => DeviceInfo {
                    index, name, channels: 0, sample_rate: 0, default_channels: 0, raw: false,
                    error: Some(e.to_string()),
                },
            }
        })
        .collect())
}

pub fn output_devices() -> Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    Ok(host
        .output_devices()?
        .enumerate()
        .map(|(index, d)| {
            let name = device_name(&d);
            match d.default_output_config() {
                Ok(c) => DeviceInfo {
                    index, name, channels: c.channels() as usize, sample_rate: c.sample_rate(),
                    default_channels: c.channels() as usize, raw: false, error: None,
                },
                Err(e) => DeviceInfo {
                    index, name, channels: 0, sample_rate: 0, default_channels: 0, raw: false,
                    error: Some(e.to_string()),
                },
            }
        })
        .collect())
}

/// True when the name looks like the playback side of a known virtual cable.
pub fn is_virtual_cable(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("cable input") || n.contains("blackhole") || n.contains("vb-cable")
}

/// Picks a device by index or by part of its name. If several names match, reports
/// them instead of choosing one. An exact name match always wins.
pub fn pick(devices: Vec<Device>, key: &str, kind: &str) -> Result<Device> {
    if let Ok(i) = key.parse::<usize>() {
        return devices
            .into_iter()
            .nth(i)
            .ok_or_else(|| anyhow!("there is no {kind} device with index {i}"));
    }
    if let Some(pos) = devices.iter().position(|d| device_name(d) == key) {
        return Ok(devices.into_iter().nth(pos).unwrap());
    }
    let needle = key.to_lowercase();
    let mut hits: Vec<Device> = devices
        .into_iter()
        .filter(|d| device_name(d).to_lowercase().contains(&needle))
        .collect();
    match hits.len() {
        0 => bail!("no {kind} device has \"{key}\" in its name"),
        1 => Ok(hits.remove(0)),
        _ => {
            let names: Vec<String> = hits.iter().map(device_name).collect();
            bail!("several {kind} devices match \"{key}\": {}. Use an index instead.", names.join(", "))
        }
    }
}

/// Turns a spec such as "3" or "1+2" into zero-based channel indexes.
pub fn parse_channels(spec: &str, available: usize) -> Result<Vec<usize>> {
    let mut out = Vec::new();
    for part in spec.split('+') {
        let n: usize = part
            .trim()
            .parse()
            .with_context(|| format!("cannot read channel spec \"{spec}\"; use e.g. 3 or 1+2"))?;
        if n == 0 || n > available {
            bail!("there is no channel {n}; this input device has {available} channel(s)");
        }
        out.push(n - 1);
    }
    if out.is_empty() {
        bail!("the channel spec is empty");
    }
    Ok(out)
}

pub fn to_db(v: f32) -> f32 {
    if v <= 0.0 { -120.0 } else { (20.0 * v.log10()).max(-120.0) }
}

/// Counters and meters shared with the audio callbacks, which only touch atomics.
pub struct Stats {
    in_peak: Vec<AtomicU32>,
    out_peak: [AtomicU32; 2],
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub stream_errors: AtomicU64,
}

impl Stats {
    fn new(in_channels: usize) -> Self {
        Stats {
            in_peak: (0..in_channels).map(|_| AtomicU32::new(0)).collect(),
            out_peak: [AtomicU32::new(0), AtomicU32::new(0)],
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            stream_errors: AtomicU64::new(0),
        }
    }

    fn note(slot: &AtomicU32, v: f32) {
        let a = v.abs();
        if a > f32::from_bits(slot.load(Ordering::Relaxed)) {
            slot.store(a.to_bits(), Ordering::Relaxed);
        }
    }

    /// Peak of an input channel since the last call, as linear amplitude.
    pub fn take_in_peak(&self, ch: usize) -> f32 {
        self.in_peak.get(ch).map_or(0.0, |s| f32::from_bits(s.swap(0, Ordering::Relaxed)))
    }

    /// Peak of an output channel (0 or 1) since the last call, as linear amplitude.
    pub fn take_out_peak(&self, ch: usize) -> f32 {
        f32::from_bits(self.out_peak[ch].swap(0, Ordering::Relaxed))
    }

    pub fn in_channels(&self) -> usize {
        self.in_peak.len()
    }
}

/// What to route where.
#[derive(Clone, Debug)]
pub struct RouteConfig {
    /// Input device: index, exact name or part of the name.
    pub input: String,
    /// Output device (the virtual cable): index, exact name or part of the name.
    pub output: String,
    /// Zero-based input channels mixed into output Ch1 and Ch2. Either may be empty,
    /// which leaves that output channel silent.
    pub sources: [Vec<usize>; 2],
    /// Add joined channels instead of averaging them.
    pub sum: bool,
    /// Length of the buffer kept between input and output, in ms.
    pub buffer_ms: f32,
    /// Do not use RAW mode on Windows.
    pub no_raw: bool,
}

/// Facts about a running route, for display.
#[derive(Clone, Debug)]
pub struct RouteInfo {
    pub input_name: String,
    pub output_name: String,
    pub in_channels: usize,
    pub out_channels: usize,
    pub sample_rate: u32,
    pub raw: bool,
}

/// A running route. Dropping it stops both streams.
pub struct Router {
    pub info: RouteInfo,
    pub stats: Arc<Stats>,
    _input: Box<dyn Any>,
    _output: cpal::Stream,
}

struct Mix {
    in_channels: usize,
    src: [Vec<usize>; 2],
    gain: [f32; 2],
}

/// Channel count and sample rate the router would see on this input, without
/// starting anything. Used to validate a mapping before `start`.
pub fn input_format(input: &str, no_raw: bool) -> Result<(usize, u32, bool)> {
    let host = cpal::default_host();
    let dev = pick(host.input_devices()?.collect(), input, "input")?;
    let cfg = dev.default_input_config().context("cannot open the input device")?;
    Ok(match raw_endpoint(&dev, no_raw) {
        Some((_, (ch, rate))) => (ch, rate, true),
        None => (cfg.channels() as usize, cfg.sample_rate(), false),
    })
}

pub fn start(cfg: &RouteConfig) -> Result<Router> {
    let host = cpal::default_host();
    let in_dev = pick(host.input_devices()?.collect(), &cfg.input, "input")?;
    let out_dev = pick(host.output_devices()?.collect(), &cfg.output, "output")?;

    let in_cfg = in_dev.default_input_config().context("cannot open the input device")?;
    let out_cfg = out_dev.default_output_config().context("cannot open the output device")?;
    let out_channels = out_cfg.channels() as usize;

    // Windows opens the input in RAW mode by default. Its channel count and sample rate
    // can differ from the default mode.
    let raw_id = raw_endpoint(&in_dev, cfg.no_raw);
    let (in_channels, rate) = match &raw_id {
        Some((_, fmt)) => *fmt,
        None => (in_cfg.channels() as usize, in_cfg.sample_rate()),
    };

    if out_cfg.sample_rate() != rate {
        bail!(
            "sample rates differ: input {} Hz, output {} Hz. Set both devices to the same rate in the OS sound settings.",
            rate,
            out_cfg.sample_rate()
        );
    }
    for src in &cfg.sources {
        if let Some(&c) = src.iter().find(|&&c| c >= in_channels) {
            bail!("there is no channel {}; this input device has {in_channels} channel(s)", c + 1);
        }
    }

    let gain = cfg.sources.clone().map(|s| if cfg.sum || s.is_empty() { 1.0 } else { 1.0 / s.len() as f32 });
    let mix = Mix { in_channels, src: cfg.sources.clone(), gain };

    // The ring buffer holds interleaved 2-channel f32, up to four times the target fill.
    let target_frames = ((cfg.buffer_ms / 1000.0) * rate as f32).max(64.0) as usize;
    let (producer, consumer) = rtrb::RingBuffer::<f32>::new(target_frames * 2 * 4);
    let stats = Arc::new(Stats::new(in_channels));

    let in_stream_cfg: StreamConfig = in_cfg.clone().into();
    let out_stream_cfg: StreamConfig = out_cfg.clone().into();

    macro_rules! by_format {
        ($fmt:expr, $f:ident, $($arg:expr),*) => {
            match $fmt {
                SampleFormat::I8 => $f::<i8>($($arg),*),
                SampleFormat::I16 => $f::<i16>($($arg),*),
                SampleFormat::I24 => $f::<cpal::I24>($($arg),*),
                SampleFormat::I32 => $f::<i32>($($arg),*),
                SampleFormat::U8 => $f::<u8>($($arg),*),
                SampleFormat::U16 => $f::<u16>($($arg),*),
                SampleFormat::F32 => $f::<f32>($($arg),*),
                SampleFormat::F64 => $f::<f64>($($arg),*),
                other => bail!("unsupported sample format: {other}"),
            }
        };
    }

    // There are two kinds of input stream, so keep whichever one in a box that only
    // has to stay alive.
    let raw = raw_id.is_some();
    let input: Box<dyn Any> = match raw_id {
        Some((id, _)) => start_raw_input(&id, mix, producer, stats.clone())?,
        None => {
            let s = by_format!(in_cfg.sample_format(), build_input, &in_dev, in_stream_cfg, mix, producer, stats.clone())?;
            s.play()?;
            Box::new(s)
        }
    };
    let output = by_format!(
        out_cfg.sample_format(), build_output, &out_dev, out_stream_cfg, out_channels, target_frames, consumer, stats.clone()
    )?;
    output.play()?;

    Ok(Router {
        info: RouteInfo {
            input_name: device_name(&in_dev),
            output_name: device_name(&out_dev),
            in_channels,
            out_channels,
            sample_rate: rate,
            raw,
        },
        stats,
        _input: input,
        _output: output,
    })
}

/// If the device can be opened in RAW mode, returns its endpoint ID and
/// (channel count, sample rate).
#[cfg(windows)]
pub fn raw_endpoint(dev: &Device, no_raw: bool) -> Option<(String, (usize, u32))> {
    if no_raw {
        return None;
    }
    let id = dev.id().ok()?.id().to_string();
    let f = crate::wasapi_raw::raw_format(&id).ok()?;
    Some((id, (f.channels, f.sample_rate)))
}

#[cfg(not(windows))]
pub fn raw_endpoint(_dev: &Device, _no_raw: bool) -> Option<(String, (usize, u32))> {
    None
}

fn start_raw_input(
    id: &str,
    mix: Mix,
    mut producer: rtrb::Producer<f32>,
    stats: Arc<Stats>,
) -> Result<Box<dyn Any>> {
    let err_stats = stats.clone();
    raw_blocks(
        id,
        move |data: &[f32]| route_block(data, &mix, &mut producer, &stats),
        move |e| {
            err_stats.stream_errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("input stream error: {e}");
        },
    )
}

/// Starts RAW capture and returns it in a box that only has to stay alive.
#[cfg(windows)]
pub fn raw_blocks(
    id: &str,
    on_block: impl FnMut(&[f32]) + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn Any>> {
    Ok(Box::new(crate::wasapi_raw::start(id, on_block, on_error)?))
}

#[cfg(not(windows))]
pub fn raw_blocks(
    _id: &str,
    _on_block: impl FnMut(&[f32]) + Send + 'static,
    _on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn Any>> {
    bail!("RAW mode is only used on Windows")
}

/// Takes the chosen channels out of an input block, mixes them down to two channels
/// and pushes them into the ring buffer.
fn route_block<T>(data: &[T], mix: &Mix, producer: &mut rtrb::Producer<f32>, stats: &Stats)
where
    T: Copy,
    f32: FromSample<T>,
{
    for frame in data.chunks_exact(mix.in_channels) {
        for (c, &s) in frame.iter().enumerate() {
            Stats::note(&stats.in_peak[c], f32::from_sample_(s));
        }
        // Push only when a whole frame (two samples) fits, so left and right never
        // get out of step.
        if producer.slots() < 2 {
            stats.overruns.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        for ch in 0..2 {
            let mut v = 0.0f32;
            for &c in &mix.src[ch] {
                v += f32::from_sample_(frame[c]);
            }
            v *= mix.gain[ch];
            Stats::note(&stats.out_peak[ch], v);
            let _ = producer.push(v);
        }
    }
}

fn build_input<T>(
    dev: &Device,
    cfg: StreamConfig,
    mix: Mix,
    mut producer: rtrb::Producer<f32>,
    stats: Arc<Stats>,
) -> Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let err_stats = stats.clone();
    let stream = dev.build_input_stream(
        cfg,
        move |data: &[T], _: &cpal::InputCallbackInfo| route_block(data, &mix, &mut producer, &stats),
        move |e| {
            err_stats.stream_errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("input stream error: {e}");
        },
        None,
    )?;
    Ok(stream)
}

fn build_output<T>(
    dev: &Device,
    cfg: StreamConfig,
    out_channels: usize,
    target_frames: usize,
    mut consumer: rtrb::Consumer<f32>,
    stats: Arc<Stats>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let err_stats = stats.clone();
    // Output silence until the buffer reaches the target fill. Refill after it runs dry.
    let mut priming = true;
    let stream = dev.build_output_stream(
        cfg,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            if priming && consumer.slots() >= target_frames * 2 {
                priming = false;
            }
            // If the output clock runs slow and the buffer piles up, drop the oldest
            // frames so latency does not grow.
            if !priming && consumer.slots() > target_frames * 2 * 3 {
                while consumer.slots() > target_frames * 2 {
                    let _ = consumer.pop();
                    let _ = consumer.pop();
                }
                stats.overruns.fetch_add(1, Ordering::Relaxed);
            }
            for frame in data.chunks_exact_mut(out_channels) {
                let (l, r) = if priming || consumer.slots() < 2 {
                    if !priming {
                        priming = true;
                        stats.underruns.fetch_add(1, Ordering::Relaxed);
                    }
                    (0.0, 0.0)
                } else {
                    (consumer.pop().unwrap_or(0.0), consumer.pop().unwrap_or(0.0))
                };
                for (i, s) in frame.iter_mut().enumerate() {
                    *s = T::from_sample_(match i {
                        0 => l,
                        // With a 1-channel output, Ch2 is discarded.
                        1 => r,
                        _ => 0.0,
                    });
                }
            }
        },
        move |e| {
            err_stats.stream_errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("output stream error: {e}");
        },
        None,
    )?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::{is_virtual_cable, parse_channels};

    #[test]
    fn parses_single_and_summed_channels() {
        assert_eq!(parse_channels("3", 4).unwrap(), vec![2]);
        assert_eq!(parse_channels("1+2", 4).unwrap(), vec![0, 1]);
        assert_eq!(parse_channels(" 1 + 4 ", 4).unwrap(), vec![0, 3]);
    }

    #[test]
    fn rejects_channels_the_device_does_not_have() {
        assert!(parse_channels("3", 2).is_err());
        assert!(parse_channels("0", 2).is_err());
        assert!(parse_channels("a", 2).is_err());
        assert!(parse_channels("", 2).is_err());
    }

    #[test]
    fn recognises_virtual_cable_playback_devices() {
        assert!(is_virtual_cable("CABLE Input(VB-Audio Virtual Cable)"));
        assert!(is_virtual_cable("BlackHole 2ch"));
        assert!(!is_virtual_cable("CABLE Output(VB-Audio Virtual Cable)"));
        assert!(!is_virtual_cable("Speakers (Realtek(R) Audio)"));
    }
}
