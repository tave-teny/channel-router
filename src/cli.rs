//! Command-line front end: list devices, probe channels, run a route.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use channel_router::engine::{self, RouteConfig};
use channel_router::own_device;
use clap::{Parser, Subcommand};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;

#[derive(Parser)]
#[command(version, about = "Routes chosen input channels to the channels of a virtual device")]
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
    /// Play noise on an output and measure the delay between Ch1 and Ch2 of an input
    Lag {
        /// Device to record from: index from `list`, or part of its name
        #[arg(short, long)]
        input: String,
        /// Device that plays the noise: index from `list`, or part of its name
        #[arg(short, long)]
        output: String,
        /// Noise level in dBFS
        #[arg(long, default_value_t = -30.0, allow_hyphen_values = true)]
        level_db: f32,
    },
    /// Show the app's own virtual device, "Channel Router", while this runs (macOS)
    Device {
        /// Exit after this many seconds instead of waiting for Ctrl+C
        #[arg(long)]
        seconds: Option<u64>,
        /// Only say whether the driver is installed and loaded; do not show the device
        #[arg(long)]
        check: bool,
    },
    /// Start routing (stop with Ctrl+C)
    Run {
        /// Input device: index from `list`, or part of its name
        #[arg(short, long)]
        input: String,
        /// A second input device. Its channels are numbered after the first one's
        #[arg(long)]
        input2: Option<String>,
        /// Output device (the virtual cable): index from `list`, or part of its name
        #[arg(short, long)]
        output: String,
        /// Input channels sent to output Ch1. Join several with `+`, e.g. `1+2`
        #[arg(long, default_value = "3")]
        ch1: String,
        /// Input channels sent to output Ch2. Join several with `+`, e.g. `1+2`
        #[arg(long, default_value = "1+2")]
        ch2: String,
        /// Input channels sent to a further output channel, as `OUT=IN`, e.g. `3=4`
        /// or `4=1+2`. Repeat for more channels
        #[arg(long = "to", value_name = "OUT=IN")]
        more: Vec<String>,
        /// Add joined channels instead of averaging them (may clip)
        #[arg(long)]
        sum: bool,
        /// Least length of the buffer kept between input and output, in ms. It always
        /// holds at least two blocks
        #[arg(long, default_value_t = 20.0)]
        buffer_ms: f32,
        /// Block size to ask the devices for, in frames. Smaller means less delay
        #[arg(long)]
        block_frames: Option<u32>,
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
        Cmd::Lag { input, output, level_db } => lag(&input, &output, level_db),
        Cmd::Device { seconds, check } => device(seconds, check),
        Cmd::Run { input, input2, output, ch1, ch2, more, sum, buffer_ms, block_frames, no_raw, seconds } => {
            let inputs: Vec<String> = std::iter::once(input).chain(input2).collect();
            let mut specs = vec![(0, ch1), (1, ch2)];
            for m in &more {
                specs.push(parse_output_spec(m)?);
            }
            run(inputs, output, specs, sum, buffer_ms, block_frames, no_raw, seconds)
        }
    }
}

fn list() -> Result<()> {
    println!("Input devices");
    for d in engine::input_devices()? {
        match &d.error {
            None => {
                let raw = if d.raw { format!("  (RAW; other apps see {} ch)", d.default_channels) } else { String::new() };
                println!("  [{}] {}  -  {} ch, {} Hz{raw}", d.index, d.name, d.channels, d.sample_rate)
            }
            Some(e) => println!("  [{}] {}  -  cannot open: {e}", d.index, d.name),
        }
    }
    println!("Output devices");
    for d in engine::output_devices()? {
        match &d.error {
            None => {
                let cable = if engine::is_virtual_cable(&d.name) { "  (virtual cable)" } else { "" };
                println!("  [{}] {}  -  {} ch, {} Hz{cable}", d.index, d.name, d.channels, d.sample_rate)
            }
            Some(e) => println!("  [{}] {}  -  cannot open: {e}", d.index, d.name),
        }
    }
    Ok(())
}

fn device(seconds: Option<u64>, check: bool) -> Result<()> {
    if !own_device::installed() {
        bail!("the Channel Router audio driver is not installed");
    }
    if check {
        println!("The Channel Router audio driver is installed and loaded.");
        return Ok(());
    }
    let _holder = own_device::Holder::start().context("cannot turn the device on")?;
    println!("{} is showing. Press Ctrl+C to take it away.", own_device::DEVICE_NAME);
    match seconds {
        Some(s) => std::thread::sleep(Duration::from_secs(s)),
        None => loop {
            std::thread::park();
        },
    }
    Ok(())
}

/// Reads `OUT=IN`, such as `3=4`, into the zero-based output channel and the input
/// channel spec.
fn parse_output_spec(spec: &str) -> Result<(usize, String)> {
    let (out, inputs) = spec.split_once('=').with_context(|| format!("cannot read \"{spec}\"; use e.g. 3=4"))?;
    let out: usize = out.trim().parse().with_context(|| format!("cannot read the output channel in \"{spec}\""))?;
    if out == 0 {
        bail!("output channels start at 1");
    }
    Ok((out - 1, inputs.trim().to_string()))
}

#[allow(clippy::too_many_arguments)]
fn run(
    inputs: Vec<String>,
    output: String,
    specs: Vec<(usize, String)>,
    sum: bool,
    buffer_ms: f32,
    block_frames: Option<u32>,
    no_raw: bool,
    seconds: Option<u64>,
) -> Result<()> {
    // The app's own device exists only while something holds it.
    let _own = output.eq_ignore_ascii_case(own_device::DEVICE_NAME).then(own_device::Holder::start).flatten();
    let mut in_channels = 0;
    for input in &inputs {
        in_channels += engine::input_format(input, no_raw)?.0;
    }
    let mut sources: Vec<Vec<usize>> = Vec::new();
    for (out, spec) in &specs {
        if sources.len() <= *out {
            sources.resize(out + 1, Vec::new());
        }
        sources[*out] = engine::parse_channels(spec, in_channels)?;
    }
    let router = engine::start(&RouteConfig { inputs, output, sources: sources.clone(), sum, buffer_ms, block_frames, no_raw })?;

    let info = &router.info;
    let show = |s: &Vec<usize>| s.iter().map(|c| format!("Ch{}", c + 1)).collect::<Vec<_>>().join("+");
    let mut first = 1;
    for input in &info.inputs {
        let mode = if input.raw { ", RAW" } else { "" };
        println!("Input:   {} (Ch{}-{}, {} Hz{mode})", input.name, first, first + input.channels - 1, info.sample_rate);
        first += input.channels;
    }
    println!("Output:  {} ({} ch)", info.output_name, info.out_channels);
    let mapping: Vec<String> =
        sources.iter().enumerate().filter(|(_, s)| !s.is_empty()).map(|(ch, s)| format!("{} -> output Ch{}", show(s), ch + 1)).collect();
    println!("Mapping: {}", mapping.join(",  "));
    println!("Routing. Press Ctrl+C to stop.");

    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let s = &router.stats;
        let levels: Vec<String> =
            (0..s.out_channels()).map(|ch| format!("Ch{} {:>6.1} dB", ch + 1, engine::to_db(s.take_out_peak(ch)))).collect();
        let latency = match s.latency() {
            Some(l) if l.measured => format!("{:>5.1} ms (buffer {:.1}, devices {:.1})", l.total_ms, l.buffer_ms, l.devices_ms()),
            Some(l) => format!("{:>5.1} ms (buffer only; no shared clock)", l.total_ms),
            None => "    -".to_string(),
        };
        println!(
            "  level {}   latency {latency} (block {}, buffered {})   underruns {}  overruns {}  errors {}",
            levels.join("  "),
            s.block.load(Ordering::Relaxed),
            s.buffered.load(Ordering::Relaxed),
            s.underruns.load(Ordering::Relaxed),
            s.overruns.load(Ordering::Relaxed),
            s.stream_errors.load(Ordering::Relaxed),
        );
        if seconds.is_some_and(|s| started.elapsed() >= Duration::from_secs(s)) {
            return Ok(());
        }
    }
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
    let host = cpal::default_host();
    let in_dev = engine::pick(host.input_devices()?.collect(), input, "input")?;
    let out_dev = engine::pick(host.output_devices()?.collect(), output, "output")?;
    let in_cfg = in_dev.default_input_config().context("cannot open the input device")?;
    let out_cfg = out_dev.default_output_config().context("cannot open the output device")?;
    // Open the input the same way `run` does: RAW mode is the default on Windows.
    let raw_id = engine::raw_endpoint(&in_dev, no_raw);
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

    println!("Input:  {} ({in_channels} ch, {in_kind})", engine::device_name(&in_dev));
    println!("Output: {} ({out_channels} ch), test tone {PROBE_HZ} Hz at {level_db} dBFS", engine::device_name(&out_dev));

    // Phase 3 means "done". The input collects samples per phase and per channel.
    let phase = Arc::new(AtomicUsize::new(0));
    let captured: Arc<Mutex<Vec<Vec<Vec<f32>>>>> =
        Arc::new(Mutex::new(vec![vec![Vec::new(); in_channels]; PROBE_PHASES.len()]));

    let (p_in, cap) = (phase.clone(), captured.clone());
    let collect = move |data: &[f32], _capture_ns: Option<i64>| {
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
        Some((id, _)) => engine::raw_blocks(id, collect, |e| eprintln!("input stream error: {e}"))?,
        None => {
            let s = in_dev.build_input_stream(
                in_cfg.clone().into(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| collect(data, None),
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
                format!("Ch{} {:>7.1}", c + 1, engine::to_db(tone_amplitude(s, in_rate)))
            })
            .collect();
        println!("  {name:<24} {}", cols.join("   "));
    }
    Ok(())
}

/// Plays white noise on both channels of `output`, records `input` for two seconds
/// and reports by how many samples its Ch2 trails its Ch1. Zero means the two
/// channels are in step.
fn lag(input: &str, output: &str, level_db: f32) -> Result<()> {
    let host = cpal::default_host();
    let in_dev = engine::pick(host.input_devices()?.collect(), input, "input")?;
    let out_dev = engine::pick(host.output_devices()?.collect(), output, "output")?;
    let in_cfg = in_dev.default_input_config().context("cannot open the input device")?;
    let out_cfg = out_dev.default_output_config().context("cannot open the output device")?;
    if in_cfg.sample_format() != SampleFormat::F32 || out_cfg.sample_format() != SampleFormat::F32 {
        bail!("lag only handles f32 devices for now");
    }
    let in_channels = in_cfg.channels() as usize;
    if in_channels < 2 {
        bail!("the input needs two channels to compare");
    }
    let rate = in_cfg.sample_rate() as usize;
    let amp = 10f32.powf(level_db / 20.0);

    let captured: Arc<Mutex<[Vec<f32>; 2]>> = Arc::new(Mutex::new([Vec::new(), Vec::new()]));
    let cap = captured.clone();
    let in_stream = in_dev.build_input_stream(
        in_cfg.clone().into(),
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            let mut cap = cap.lock().unwrap();
            for frame in data.chunks_exact(in_channels) {
                cap[0].push(frame[0]);
                cap[1].push(frame[1]);
            }
        },
        |e| eprintln!("input stream error: {e}"),
        None,
    )?;
    let out_channels = out_cfg.channels() as usize;
    let mut seed = 0x2545_f491u32;
    let out_stream = out_dev.build_output_stream(
        out_cfg.clone().into(),
        move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            for frame in data.chunks_exact_mut(out_channels) {
                // xorshift noise: every sample differs, so only one delay lines up.
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let s = amp * (seed as f32 / u32::MAX as f32 * 2.0 - 1.0);
                frame.iter_mut().for_each(|o| *o = s);
            }
        },
        |e| eprintln!("output stream error: {e}"),
        None,
    )?;
    in_stream.play()?;
    out_stream.play()?;
    std::thread::sleep(Duration::from_millis(2600));
    drop(out_stream);
    drop(in_stream);

    let cap = captured.lock().unwrap();
    let skip = rate / 2;
    let len = rate;
    if cap[0].len() < skip + len + rate / 10 {
        bail!("too little audio was recorded");
    }
    let (a, b) = (&cap[0][skip..], &cap[1][skip..]);
    let level = |s: &[f32]| engine::to_db((s[..len].iter().map(|v| v * v).sum::<f32>() / len as f32).sqrt());
    println!("Level  Ch1 {:.1} dB   Ch2 {:.1} dB", level(a), level(b));

    // Search +/- 50 ms for the shift of Ch2 that best matches Ch1.
    let reach = (rate / 20) as isize;
    let mut best = (0isize, f64::MIN);
    for shift in -reach..=reach {
        let mut sum = 0.0f64;
        for n in reach as usize..len - reach as usize {
            sum += a[n] as f64 * b[(n as isize + shift) as usize] as f64;
        }
        if sum > best.1 {
            best = (shift, sum);
        }
    }
    let energy: f64 = a[reach as usize..len - reach as usize].iter().map(|v| (*v as f64).powi(2)).sum();
    let match_quality = if energy > 0.0 { best.1 / energy } else { 0.0 };
    println!(
        "Ch2 trails Ch1 by {} samples ({:.2} ms), match {:.2}",
        best.0,
        best.0 as f64 * 1000.0 / rate as f64,
        match_quality
    );
    if match_quality < 0.3 {
        println!("The match is weak: the two channels may not carry the same sound.");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::parse_output_spec;

    #[test]
    fn reads_further_output_channels() {
        assert_eq!(parse_output_spec("3=4").unwrap(), (2, "4".to_string()));
        assert_eq!(parse_output_spec(" 4 = 1+2 ").unwrap(), (3, "1+2".to_string()));
        assert!(parse_output_spec("0=1").is_err());
        assert!(parse_output_spec("3").is_err());
    }
}
