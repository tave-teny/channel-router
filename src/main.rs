//! channel-router: picks input channels of an audio interface and sends them to a
//! 2-channel virtual device.
//!
//! Browsers accept at most two input channels. On interfaces that push the instrument
//! to channel 3 or later when loopback is on, this moves the channels you choose onto
//! channels 1 and 2 of a virtual cable.

#[cfg(windows)]
mod wasapi_raw;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, StreamConfig};

#[derive(Parser)]
#[command(version, about = "Routes chosen input channels to a 2-channel virtual device")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List input and output devices with their channel counts
    List,
    /// Play a quiet test tone on an output and measure which input channels it returns on
    Probe {
        /// Input device: index from `list`, or part of its name
        #[arg(short, long)]
        input: String,
        /// Output device that plays the test tone: index from `list`, or part of its name
        #[arg(short, long)]
        output: String,
        /// Test tone level in dBFS (quiet by default)
        #[arg(long, default_value_t = -30.0, allow_hyphen_values = true)]
        level_db: f32,
        /// Do not open the input in RAW mode on Windows
        #[arg(long)]
        no_raw: bool,
    },
    /// Start routing (stop with Ctrl+C)
    Run {
        /// Input device: index from `list`, or part of its name
        #[arg(short, long)]
        input: String,
        /// Output device (the virtual cable): index from `list`, or part of its name
        #[arg(short, long)]
        output: String,
        /// Input channels sent to output Ch1. Join several with `+`, e.g. `1+2`
        #[arg(long, default_value = "3")]
        ch1: String,
        /// Input channels sent to output Ch2. Join several with `+`, e.g. `1+2`
        #[arg(long, default_value = "1+2")]
        ch2: String,
        /// Add joined channels instead of averaging them (may clip)
        #[arg(long)]
        sum: bool,
        /// Length of the buffer kept between input and output, in ms
        #[arg(long, default_value_t = 20.0)]
        buffer_ms: f32,
        /// Do not use RAW mode on Windows. RAW is the default there: it skips the
        /// voice processing Windows applies and delivers the device's real channels
        #[arg(long)]
        no_raw: bool,
        /// Exit after this many seconds (for testing)
        #[arg(long)]
        seconds: Option<u64>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::List => list(),
        Cmd::Probe { input, output, level_db, no_raw } => probe(&input, &output, level_db, no_raw),
        Cmd::Run { input, output, ch1, ch2, sum, buffer_ms, no_raw, seconds } => {
            run(&input, &output, &ch1, &ch2, sum, buffer_ms, no_raw, seconds)
        }
    }
}

fn device_name(d: &Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "(unnamed)".into())
}

fn list() -> Result<()> {
    let host = cpal::default_host();
    println!("Input devices");
    for (i, d) in host.input_devices()?.enumerate() {
        match d.default_input_config() {
            Ok(c) => {
                // Besides the default format, show every channel count the device accepts.
                let mut counts: Vec<u16> = d
                    .supported_input_configs()
                    .map(|it| it.map(|r| r.channels()).collect())
                    .unwrap_or_default();
                counts.sort_unstable();
                counts.dedup();
                let counts: Vec<String> = counts.iter().map(|n| n.to_string()).collect();
                let raw = match raw_endpoint(&d, false) {
                    Ok(Some((_, (ch, rate)))) => format!("; RAW: {ch} ch, {rate} Hz"),
                    _ => String::new(),
                };
                println!(
                    "  [{i}] {}  -  {} ch, {} Hz, {}  (supported channel counts: {}{raw})",
                    device_name(&d), c.channels(), c.sample_rate(), c.sample_format(), counts.join(", ")
                )
            }
            Err(e) => println!("  [{i}] {}  -  cannot open: {e}", device_name(&d)),
        }
    }
    println!("Output devices");
    for (i, d) in host.output_devices()?.enumerate() {
        match d.default_output_config() {
            Ok(c) => println!(
                "  [{i}] {}  -  {} ch, {} Hz, {}",
                device_name(&d), c.channels(), c.sample_rate(), c.sample_format()
            ),
            Err(e) => println!("  [{i}] {}  -  cannot open: {e}", device_name(&d)),
        }
    }
    Ok(())
}

const PROBE_HZ: f32 = 1000.0;
/// Probe phases: 0 = silence, 1 = left only, 2 = right only.
const PROBE_PHASES: [&str; 3] = ["silence (noise floor)", "tone on output left", "tone on output right"];

/// Amplitude of the probe frequency in `samples`.
fn tone_amplitude(samples: &[f32], rate: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let w = 2.0 * std::f32::consts::PI * PROBE_HZ / rate;
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (n, &s) in samples.iter().enumerate() {
        let a = w as f64 * n as f64;
        re += s as f64 * a.cos();
        im += s as f64 * a.sin();
    }
    (2.0 * (re * re + im * im).sqrt() / samples.len() as f64) as f32
}

fn probe(input: &str, output: &str, level_db: f32, no_raw: bool) -> Result<()> {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    let host = cpal::default_host();
    let in_dev = pick(host.input_devices()?.collect(), input, "input")?;
    let out_dev = pick(host.output_devices()?.collect(), output, "output")?;
    let in_cfg = in_dev.default_input_config().context("cannot open the input device")?;
    let out_cfg = out_dev.default_output_config().context("cannot open the output device")?;
    // Open the input the same way `run` does: RAW mode is the default on Windows.
    let raw_id = raw_endpoint(&in_dev, no_raw)?;
    if (raw_id.is_none() && in_cfg.sample_format() != SampleFormat::F32) || out_cfg.sample_format() != SampleFormat::F32 {
        bail!("probe only handles f32 devices for now");
    }
    let (in_channels, in_rate, in_kind) = match &raw_id {
        Some((_, fmt)) => (fmt.0, fmt.1 as f32, "RAW"),
        None => (in_cfg.channels() as usize, in_cfg.sample_rate() as f32, "default mode"),
    };
    let out_channels = out_cfg.channels() as usize;
    let out_rate = out_cfg.sample_rate() as f32;
    let amp = 10f32.powf(level_db / 20.0);

    println!("Input:  {} ({in_channels} ch, {in_kind})", device_name(&in_dev));
    println!("Output: {} ({out_channels} ch), test tone {PROBE_HZ} Hz at {level_db} dBFS", device_name(&out_dev));

    // Phase 3 means "done". The input collects samples per phase and per channel.
    let phase = Arc::new(AtomicUsize::new(0));
    let captured: Arc<Mutex<Vec<Vec<Vec<f32>>>>> =
        Arc::new(Mutex::new(vec![vec![Vec::new(); in_channels]; PROBE_PHASES.len()]));

    let (p_in, cap) = (phase.clone(), captured.clone());
    let collect = move |data: &[f32]| {
        let ph = p_in.load(Ordering::Relaxed);
        if ph >= PROBE_PHASES.len() {
            return;
        }
        let mut cap = cap.lock().unwrap();
        for frame in data.chunks_exact(in_channels) {
            for (c, &s) in frame.iter().enumerate() {
                cap[ph][c].push(s);
            }
        }
    };
    let in_stream: Box<dyn std::any::Any> = match &raw_id {
        Some((id, _)) => raw_blocks(id, collect, |e| eprintln!("input stream error: {e}"))?,
        None => {
            let s = in_dev.build_input_stream(
                in_cfg.clone().into(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| collect(data),
                |e| eprintln!("input stream error: {e}"),
                None,
            )?;
            s.play()?;
            Box::new(s)
        }
    };

    let p_out = phase.clone();
    let mut n = 0u64;
    let out_stream = out_dev.build_output_stream(
        out_cfg.clone().into(),
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            let ph = p_out.load(Ordering::Relaxed);
            for frame in data.chunks_exact_mut(out_channels) {
                let s = amp * (2.0 * std::f32::consts::PI * PROBE_HZ * n as f32 / out_rate).sin();
                n = (n + 1) % out_rate as u64;
                for (c, o) in frame.iter_mut().enumerate() {
                    *o = if (ph == 1 && c == 0) || (ph == 2 && c == 1) { s } else { 0.0 };
                }
            }
        },
        |e| eprintln!("output stream error: {e}"),
        None,
    )?;

    out_stream.play()?;
    for ph in 0..PROBE_PHASES.len() {
        phase.store(ph, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(1500));
    }
    phase.store(PROBE_PHASES.len(), Ordering::Relaxed);
    drop(out_stream);
    drop(in_stream);

    let cap = captured.lock().unwrap();
    // Drop the first 0.5 s after each phase change: output and input latency let the
    // previous phase leak into it.
    let skip = (in_rate * 0.5) as usize;
    println!("{PROBE_HZ} Hz component per input channel (dBFS)");
    for (ph, name) in PROBE_PHASES.iter().enumerate() {
        let cols: Vec<String> = (0..in_channels)
            .map(|c| {
                let s = &cap[ph][c];
                let s = if s.len() > skip { &s[skip..] } else { &s[..0] };
                format!("Ch{} {:>7.1}", c + 1, to_db(tone_amplitude(s, in_rate)))
            })
            .collect();
        println!("  {name:<24} {}", cols.join("   "));
        // Per channel, show the peak of the first 0.5 s and of the rest separately
        // (level regardless of frequency).
        let peak = |s: &[f32]| to_db(s.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        for c in 0..in_channels {
            let s = &cap[ph][c];
            let cut = skip.min(s.len());
            println!(
                "      Ch{} peak: first 0.5 s {:>7.1} dB, after {:>7.1} dB  ({} samples)",
                c + 1, peak(&s[..cut]), peak(&s[cut..]), s.len()
            );
        }
    }
    Ok(())
}

/// Picks a device by index or by part of its name. If several names match, reports
/// them instead of choosing one.
fn pick(devices: Vec<Device>, key: &str, kind: &str) -> Result<Device> {
    if let Ok(i) = key.parse::<usize>() {
        return devices
            .into_iter()
            .nth(i)
            .ok_or_else(|| anyhow!("there is no {kind} device with index {i}; check `list`"));
    }
    let needle = key.to_lowercase();
    let mut hits: Vec<Device> = devices
        .into_iter()
        .filter(|d| device_name(d).to_lowercase().contains(&needle))
        .collect();
    match hits.len() {
        0 => bail!("no {kind} device has \"{key}\" in its name; check `list`"),
        1 => Ok(hits.remove(0)),
        _ => {
            let names: Vec<String> = hits.iter().map(device_name).collect();
            bail!("several {kind} devices match \"{key}\": {}. Use an index instead.", names.join(", "))
        }
    }
}

/// Turns a spec such as "3" or "1+2" into zero-based channel indexes.
fn parse_channels(spec: &str, available: usize) -> Result<Vec<usize>> {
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

/// Counters shared by both streams. Audio callbacks only touch atomics.
#[derive(Default)]
struct Stats {
    peak: [AtomicU32; 2],
    underruns: AtomicU64,
    overruns: AtomicU64,
    stream_errors: AtomicU64,
}

impl Stats {
    fn note_peak(&self, ch: usize, v: f32) {
        let a = v.abs();
        if a > f32::from_bits(self.peak[ch].load(Ordering::Relaxed)) {
            self.peak[ch].store(a.to_bits(), Ordering::Relaxed);
        }
    }
    fn take_peak(&self, ch: usize) -> f32 {
        f32::from_bits(self.peak[ch].swap(0, Ordering::Relaxed))
    }
}

struct Mix {
    in_channels: usize,
    src: [Vec<usize>; 2],
    gain: [f32; 2],
}

fn run(
    input: &str,
    output: &str,
    ch1: &str,
    ch2: &str,
    sum: bool,
    buffer_ms: f32,
    no_raw: bool,
    seconds: Option<u64>,
) -> Result<()> {
    let host = cpal::default_host();
    let in_dev = pick(host.input_devices()?.collect(), input, "input")?;
    let out_dev = pick(host.output_devices()?.collect(), output, "output")?;

    let in_cfg = in_dev.default_input_config().context("cannot open the input device")?;
    let out_cfg = out_dev.default_output_config().context("cannot open the output device")?;
    let out_channels = out_cfg.channels() as usize;

    // Windows opens the input in RAW mode by default. Its channel count and sample rate
    // can differ from the default mode.
    let raw_id = raw_endpoint(&in_dev, no_raw)?;
    let (in_channels, rate, in_kind) = match &raw_id {
        Some((_, fmt)) => (fmt.0, fmt.1, "RAW".to_string()),
        None => (in_cfg.channels() as usize, in_cfg.sample_rate(), in_cfg.sample_format().to_string()),
    };

    if out_cfg.sample_rate() != rate {
        bail!(
            "sample rates differ: input {} Hz, output {} Hz. Set both devices to the same rate in the OS sound settings.",
            rate,
            out_cfg.sample_rate()
        );
    }

    let src = [parse_channels(ch1, in_channels)?, parse_channels(ch2, in_channels)?];
    let gain = src.clone().map(|s| if sum { 1.0 } else { 1.0 / s.len() as f32 });
    let mix = Mix { in_channels, src: src.clone(), gain };

    let show = |s: &Vec<usize>| s.iter().map(|c| format!("Ch{}", c + 1)).collect::<Vec<_>>().join("+");
    println!("Input:   {} ({in_channels} ch, {rate} Hz, {in_kind})", device_name(&in_dev));
    println!("Output:  {} ({out_channels} ch, {})", device_name(&out_dev), out_cfg.sample_format());
    println!("Mapping: {} -> output Ch1,  {} -> output Ch2", show(&src[0]), show(&src[1]));

    // The ring buffer holds interleaved 2-channel f32, up to four times the target fill.
    let target_frames = ((buffer_ms / 1000.0) * rate as f32).max(64.0) as usize;
    let (producer, consumer) = rtrb::RingBuffer::<f32>::new(target_frames * 2 * 4);
    let stats = Arc::new(Stats::default());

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
    let _input: Box<dyn std::any::Any> = match raw_id {
        Some((id, _)) => start_raw_input(&id, mix, producer, stats.clone())?,
        None => {
            let s = by_format!(in_cfg.sample_format(), build_input, &in_dev, in_stream_cfg, mix, producer, stats.clone())?;
            s.play()?;
            Box::new(s)
        }
    };
    let out_stream = by_format!(
        out_cfg.sample_format(), build_output, &out_dev, out_stream_cfg, out_channels, target_frames, consumer, stats.clone()
    )?;
    out_stream.play()?;
    println!("Routing. Press Ctrl+C to stop.");

    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        println!(
            "  level Ch1 {:>6.1} dB  Ch2 {:>6.1} dB   underruns {}  overruns {}  errors {}",
            to_db(stats.take_peak(0)),
            to_db(stats.take_peak(1)),
            stats.underruns.load(Ordering::Relaxed),
            stats.overruns.load(Ordering::Relaxed),
            stats.stream_errors.load(Ordering::Relaxed),
        );
        if seconds.is_some_and(|s| started.elapsed() >= Duration::from_secs(s)) {
            return Ok(());
        }
    }
}

fn to_db(v: f32) -> f32 {
    if v <= 0.0 { -120.0 } else { (20.0 * v.log10()).max(-120.0) }
}

/// If the device can be opened in RAW mode, returns its endpoint ID and
/// (channel count, sample rate).
#[cfg(windows)]
fn raw_endpoint(dev: &Device, no_raw: bool) -> Result<Option<(String, (usize, u32))>> {
    if no_raw {
        return Ok(None);
    }
    let id = dev.id()?.id().to_string();
    match wasapi_raw::raw_format(&id) {
        Ok(f) => Ok(Some((id, (f.channels, f.sample_rate)))),
        Err(e) => {
            eprintln!("cannot open in RAW mode, falling back to the default mode: {e:#}");
            Ok(None)
        }
    }
}

#[cfg(not(windows))]
fn raw_endpoint(_dev: &Device, _no_raw: bool) -> Result<Option<(String, (usize, u32))>> {
    Ok(None)
}

fn start_raw_input(
    id: &str,
    mix: Mix,
    mut producer: rtrb::Producer<f32>,
    stats: Arc<Stats>,
) -> Result<Box<dyn std::any::Any>> {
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
fn raw_blocks(
    id: &str,
    on_block: impl FnMut(&[f32]) + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn std::any::Any>> {
    Ok(Box::new(wasapi_raw::start(id, on_block, on_error)?))
}

#[cfg(not(windows))]
fn raw_blocks(
    _id: &str,
    _on_block: impl FnMut(&[f32]) + Send + 'static,
    _on_error: impl FnOnce(String) + Send + 'static,
) -> Result<Box<dyn std::any::Any>> {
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
        // Push only when a whole frame (two samples) fits, so left and right never
        // get out of step.
        if producer.slots() < 2 {
            stats.overruns.fetch_add(1, Ordering::Relaxed);
            return;
        }
        for ch in 0..2 {
            let mut v = 0.0f32;
            for &c in &mix.src[ch] {
                v += f32::from_sample_(frame[c]);
            }
            v *= mix.gain[ch];
            stats.note_peak(ch, v);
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
    use super::parse_channels;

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
}
