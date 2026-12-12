//! The routing engine shared by the command-line tool and the GUI.
//!
//! It opens one or two input devices and one output device, takes the chosen input
//! channels and writes them to the chosen channels of the output. Several routes can
//! run side by side; each is a `Router` of its own.
//!
//! With two input devices, each one fills its own buffer and the output adds them
//! up. The two streams start at different moments, so before playing, the output
//! lines the buffers up by the capture time of their oldest sample.

use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, StreamConfig};

/// How many input devices one route can combine.
pub const MAX_INPUTS: usize = 2;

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
    crate::own_device::is_own_device(name) || n.contains("cable input") || n.contains("blackhole") || n.contains("vb-cable")
}

/// True when two device names look like parts of one piece of hardware. Windows
/// names them "Part(Hardware)", for example "Analog 1/2(E2x2 OTG)" and
/// "Loopback 1/2(E2x2 OTG)". Devices of one piece of hardware share a clock; others
/// drift apart over time.
pub fn same_hardware(a: &str, b: &str) -> bool {
    fn hardware(name: &str) -> Option<&str> {
        let open = name.rfind('(')?;
        let close = name.rfind(')')?;
        (close > open + 1).then(|| name[open + 1..close].trim())
    }
    a == b || matches!((hardware(a), hardware(b)), (Some(x), Some(y)) if x == y)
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
            bail!("there is no channel {n}; the input has {available} channel(s)");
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
    out_peak: Vec<AtomicU32>,
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub stream_errors: AtomicU64,
    /// Smoothed time a sound takes through the route, in microseconds. 0 until known.
    latency_us: AtomicU32,
    /// Smoothed share of `latency_us` spent waiting in the route's own buffer.
    buffer_us: AtomicU32,
    /// True while `latency_us` comes from the devices' timestamps rather than from
    /// the buffer alone.
    measured: AtomicBool,
    /// Least and most unsmoothed latency since `take_latency_span` last looked.
    span_lo_us: AtomicU32,
    span_hi_us: AtomicU32,
    /// The block size, in frames, the streams have settled on: the largest any of
    /// them handles once running. Devices hand over sound in blocks, and the buffer
    /// between them has to hold a few of those.
    pub block: AtomicUsize,
    /// The block sizes, in frames, of the largest input and of the output.
    pub in_block: AtomicUsize,
    pub out_block: AtomicUsize,
    /// Frames waiting in the buffer when the output last looked.
    pub buffered: AtomicUsize,
}

/// How long sound takes through a route, and where the time goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Latency {
    /// From capture by the input device to playback by the output device, in ms.
    pub total_ms: f32,
    /// The part of it spent in the route's own buffer, in ms.
    pub buffer_ms: f32,
    /// False when the devices share no clock to compare; `total_ms` then counts the
    /// buffer only.
    pub measured: bool,
}

impl Latency {
    /// The part spent in the devices: blocks still being captured and blocks queued
    /// for playback.
    pub fn devices_ms(&self) -> f32 {
        (self.total_ms - self.buffer_ms).max(0.0)
    }
}

impl Stats {
    fn new(in_channels: usize, out_lanes: usize) -> Self {
        Stats {
            in_peak: (0..in_channels).map(|_| AtomicU32::new(0)).collect(),
            out_peak: (0..out_lanes).map(|_| AtomicU32::new(0)).collect(),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            stream_errors: AtomicU64::new(0),
            latency_us: AtomicU32::new(0),
            buffer_us: AtomicU32::new(0),
            measured: AtomicBool::new(false),
            span_lo_us: AtomicU32::new(u32::MAX),
            span_hi_us: AtomicU32::new(0),
            block: AtomicUsize::new(0),
            in_block: AtomicUsize::new(0),
            out_block: AtomicUsize::new(0),
            buffered: AtomicUsize::new(0),
        }
    }

    fn note(slot: &AtomicU32, v: f32) {
        let a = v.abs();
        if a > f32::from_bits(slot.load(Ordering::Relaxed)) {
            slot.store(a.to_bits(), Ordering::Relaxed);
        }
    }

    /// Peak of an input channel since the last call, as linear amplitude. Channels
    /// are numbered across all input devices in order.
    pub fn take_in_peak(&self, ch: usize) -> f32 {
        self.in_peak.get(ch).map_or(0.0, |s| f32::from_bits(s.swap(0, Ordering::Relaxed)))
    }

    /// Peak of an output channel since the last call, as linear amplitude. Channels
    /// the route does not feed read 0.
    pub fn take_out_peak(&self, ch: usize) -> f32 {
        self.out_peak.get(ch).map_or(0.0, |s| f32::from_bits(s.swap(0, Ordering::Relaxed)))
    }

    pub fn out_channels(&self) -> usize {
        self.out_peak.len()
    }

    /// How long a sound takes from being captured by the input device to being handed
    /// to the output device, in ms. `None` until the route has played something.
    pub fn latency_ms(&self) -> Option<f32> {
        match self.latency_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(us as f32 / 1000.0),
        }
    }

    /// The latency and its parts. `None` until the route has played something.
    pub fn latency(&self) -> Option<Latency> {
        let total_ms = self.latency_ms()?;
        let buffer_ms = (self.buffer_us.load(Ordering::Relaxed) as f32 / 1000.0).min(total_ms);
        Some(Latency { total_ms, buffer_ms, measured: self.measured.load(Ordering::Relaxed) })
    }

    /// The least and the most latency, in ms, since the last call, before smoothing.
    /// `None` when nothing played in between.
    pub fn take_latency_span(&self) -> Option<(f32, f32)> {
        let lo = self.span_lo_us.swap(u32::MAX, Ordering::Relaxed);
        let hi = self.span_hi_us.swap(0, Ordering::Relaxed);
        (hi > 0 && lo <= hi).then(|| (lo as f32 / 1000.0, hi as f32 / 1000.0))
    }

    fn note_latency(&self, total_ns: i64, buffer_ns: i64, measured: bool) {
        let to_us = |ns: i64| (ns / 1000).clamp(1, u32::MAX as i64) as u32;
        let us = to_us(total_ns);
        self.span_lo_us.fetch_min(us, Ordering::Relaxed);
        self.span_hi_us.fetch_max(us, Ordering::Relaxed);
        if self.measured.swap(measured, Ordering::Relaxed) != measured {
            self.latency_us.store(0, Ordering::Relaxed);
        }
        Self::follow(&self.latency_us, us);
        Self::follow(&self.buffer_us, to_us(buffer_ns));
    }

    /// Moves a smoothed value slowly toward `us`, so the number is steady enough to read.
    fn follow(slot: &AtomicU32, us: u32) {
        let old = slot.load(Ordering::Relaxed);
        let next = if old == 0 { us } else { (old as i64 + (us as i64 - old as i64) / 16) as u32 };
        slot.store(next.max(1), Ordering::Relaxed);
    }

    pub fn in_channels(&self) -> usize {
        self.in_peak.len()
    }
}

/// What to route where.
#[derive(Clone, Debug)]
pub struct RouteConfig {
    /// One or two input devices: index, exact name or part of the name.
    pub inputs: Vec<String>,
    /// Output device (the virtual cable): index, exact name or part of the name.
    pub output: String,
    /// Zero-based input channels mixed into each output channel, from Ch1 on,
    /// numbered across all input devices in order. A list may be empty, which leaves
    /// that output channel silent, and so are output channels past the last list.
    pub sources: Vec<Vec<usize>>,
    /// Add joined channels instead of averaging them.
    pub sum: bool,
    /// Least length of the buffer kept between input and output, in ms. The buffer
    /// always holds at least two blocks of the devices.
    pub buffer_ms: f32,
    /// Block size to ask the devices for, in frames. `None` leaves the system's own.
    pub block_frames: Option<u32>,

    /// Do not use RAW mode on Windows.
    pub no_raw: bool,
}

/// One opened input device, for display.
#[derive(Clone, Debug)]
pub struct InputInfo {
    pub name: String,
    pub channels: usize,
    pub raw: bool,
}

/// Facts about a running route, for display.
#[derive(Clone, Debug)]
pub struct RouteInfo {
    pub inputs: Vec<InputInfo>,
    pub output_name: String,
    /// Total input channels across all devices.
    pub in_channels: usize,
    pub out_channels: usize,
    pub sample_rate: u32,
}

/// A running route. Dropping it stops all streams.
pub struct Router {
    pub info: RouteInfo,
    pub stats: Arc<Stats>,
    _inputs: Vec<Box<dyn Any>>,
    _output: Box<dyn Any>,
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

/// The part of the mix that one input device contributes.
struct DeviceMix {
    channels: usize,
    /// Index of this device's first channel in the route-wide numbering.
    offset: usize,
    /// Local channels feeding each output channel the route writes.
    src: Vec<Vec<usize>>,
    gain: Vec<f32>,
}

impl DeviceMix {
    fn lanes(&self) -> usize {
        self.src.len()
    }
}

/// Shared between one input stream and the output, to line the streams up in time.
struct Sync {
    /// Capture time, in ns, that frame number 0 of this stream would have had.
    /// `i64::MIN` until the first block with a timestamp arrives.
    anchor_ns: AtomicI64,
    /// Set by the input when it had to drop frames, so the output realigns.
    resync: AtomicBool,
    /// The block size this input has settled on, in frames.
    block: AtomicUsize,
}

/// Follows the block size a stream settles on.
///
/// A stream's first few blocks are not typical: the system hands over whatever piled
/// up while the stream was starting, often more than twice the usual size. Sizing the
/// buffer by the largest block ever seen would keep that startup burst as delay for
/// the whole session. So the first blocks are not remembered, and a rare large block
/// later on fades out again over a few seconds.
#[derive(Default)]
struct BlockGauge {
    calls: u32,
    settled: usize,
}

impl BlockGauge {
    const WARMUP_CALLS: u32 = 8;

    /// Takes the size of the block being handled and returns the size to plan for.
    fn note(&mut self, frames: usize) -> usize {
        self.calls = self.calls.saturating_add(1);
        if self.calls <= Self::WARMUP_CALLS {
            // Plan for what is in hand, without remembering it.
            return frames.max(self.settled);
        }
        let faded = self.settled - self.settled / 256;
        self.settled = frames.max(faded);
        self.settled
    }
}

/// What the input and output callbacks tell each other about the pace of the route.
#[derive(Default)]
struct Pace {
    /// Set once the output has started to play. Before that the inputs may run ahead
    /// and overflow, which is not a dropout.
    playing: AtomicBool,
}

/// How many frames to keep buffered: the length asked for, but never less than one
/// block of the input plus one of the output, and never more than a quarter of the
/// buffer. The input adds a whole block at a time and the output takes a whole block
/// at a time, so that sum is the least that never runs dry. When both sides use the
/// same block size it is two blocks.
fn target_fill(asked: usize, in_block: usize, out_block: usize, capacity: usize) -> usize {
    asked.max(in_block + out_block).min(capacity / 4)
}

/// The writing end of one input device's buffer.
struct Feeder {
    mix: DeviceMix,
    producer: rtrb::Producer<f32>,
    sync: Arc<Sync>,
    stats: Arc<Stats>,
    pace: Arc<Pace>,
    /// Frames written so far.
    pushed: u64,
    frame_ns: f64,
    gauge: BlockGauge,
}

impl Feeder {
    /// Takes the chosen channels out of an input block, mixes them down to this
    /// device's share of the two output channels and pushes that into the buffer.
    /// `capture_ns` is when the first frame of the block was captured.
    fn feed<T>(&mut self, data: &[T], capture_ns: Option<i64>)
    where
        T: Copy,
        f32: FromSample<T>,
    {
        if let Some(t) = capture_ns {
            let anchor = t - (self.pushed as f64 * self.frame_ns) as i64;
            let old = self.sync.anchor_ns.load(Ordering::Relaxed);
            // Smooth out jitter between blocks, but follow a real jump at once.
            let next = if old == i64::MIN || (anchor - old).abs() > 5_000_000 { anchor } else { old + (anchor - old) / 8 };
            self.sync.anchor_ns.store(next, Ordering::Relaxed);
        }
        let block = self.gauge.note(data.len() / self.mix.channels);
        self.sync.block.store(block, Ordering::Relaxed);
        let lanes = self.mix.lanes();
        let mut overflowed = false;
        for frame in data.chunks_exact(self.mix.channels) {
            for (c, &s) in frame.iter().enumerate() {
                Stats::note(&self.stats.in_peak[self.mix.offset + c], f32::from_sample_(s));
            }
            // Push only when a whole frame fits, so the output channels never get out
            // of step.
            if self.producer.slots() < lanes {
                overflowed = true;
                continue;
            }
            for (src, gain) in self.mix.src.iter().zip(&self.mix.gain) {
                let v: f32 = src.iter().map(|&c| f32::from_sample_(frame[c])).sum();
                let _ = self.producer.push(v * gain);
            }
            self.pushed += 1;
        }
        if overflowed {
            self.sync.resync.store(true, Ordering::Relaxed);
            // One dropout per block, and none while the output is still starting up.
            if self.pace.playing.load(Ordering::Relaxed) {
                self.stats.overruns.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// The reading end of one input device's buffer.
struct Drain {
    consumer: rtrb::Consumer<f32>,
    sync: Arc<Sync>,
    lanes: usize,
    /// Frames read so far.
    popped: u64,
}

impl Drain {
    fn frames(&self) -> usize {
        self.consumer.slots() / self.lanes
    }

    fn skip(&mut self, frames: usize) {
        for _ in 0..frames.min(self.frames()) {
            for _ in 0..self.lanes {
                let _ = self.consumer.pop();
            }
            self.popped += 1;
        }
    }

    fn pop_into(&mut self, mix: &mut [f32]) {
        for m in mix.iter_mut() {
            *m += self.consumer.pop().unwrap_or(0.0);
        }
        self.popped += 1;
    }

    /// Capture time of the oldest frame still in the buffer.
    fn head_ns(&self, frame_ns: f64) -> Option<i64> {
        let anchor = self.sync.anchor_ns.load(Ordering::Relaxed);
        (anchor != i64::MIN).then(|| anchor + (self.popped as f64 * frame_ns) as i64)
    }
}

/// Drops frames from the buffers that start earlier, so every buffer's oldest frame
/// was captured at the same moment.
fn align(drains: &mut [Drain], frame_ns: f64) {
    let heads: Vec<Option<i64>> = drains.iter().map(|d| d.head_ns(frame_ns)).collect();
    let Some(latest) = heads.iter().flatten().copied().max() else { return };
    for (drain, head) in drains.iter_mut().zip(heads) {
        if let Some(head) = head {
            let behind = ((latest - head) as f64 / frame_ns).round() as usize;
            // Keep at least one frame so the stream can play right away.
            drain.skip(behind.min(drain.frames().saturating_sub(1)));
        }
    }
}

pub fn start(cfg: &RouteConfig) -> Result<Router> {
    if cfg.inputs.is_empty() || cfg.inputs.len() > MAX_INPUTS {
        bail!("a route needs one or two input devices");
    }
    let host = cpal::default_host();
    let out_dev = pick(host.output_devices()?.collect(), &cfg.output, "output")?;
    let default_out_cfg = out_dev.default_output_config().context("cannot open the output device")?;

    // Open questions about every input first, so nothing starts if one cannot work.
    struct Opened {
        dev: Device,
        cfg: cpal::SupportedStreamConfig,
        raw_id: Option<String>,
        channels: usize,
        rate: u32,
    }
    let mut opened = Vec::new();
    for input in &cfg.inputs {
        let dev = pick(host.input_devices()?.collect(), input, "input")?;
        let in_cfg = dev.default_input_config().with_context(|| format!("cannot open {}", device_name(&dev)))?;
        // Windows opens inputs in RAW mode by default. The channel count and sample
        // rate can differ from the default mode.
        let raw = raw_endpoint(&dev, cfg.no_raw);
        let (channels, in_rate) = match &raw {
            Some((_, fmt)) => *fmt,
            None => (in_cfg.channels() as usize, in_cfg.sample_rate()),
        };
        opened.push(Opened { dev, cfg: in_cfg, raw_id: raw.map(|r| r.0), channels, rate: in_rate });
    }

    // The inputs set the rate. If the output runs at another rate but can be opened
    // at the inputs' rate, open it that way: virtual cables on macOS accept this and
    // switch over. Otherwise the user has to change it in the OS sound settings.
    let rate = opened[0].rate;
    if let Some(other) = opened.iter().find(|o| o.rate != rate) {
        bail!(
            "sample rates differ: {} runs at {} Hz, {} at {} Hz. Set them to the same rate in the OS sound settings.",
            device_name(&opened[0].dev), rate, device_name(&other.dev), other.rate
        );
    }
    let out_cfg = match output_config_at(&out_dev, &default_out_cfg, rate) {
        Some(c) => c,
        None => bail!(
            "sample rates differ: {} runs at {} Hz, {} at {} Hz. Set them to the same rate in the OS sound settings.",
            device_name(&opened[0].dev), rate, device_name(&out_dev), default_out_cfg.sample_rate()
        ),
    };
    let out_channels = out_cfg.channels() as usize;

    let in_channels: usize = opened.iter().map(|o| o.channels).sum();
    for src in &cfg.sources {
        if let Some(&c) = src.iter().find(|&&c| c >= in_channels) {
            bail!("there is no channel {}; the input has {in_channels} channel(s)", c + 1);
        }
    }
    if let Some(ch) = cfg.sources.iter().skip(out_channels).position(|s| !s.is_empty()) {
        bail!(
            "{} has {out_channels} channel(s), so nothing can be sent to its Ch {}",
            device_name(&out_dev),
            out_channels + ch + 1
        );
    }
    let lanes = cfg.sources.len().min(out_channels).max(1);
    let sources: Vec<Vec<usize>> = (0..lanes).map(|ch| cfg.sources.get(ch).cloned().unwrap_or_default()).collect();
    // The gain depends on how many inputs feed an output channel in total, across
    // devices, so that joined channels are averaged.
    let gain: Vec<f32> = sources.iter().map(|s| if cfg.sum || s.is_empty() { 1.0 } else { 1.0 / s.len() as f32 }).collect();

    // Each buffer holds interleaved f32, one sample per output channel the route
    // writes. It is large enough for devices that hand over sound in big blocks; how
    // much of it is kept filled is decided while running, see `target_fill`.
    let target_frames = ((cfg.buffer_ms / 1000.0) * rate as f32).max(64.0) as usize;
    let capacity_frames = (target_frames * 4).max(32_768);
    let pace = Arc::new(Pace::default());
    let frame_ns = 1e9 / rate as f64;
    let stats = Arc::new(Stats::new(in_channels, lanes));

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

    let mut inputs: Vec<Box<dyn Any>> = Vec::new();
    let mut drains = Vec::new();
    let mut infos = Vec::new();
    let mut offset = 0;
    for o in opened {
        let (producer, consumer) = rtrb::RingBuffer::<f32>::new(capacity_frames * lanes);
        let sync = Arc::new(Sync { anchor_ns: AtomicI64::new(i64::MIN), resync: AtomicBool::new(false), block: AtomicUsize::new(0) });
        let local = |list: &Vec<usize>| -> Vec<usize> {
            list.iter().filter(|&&c| c >= offset && c < offset + o.channels).map(|&c| c - offset).collect()
        };
        let feeder = Feeder {
            mix: DeviceMix { channels: o.channels, offset, src: sources.iter().map(local).collect(), gain: gain.clone() },
            producer,
            sync: sync.clone(),
            stats: stats.clone(),
            pace: pace.clone(),
            pushed: 0,
            frame_ns,
            gauge: BlockGauge::default(),
        };
        drains.push(Drain { consumer, sync, lanes, popped: 0 });
        infos.push(InputInfo { name: device_name(&o.dev), channels: o.channels, raw: o.raw_id.is_some() });

        // There are two kinds of input stream, so keep whichever one in a box that
        // only has to stay alive.
        inputs.push(match o.raw_id {
            Some(id) => start_raw_input(&id, feeder)?,
            None => {
                let stream_cfg = stream_config(&o.cfg, cfg.block_frames);
                let s = by_format!(o.cfg.sample_format(), build_input, &o.dev, stream_cfg, feeder)?;
                s.play()?;
                Box::new(s)
            }
        });
        offset += o.channels;
    }

    let player = Player {
        out_channels,
        asked_frames: target_frames,
        capacity_frames,
        pace,
        frame_ns,
        drains,
        stats: stats.clone(),
        priming: true,
        gauge: BlockGauge::default(),
        mix: vec![0.0; lanes],
    };
    // On Windows the output is opened directly when the device allows it, because
    // only that way can its block size be chosen. Otherwise the audio library opens
    // it. The direct way plays the device's own format, so it needs the device to
    // already run at the route's rate.
    let direct = out_cfg.sample_rate() == default_out_cfg.sample_rate() && out_cfg.sample_format() == SampleFormat::F32;
    let output: Box<dyn Any> = match direct.then(|| raw_render_id(&out_dev)).flatten() {
        Some(id) => start_raw_output(&id, cfg.block_frames, player)?,
        None => {
            let out_stream_cfg = stream_config(&out_cfg, cfg.block_frames);
            let s = by_format!(out_cfg.sample_format(), build_output, &out_dev, out_stream_cfg, player)?;
            s.play()?;
            Box::new(s)
        }
    };

    Ok(Router {
        info: RouteInfo {
            inputs: infos,
            output_name: device_name(&out_dev),
            in_channels,
            out_channels,
            sample_rate: rate,
        },
        stats,
        _inputs: inputs,
        _output: output,
    })
}

/// The config to open a stream with. `block_frames` asks the device to hand over
/// sound in blocks of that many frames, within what it supports; smaller blocks mean
/// less delay and more risk of dropouts. Without it the system's own size stays.
fn stream_config(supported: &cpal::SupportedStreamConfig, block_frames: Option<u32>) -> StreamConfig {
    let mut config: StreamConfig = supported.clone().into();
    if let (Some(wanted), cpal::SupportedBufferSize::Range { min, max }) = (block_frames, *supported.buffer_size()) {
        config.buffer_size = cpal::BufferSize::Fixed(wanted.clamp(min, max));
    }
    config
}

/// The output's default config if it already runs at `rate`, or else a config of
/// the same shape at `rate` if the device offers one.
fn output_config_at(dev: &Device, default: &cpal::SupportedStreamConfig, rate: u32) -> Option<cpal::SupportedStreamConfig> {
    if default.sample_rate() == rate {
        return Some(default.clone());
    }
    dev.supported_output_configs()
        .ok()?
        .filter(|r| r.channels() == default.channels() && r.sample_format() == default.sample_format())
        .find_map(|r| r.try_with_sample_rate(rate))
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

/// Records what a device reported about its stream. A device that could not keep up
/// for a moment says so too; that is a dropout, counted in `dropouts`, and the stream
/// goes on. Anything else means the device went away or was reconfigured, and the
/// route has to be started again.
fn note_stream_error(stats: &Stats, dropouts: &AtomicU64, side: &str, error: cpal::Error) {
    if error.kind() == cpal::ErrorKind::Xrun {
        dropouts.fetch_add(1, Ordering::Relaxed);
    } else {
        stats.stream_errors.fetch_add(1, Ordering::Relaxed);
        eprintln!("{side} stream error: {error}");
    }
}

fn start_raw_input(id: &str, mut feeder: Feeder) -> Result<Box<dyn Any>> {
    let err_stats = feeder.stats.clone();
    raw_blocks(
        id,
        move |data: &[f32], capture_ns: Option<i64>| feeder.feed(data, capture_ns),
        move |e| {
            err_stats.stream_errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("input stream error: {e}");
        },
    )
}

/// Starts RAW capture and returns it in a box that only has to stay alive. The
/// callback gets each block and the time its first frame was captured.
#[cfg(windows)]
pub fn raw_blocks(
    id: &str,
    on_block: impl FnMut(&[f32], Option<i64>) + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn Any>> {
    Ok(Box::new(crate::wasapi_raw::start(id, on_block, on_error)?))
}

#[cfg(not(windows))]
pub fn raw_blocks(
    _id: &str,
    _on_block: impl FnMut(&[f32], Option<i64>) + Send + 'static,
    _on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn Any>> {
    bail!("RAW mode is only used on Windows")
}

fn build_input<T>(dev: &Device, cfg: StreamConfig, mut feeder: Feeder) -> Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let err_stats = feeder.stats.clone();
    let stream = dev.build_input_stream(
        cfg,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let capture_ns = i64::try_from(info.timestamp().capture.as_nanos()).ok();
            feeder.feed(data, capture_ns)
        },
        move |e| note_stream_error(&err_stats, &err_stats.overruns, "input", e),
        None,
    )?;
    Ok(stream)
}

/// The reading side of the route: takes sound out of the buffers and hands it to the
/// output device, whichever way that device was opened.
struct Player {
    out_channels: usize,
    asked_frames: usize,
    capacity_frames: usize,
    pace: Arc<Pace>,
    frame_ns: f64,
    drains: Vec<Drain>,
    stats: Arc<Stats>,
    /// Silence is played until every buffer reaches the target fill, and again after
    /// one runs dry.
    priming: bool,
    gauge: BlockGauge,
    mix: Vec<f32>,
}

impl Player {
    /// Fills one block of interleaved f32 for the output device. `playback_ns` is
    /// when its first frame will play, on the clock capture times use.
    fn fill(&mut self, data: &mut [f32], playback_ns: Option<i64>) {
        let (stats, frame_ns) = (&self.stats, self.frame_ns);
        self.pace.playing.store(true, Ordering::Relaxed);
        // Plan the buffer for one block of the output plus one of the largest input.
        let out_block = self.gauge.note(data.len() / self.out_channels);
        let in_block = self.drains.iter().map(|d| d.sync.block.load(Ordering::Relaxed)).max().unwrap_or(0);
        stats.block.store(out_block.max(in_block), Ordering::Relaxed);
        stats.in_block.store(in_block, Ordering::Relaxed);
        stats.out_block.store(out_block, Ordering::Relaxed);
        let target_frames = target_fill(self.asked_frames, in_block, out_block, self.capacity_frames);
        // An input that dropped frames has lost its place in time: empty the
        // buffers and line them up again.
        if self.drains.iter().any(|d| d.sync.resync.swap(false, Ordering::Relaxed)) {
            for d in self.drains.iter_mut() {
                let all = d.frames();
                d.skip(all);
            }
            self.priming = true;
        }
        let fill = |drains: &[Drain]| drains.iter().map(Drain::frames).min().unwrap_or(0);
        if self.priming && self.drains.iter().all(|d| d.frames() >= target_frames) {
            align(&mut self.drains, frame_ns);
            // The inputs ran while the output was getting ready. Start from the
            // target fill, not from whatever piled up, or all of it stays as delay.
            let extra = fill(&self.drains).saturating_sub(target_frames);
            for d in self.drains.iter_mut() {
                d.skip(extra);
            }
            self.priming = false;
        }
        // If the output clock runs slow and the buffers pile up, drop the oldest
        // frames from all of them alike, so latency does not grow.
        let mut least = fill(&self.drains);
        if !self.priming && least > target_frames * 2 {
            for d in self.drains.iter_mut() {
                d.skip(least - target_frames);
            }
            least = target_frames;
            stats.overruns.fetch_add(1, Ordering::Relaxed);
        }
        // Latency: when the frame about to be played was captured, against when it
        // will play. If the two devices do not share a clock to compare, count
        // what waits in the buffer instead.
        if !self.priming {
            let captured = self.drains.iter().filter_map(|d| d.head_ns(frame_ns)).min();
            let measured = playback_ns.zip(captured).map(|(p, c)| p - c).filter(|ns| (1..2_000_000_000).contains(ns));
            stats.buffered.store(least, Ordering::Relaxed);
            let buffered = (least as f64 * frame_ns) as i64;
            stats.note_latency(measured.unwrap_or(buffered), buffered, measured.is_some());
        }
        for frame in data.chunks_exact_mut(self.out_channels) {
            self.mix.fill(0.0);
            if !self.priming && self.drains.iter().any(|d| d.frames() == 0) {
                self.priming = true;
                stats.underruns.fetch_add(1, Ordering::Relaxed);
            }
            if !self.priming {
                for d in self.drains.iter_mut() {
                    d.pop_into(&mut self.mix);
                }
            }
            for (slot, &v) in stats.out_peak.iter().zip(&self.mix) {
                Stats::note(slot, v);
            }
            for (i, s) in frame.iter_mut().enumerate() {
                *s = self.mix.get(i).copied().unwrap_or(0.0);
            }
        }
    }
}

/// The endpoint ID to open an output device directly with, if it can be.
#[cfg(windows)]
fn raw_render_id(dev: &Device) -> Option<String> {
    let id = dev.id().ok()?.id().to_string();
    crate::wasapi_raw::render_periods(&id).ok().map(|_| id)
}

#[cfg(not(windows))]
fn raw_render_id(_dev: &Device) -> Option<String> {
    None
}

/// The block sizes, in frames, that can be chosen for an output device: the smallest
/// and the largest. `None` when the device has one size only or the range is not
/// known on this system.
#[cfg(windows)]
pub fn output_block_range(output: &str) -> Option<(u32, u32)> {
    let host = cpal::default_host();
    let dev = pick(host.output_devices().ok()?.collect(), output, "output").ok()?;
    let periods = crate::wasapi_raw::render_periods(dev.id().ok()?.id()).ok()?;
    (periods.max > periods.min).then_some((periods.min, periods.max))
}

#[cfg(not(windows))]
pub fn output_block_range(_output: &str) -> Option<(u32, u32)> {
    None
}

#[cfg(windows)]
fn start_raw_output(id: &str, block_frames: Option<u32>, mut player: Player) -> Result<Box<dyn Any>> {
    let err_stats = player.stats.clone();
    let render = crate::wasapi_raw::start_render(
        id,
        block_frames,
        move |data: &mut [f32], playback_ns: Option<i64>| player.fill(data, playback_ns),
        move |e| {
            err_stats.stream_errors.fetch_add(1, Ordering::Relaxed);
            eprintln!("output stream error: {e}");
        },
    )?;
    Ok(Box::new(render))
}

#[cfg(not(windows))]
fn start_raw_output(_id: &str, _block_frames: Option<u32>, _player: Player) -> Result<Box<dyn Any>> {
    bail!("direct output is only used on Windows")
}

fn build_output<T>(dev: &Device, cfg: StreamConfig, mut player: Player) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let err_stats = player.stats.clone();
    // The player works in f32; the device may want another sample type.
    let mut scratch: Vec<f32> = Vec::new();
    let stream = dev.build_output_stream(
        cfg,
        move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
            let playback_ns = i64::try_from(info.timestamp().playback.as_nanos()).ok();
            scratch.resize(data.len(), 0.0);
            player.fill(&mut scratch, playback_ns);
            for (out, &v) in data.iter_mut().zip(scratch.iter()) {
                *out = T::from_sample_(v);
            }
        },
        move |e| note_stream_error(&err_stats, &err_stats.underruns, "output", e),
        None,
    )?;
    Ok(stream)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_fill_follows_the_block_size_of_the_devices() {
        // 20 ms at 48 kHz with ordinary 512-frame blocks: two blocks win narrowly.
        assert_eq!(target_fill(960, 512, 512, 32_768), 1024);
        // The same at 8 kHz: 160 frames would be less than one block.
        assert_eq!(target_fill(160, 512, 512, 32_768), 1024);
        // Small blocks leave the length that was asked for.
        assert_eq!(target_fill(960, 128, 128, 32_768), 960);
        // Huge blocks cannot push the fill past a quarter of the buffer.
        assert_eq!(target_fill(960, 16_384, 16_384, 32_768), 8192);
        // A small output block next to a larger input block: one of each.
        assert_eq!(target_fill(0, 480, 128, 32_768), 608);
    }

    #[test]
    fn block_gauge_forgets_the_startup_burst_but_follows_real_blocks() {
        let mut gauge = BlockGauge::default();
        // The system hands over a pile first, then settles on its usual size.
        assert_eq!(gauge.note(1056), 1056);
        for _ in 0..BlockGauge::WARMUP_CALLS {
            gauge.note(480);
        }
        assert_eq!(gauge.note(480), 480);
        // A larger block once running is planned for at once...
        assert_eq!(gauge.note(960), 960);
        // ...and fades out again when it does not come back.
        for _ in 0..2000 {
            gauge.note(480);
        }
        assert_eq!(gauge.note(480), 480);
    }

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
        assert!(is_virtual_cable("Channel Router"));
        assert!(!is_virtual_cable("CABLE Output(VB-Audio Virtual Cable)"));
        assert!(!is_virtual_cable("Speakers (Realtek(R) Audio)"));
    }

    #[test]
    fn recognises_parts_of_one_piece_of_hardware() {
        assert!(same_hardware("Analog 1/2(2- E2x2 OTG)", "Loopback 1/2(2- E2x2 OTG)"));
        assert!(same_hardware("BlackHole 2ch", "BlackHole 2ch"));
        assert!(!same_hardware("Analog 1/2(2- E2x2 OTG)", "Microphone(iRig HD X)"));
        assert!(!same_hardware("Scarlett 2i2", "MacBook Pro Microphone"));
    }

    /// Builds the two ends of one device's buffer, with `frames` frames already in
    /// it, the first of which was captured at `first_ns`. Every sample holds its own
    /// frame number so a test can see which frame comes out.
    fn filled(frames: usize, first_ns: i64, frame_ns: f64) -> Drain {
        let (mut producer, consumer) = rtrb::RingBuffer::<f32>::new(frames * 2 + 8);
        for n in 0..frames {
            producer.push(n as f32).unwrap();
            producer.push(n as f32).unwrap();
        }
        let _ = frame_ns;
        let sync = Arc::new(Sync { anchor_ns: AtomicI64::new(first_ns), resync: AtomicBool::new(false), block: AtomicUsize::new(0) });
        Drain { consumer, sync, lanes: 2, popped: 0 }
    }

    fn lanes_of(values: [f32; 3], frames: usize, first_ns: i64) -> Drain {
        let (mut producer, consumer) = rtrb::RingBuffer::<f32>::new(frames * 3);
        for _ in 0..frames {
            for v in values {
                producer.push(v).unwrap();
            }
        }
        let sync = Arc::new(Sync { anchor_ns: AtomicI64::new(first_ns), resync: AtomicBool::new(false), block: AtomicUsize::new(0) });
        Drain { consumer, sync, lanes: 3, popped: 0 }
    }

    fn player_of(drains: Vec<Drain>, out_channels: usize) -> (Player, Arc<Stats>) {
        let stats = Arc::new(Stats::new(4, 3));
        let player = Player {
            out_channels,
            asked_frames: 64,
            capacity_frames: 4096,
            pace: Arc::new(Pace::default()),
            frame_ns: 1e9 / 48_000.0,
            drains,
            stats: stats.clone(),
            priming: false,
            gauge: BlockGauge::default(),
            mix: vec![0.0; 3],
        };
        (player, stats)
    }

    #[test]
    fn every_output_channel_gets_its_own_mix_and_unfed_ones_stay_silent() {
        let drains = vec![lanes_of([0.125, 0.0, 0.25], 64, i64::MIN), lanes_of([0.0, 0.5, 0.25], 64, i64::MIN)];
        let (mut player, stats) = player_of(drains, 4);
        let mut out = vec![9.0f32; 4 * 8];
        player.fill(&mut out, None);
        for frame in out.chunks_exact(4) {
            assert_eq!(frame, [0.125, 0.5, 0.5, 0.0]);
        }
        assert_eq!(stats.out_channels(), 3);
        assert_eq!(stats.take_out_peak(2), 0.5);
        assert_eq!(stats.take_out_peak(3), 0.0);
    }

    #[test]
    fn latency_without_a_shared_clock_counts_the_buffer_only() {
        let (mut player, stats) = player_of(vec![lanes_of([0.0; 3], 96, i64::MIN)], 3);
        player.fill(&mut [0.0f32; 3 * 8], None);
        let latency = stats.latency().unwrap();
        assert!(!latency.measured);
        assert!((latency.total_ms - 2.0).abs() < 0.01);
        assert_eq!(latency.devices_ms(), 0.0);
    }

    #[test]
    fn measured_latency_splits_into_buffer_and_devices() {
        let (mut player, stats) = player_of(vec![lanes_of([0.0; 3], 96, 0)], 3);
        player.fill(&mut [0.0f32; 3 * 8], Some(10_000_000));
        let latency = stats.latency().unwrap();
        assert!(latency.measured);
        assert!((latency.total_ms - 10.0).abs() < 0.01);
        assert!((latency.buffer_ms - 2.0).abs() < 0.01);
        assert!((latency.devices_ms() - 8.0).abs() < 0.01);
        let (lo, hi) = stats.take_latency_span().unwrap();
        assert!((lo - 10.0).abs() < 0.01 && (hi - 10.0).abs() < 0.01);
        assert_eq!(stats.take_latency_span(), None);
    }

    #[test]
    fn aligning_drops_the_frames_the_earlier_stream_captured_first() {
        let frame_ns = 1e9 / 48_000.0;
        // The second stream started 100 frames after the first.
        let later = (100.0 * frame_ns) as i64;
        let mut drains = vec![filled(960, 0, frame_ns), filled(960, later, frame_ns)];
        align(&mut drains, frame_ns);
        // The first stream skipped its first 100 frames; the second kept everything.
        assert_eq!(drains[0].consumer.pop().unwrap(), 100.0);
        assert_eq!(drains[1].consumer.pop().unwrap(), 0.0);
        let heads: Vec<i64> = drains.iter().map(|d| d.head_ns(frame_ns).unwrap()).collect();
        assert!((heads[0] - heads[1]).abs() < frame_ns as i64);
    }

    #[test]
    fn aligning_a_single_stream_changes_nothing() {
        let frame_ns = 1e9 / 48_000.0;
        let mut drains = vec![filled(480, 12_345, frame_ns)];
        align(&mut drains, frame_ns);
        assert_eq!(drains[0].frames(), 480);
    }

    #[test]
    fn streams_without_timestamps_are_left_alone() {
        let frame_ns = 1e9 / 48_000.0;
        let mut drains = vec![filled(480, i64::MIN, frame_ns), filled(480, i64::MIN, frame_ns)];
        align(&mut drains, frame_ns);
        assert_eq!(drains[0].frames(), 480);
        assert_eq!(drains[1].frames(), 480);
    }
}
