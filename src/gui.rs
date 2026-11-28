//! The desktop app. It shows the signal path left to right: the audio interface and
//! its inputs, the wires into the virtual cable, and what the browser has to select.

// A GUI app should not open a console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use channel_router::engine::{self, DeviceInfo, RouteConfig, Router};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke};
use serde::{Deserialize, Serialize};

const VB_CABLE_URL: &str = "https://vb-audio.com/Cable/";
const BLACKHOLE_URL: &str = "https://existential.audio/blackhole/";
const GUIDE_URL: &str = "https://github.com/tave-teny/channel-router/blob/main/docs/guide.md";

/// What each browser channel is for, in the order the browser sees them.
const BROWSER_CHANNELS: [(&str, &str); 2] = [("Ch 1", "instrument"), ("Ch 2", "computer audio")];
/// Wire colors per browser channel: amber for the instrument, blue for computer audio.
const WIRE_COLORS: [Color32; 2] = [Color32::from_rgb(214, 132, 28), Color32::from_rgb(52, 120, 200)];
const METER_GREEN: Color32 = Color32::from_rgb(70, 170, 100);
const START_GREEN: Color32 = Color32::from_rgb(40, 128, 82);

const ROW_HEIGHT: f32 = 34.0;
/// Horizontal layout of the patch area, measured from its left edge.
const IN_METER_X: f32 = 48.0;
const IN_METER_W: f32 = 96.0;
const IN_DOT_X: f32 = 166.0;
const OUT_METER_W: f32 = 96.0;
/// Width reserved on the right for the browser instruction.
const BROWSER_W: f32 = 190.0;

/// What is remembered between launches.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
struct Settings {
    input: String,
    output: String,
    /// Zero-based input channels for browser Ch 1 and Ch 2.
    sources: [Vec<usize>; 2],
    sum: bool,
    start_on_launch: bool,
}

fn settings_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "channel-router")?;
    Some(dirs.config_dir().join("settings.json"))
}

fn load_settings() -> Settings {
    settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_settings(s: &Settings) {
    let Some(path) = settings_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(path, json);
    }
}

/// The mapping most interfaces need: with three or more channels the instrument is
/// usually on Ch 3 and loopback on Ch 1+2; with two, pass them straight through.
fn default_sources(channels: usize) -> [Vec<usize>; 2] {
    match channels {
        0 => [vec![], vec![]],
        1 => [vec![0], vec![]],
        2 => [vec![0], vec![1]],
        _ => [vec![2], vec![0, 1]],
    }
}

/// Maps a linear peak to 0..1 on a -60 dB..0 dB scale.
fn meter_fraction(peak: f32) -> f32 {
    ((engine::to_db(peak) + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// The name a browser shows for the recording end of a virtual cable.
fn capture_side_name(playback_name: &str) -> String {
    if playback_name.to_lowercase().contains("cable input") {
        "CABLE Output".to_string()
    } else if playback_name.is_empty() {
        "the virtual cable".to_string()
    } else {
        playback_name.to_string()
    }
}

/// One line that says what goes where, e.g. "In 3 to Ch 1, In 1 + In 2 to Ch 2".
fn describe_mapping(sources: &[Vec<usize>; 2]) -> String {
    let parts: Vec<String> = sources
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .map(|(ch, s)| {
            let ins: Vec<String> = s.iter().map(|c| format!("In {}", c + 1)).collect();
            format!("{} to {}", ins.join(" + "), BROWSER_CHANNELS[ch].0)
        })
        .collect();
    if parts.is_empty() { "Nothing is connected yet".to_string() } else { parts.join(",  ") }
}

/// Color for secondary text. egui's own "weak" color is too faint to read on a light
/// window, so this stays close enough to the text color to keep 4.5:1 contrast.
fn muted(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_gray(185) } else { Color32::from_gray(88) }
}

/// Secondary text in the readable muted color.
fn note(ui: &mut egui::Ui, text: impl Into<String>) {
    let color = muted(ui);
    ui.label(egui::RichText::new(text).color(color));
}

/// Connects `input` to browser channel `ch`, or disconnects it if it is already wired
/// there. An input feeds one browser channel at a time, so wiring it to one channel
/// removes it from the other.
fn toggle_wire(sources: &mut [Vec<usize>; 2], input: usize, ch: usize) {
    if sources[ch].contains(&input) {
        sources[ch].retain(|&x| x != input);
    } else {
        sources[1 - ch].retain(|&x| x != input);
        sources[ch].push(input);
        sources[ch].sort_unstable();
    }
}

/// Paints a horizontal level bar into `rect`. `level` is 0..1 on the -60..0 dB scale.
fn paint_meter(ui: &egui::Ui, rect: Rect, level: f32) {
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    if level > 0.0 {
        let mut fill = rect;
        fill.set_width(rect.width() * level.clamp(0.0, 1.0));
        // Close to full scale means the signal is about to clip.
        let color = if level > 0.95 { ui.visuals().error_fg_color } else { METER_GREEN };
        painter.rect_filled(fill, 3.0, color);
    }
}

/// A soft S-shaped wire from `from` to `to`.
fn wire(from: Pos2, to: Pos2, stroke: Stroke) -> egui::Shape {
    let bend = (to.x - from.x) * 0.5;
    let (c1, c2) = (pos2(from.x + bend, from.y), pos2(to.x - bend, to.y));
    let points: Vec<Pos2> = (0..=28)
        .map(|i| {
            let t = i as f32 / 28.0;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            pos2(
                a * from.x + b * c1.x + c * c2.x + d * to.x,
                a * from.y + b * c1.y + c * c2.y + d * to.y,
            )
        })
        .collect();
    egui::Shape::line(points, stroke)
}

struct App {
    settings: Settings,
    saved: Settings,
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
    router: Option<Router>,
    error: Option<String>,
    /// Smoothed meter values, 0..1.
    in_levels: Vec<f32>,
    out_levels: [f32; 2],
    /// The input the user clicked first while making a connection.
    armed: Option<usize>,
}

impl App {
    fn new() -> Self {
        let settings = load_settings();
        let mut app = App {
            saved: settings.clone(),
            settings,
            inputs: vec![],
            outputs: vec![],
            router: None,
            error: None,
            in_levels: vec![],
            out_levels: [0.0; 2],
            armed: None,
        };
        app.refresh_devices();
        if app.settings.start_on_launch && !app.settings.input.is_empty() && !app.settings.output.is_empty() {
            app.start();
        }
        app
    }

    fn refresh_devices(&mut self) {
        self.inputs = engine::input_devices().unwrap_or_default();
        self.outputs = engine::output_devices().unwrap_or_default();
        self.inputs.retain(|d| d.error.is_none());
        self.outputs.retain(|d| d.error.is_none());

        // First run: preselect a virtual cable as the output when one is installed.
        if self.settings.output.is_empty() {
            if let Some(d) = self.outputs.iter().find(|d| engine::is_virtual_cable(&d.name)) {
                self.settings.output = d.name.clone();
            }
        }
    }

    fn input_device(&self) -> Option<&DeviceInfo> {
        self.inputs.iter().find(|d| d.name == self.settings.input)
    }

    fn input_channels(&self) -> usize {
        self.input_device().map_or(0, |d| d.channels)
    }

    fn has_virtual_cable(&self) -> bool {
        self.outputs.iter().any(|d| engine::is_virtual_cable(&d.name))
    }

    fn start(&mut self) {
        self.router = None;
        let cfg = RouteConfig {
            input: self.settings.input.clone(),
            output: self.settings.output.clone(),
            sources: self.settings.sources.clone(),
            sum: self.settings.sum,
            buffer_ms: 20.0,
            no_raw: false,
        };
        match engine::start(&cfg) {
            Ok(r) => {
                self.in_levels = vec![0.0; r.info.in_channels];
                self.out_levels = [0.0; 2];
                self.router = Some(r);
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn stop(&mut self) {
        self.router = None;
        self.in_levels.iter_mut().for_each(|v| *v = 0.0);
        self.out_levels = [0.0; 2];
    }

    /// Pulls fresh peaks from the audio threads and lets the meters fall back slowly.
    fn update_meters(&mut self) {
        let Some(r) = &self.router else { return };
        for (c, level) in self.in_levels.iter_mut().enumerate() {
            *level = meter_fraction(r.stats.take_in_peak(c)).max(*level - 0.04);
        }
        for (c, level) in self.out_levels.iter_mut().enumerate() {
            *level = meter_fraction(r.stats.take_out_peak(c)).max(*level - 0.04);
        }
    }

    fn setup_notice(&self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("First, install a virtual audio cable");
            ui.label(
                "Channel Router plays your audio into a virtual cable, and the browser listens \
                 to the other end. None is installed on this computer yet. Install one, then \
                 press Refresh.",
            );
            ui.horizontal_wrapped(|ui| {
                if cfg!(target_os = "macos") {
                    ui.hyperlink_to("Get BlackHole 2ch (free, open source)", BLACKHOLE_URL);
                } else {
                    ui.hyperlink_to("Get VB-CABLE (www.vb-cable.com)", VB_CABLE_URL);
                    ui.label("VB-CABLE is a donationware, all participations are welcome.");
                }
            });
        });
    }

    /// The two device choices and the browser column heading, lined up with the
    /// patch area below them.
    fn device_row(&mut self, ui: &mut egui::Ui, out_x: f32) -> bool {
        let mut changed = false;
        let total = ui.available_width();
        let gap = 16.0;
        let widths = [out_x - gap, (total - BROWSER_W - out_x - gap).max(180.0), BROWSER_W];

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            ui.allocate_ui_with_layout(vec2(widths[0], 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.set_width(widths[0]);
                ui.label(egui::RichText::new("Audio interface").strong().size(15.0));
                egui::ComboBox::from_id_salt("input")
                    .width(widths[0] - 8.0)
                    .truncate()
                    .selected_text(if self.settings.input.is_empty() { "Choose your interface" } else { &self.settings.input })
                    .show_ui(ui, |ui| {
                        for d in &self.inputs {
                            let label = format!("{}  ({} inputs)", d.name, d.channels);
                            if ui.selectable_label(self.settings.input == d.name, label).clicked() && self.settings.input != d.name {
                                self.settings.input = d.name.clone();
                                self.settings.sources = default_sources(d.channels);
                                self.armed = None;
                                changed = true;
                            }
                        }
                    });
            });

            ui.allocate_ui_with_layout(vec2(widths[1], 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.set_width(widths[1]);
                ui.label(egui::RichText::new("Virtual cable").strong().size(15.0));
                egui::ComboBox::from_id_salt("output")
                    .width(widths[1] - 8.0)
                    .truncate()
                    .selected_text(if self.settings.output.is_empty() { "Choose the virtual cable" } else { &self.settings.output })
                    .show_ui(ui, |ui| {
                        for d in &self.outputs {
                            let mark = if engine::is_virtual_cable(&d.name) { "  (virtual cable)" } else { "" };
                            if ui.selectable_label(self.settings.output == d.name, format!("{}{mark}", d.name)).clicked()
                                && self.settings.output != d.name
                            {
                                self.settings.output = d.name.clone();
                                changed = true;
                            }
                        }
                    });
            });

            ui.allocate_ui_with_layout(vec2(widths[2], 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.set_width(widths[2]);
                ui.label(egui::RichText::new("Browser").strong().size(15.0));
                ui.label("Your web app records from the virtual cable.");
            });
        });

        if !self.settings.output.is_empty() && !engine::is_virtual_cable(&self.settings.output) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "This does not look like a virtual cable. Audio sent here will be played out loud.",
            );
        }
        changed
    }

    /// The patch area: inputs on the left, browser channels on the right, a wire for
    /// each connection. Click an input, then a browser channel, to toggle a wire.
    fn patch(&mut self, ui: &mut egui::Ui, out_x: f32) -> bool {
        let channels = self.input_channels();
        if channels == 0 {
            ui.add_space(18.0);
            note(ui, "Choose your audio interface above. Its inputs will appear here.");
            ui.add_space(18.0);
            return false;
        }

        let rows = channels.max(2);
        let height = rows as f32 * ROW_HEIGHT + 12.0;
        let (rect, background) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        let muted = muted(ui);
        let font = FontId::proportional(14.0);
        let small = FontId::proportional(12.5);
        let mut changed = false;

        let in_y = |c: usize| rect.top() + 6.0 + ROW_HEIGHT * (c as f32 + 0.5);
        // Center the two browser channels against the block of inputs.
        let out_top = rect.top() + 6.0 + (rows as f32 - 2.0) * ROW_HEIGHT / 2.0;
        let out_y = |ch: usize| out_top + ROW_HEIGHT * (ch as f32 + 0.5);
        let in_dot = |c: usize| pos2(rect.left() + IN_DOT_X, in_y(c));
        let out_dot = |ch: usize| pos2(rect.left() + out_x, out_y(ch));
        let connected_to = |sources: &[Vec<usize>; 2], c: usize| -> Option<usize> {
            (0..2).find(|&ch| sources[ch].contains(&c))
        };

        // Wires first, so the dots sit on top of them.
        for ch in 0..2 {
            for &c in &self.settings.sources[ch] {
                if c < channels {
                    ui.painter().add(wire(in_dot(c), out_dot(ch), Stroke::new(2.5, WIRE_COLORS[ch])));
                }
            }
        }
        // While an input is selected, show where a click would connect it.
        if let Some(c) = self.armed {
            for ch in 0..2 {
                if !self.settings.sources[ch].contains(&c) {
                    ui.painter().add(wire(in_dot(c), out_dot(ch), Stroke::new(1.0, weak)));
                }
            }
        }

        // Inputs: label, meter, connection dot.
        for c in 0..channels {
            let y = in_y(c);
            let target = connected_to(&self.settings.sources, c);
            let hit = Rect::from_min_max(pos2(rect.left(), y - ROW_HEIGHT / 2.0), pos2(rect.left() + IN_DOT_X + 14.0, y + ROW_HEIGHT / 2.0));
            let response = ui
                .interact(hit, ui.scope_id().with(("in", c)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.armed = if self.armed == Some(c) { None } else { Some(c) };
            }
            let armed = self.armed == Some(c);
            if armed || response.hovered() {
                ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, ui.visuals().faint_bg_color);
            }
            ui.painter().text(
                pos2(rect.left() + 6.0, y),
                Align2::LEFT_CENTER,
                format!("In {}", c + 1),
                font.clone(),
                if target.is_some() || armed { text } else { muted },
            );
            let meter = Rect::from_min_size(pos2(rect.left() + IN_METER_X, y - 4.0), vec2(IN_METER_W, 8.0));
            paint_meter(ui, meter, self.in_levels.get(c).copied().unwrap_or(0.0));

            let dot = in_dot(c);
            match target {
                Some(ch) => ui.painter().circle_filled(dot, 6.0, WIRE_COLORS[ch]),
                None => ui.painter().circle_stroke(dot, 5.5, Stroke::new(1.5, weak)),
            };
            if armed {
                ui.painter().circle_stroke(dot, 10.0, Stroke::new(2.0, text));
            }
        }

        // Browser channels: connection dot, name, purpose, meter.
        for ch in 0..2 {
            let y = out_y(ch);
            let dot = out_dot(ch);
            let right = rect.right() - BROWSER_W - 16.0;
            let hit = Rect::from_min_max(pos2(dot.x - 14.0, y - ROW_HEIGHT / 2.0), pos2(right, y + ROW_HEIGHT / 2.0));
            let mut response = ui.interact(hit, ui.scope_id().with(("out", ch)), Sense::click());
            if self.armed.is_some() {
                response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.hovered() {
                    ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, ui.visuals().faint_bg_color);
                }
            }
            if response.clicked() {
                if let Some(c) = self.armed.take() {
                    toggle_wire(&mut self.settings.sources, c, ch);
                    changed = true;
                }
            }

            let used = !self.settings.sources[ch].is_empty();
            if used {
                ui.painter().circle_filled(dot, 6.0, WIRE_COLORS[ch]);
            } else {
                ui.painter().circle_stroke(dot, 5.5, Stroke::new(1.5, weak));
            }
            let (name, purpose) = BROWSER_CHANNELS[ch];
            ui.painter().text(pos2(dot.x + 16.0, y - 7.0), Align2::LEFT_CENTER, name, font.clone(), text);
            ui.painter().text(pos2(dot.x + 16.0, y + 8.0), Align2::LEFT_CENTER, purpose, small.clone(), muted);
            let meter_x = (dot.x + 126.0).min(right - OUT_METER_W);
            paint_meter(ui, Rect::from_min_size(pos2(meter_x, y - 4.0), vec2(OUT_METER_W, 8.0)), self.out_levels[ch]);
        }

        // The last hop: both channels arrive in the browser under one device name.
        let browser = Rect::from_min_max(pos2(rect.right() - BROWSER_W, out_top), pos2(rect.right(), out_top + 2.0 * ROW_HEIGHT));
        let arrow_y = browser.center().y;
        let arrow_from = pos2(browser.left() - 14.0, arrow_y);
        let arrow_to = pos2(browser.left() - 2.0, arrow_y);
        ui.painter().line_segment([arrow_from, arrow_to], Stroke::new(1.5, weak));
        ui.painter().line_segment([arrow_to, arrow_to + vec2(-5.0, -4.0)], Stroke::new(1.5, weak));
        ui.painter().line_segment([arrow_to, arrow_to + vec2(-5.0, 4.0)], Stroke::new(1.5, weak));
        ui.painter().text(pos2(browser.left() + 8.0, arrow_y - 9.0), Align2::LEFT_CENTER, "Select this input device:", small.clone(), muted);
        ui.painter().text(
            pos2(browser.left() + 8.0, arrow_y + 9.0),
            Align2::LEFT_CENTER,
            capture_side_name(&self.settings.output),
            font.clone(),
            text,
        );

        // A click on empty space cancels a half-made connection.
        if background.clicked() {
            self.armed = None;
        }

        ui.add_space(4.0);
        match self.armed {
            Some(c) => {
                ui.label(format!(
                    "In {} is selected. Click Ch 1 or Ch 2 to connect it, or click the one it is wired to, to disconnect.",
                    c + 1
                ));
            }
            None => note(ui, "To change a wire, click an input and then a browser channel. Start routing to see which input your instrument is on."),
        };
        changed
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let ready = !self.settings.input.is_empty() && !self.settings.output.is_empty();
        ui.horizontal(|ui| {
            if self.router.is_some() {
                if ui.add(egui::Button::new(egui::RichText::new("Stop").size(15.0)).min_size(vec2(132.0, 36.0))).clicked() {
                    self.stop();
                }
            } else {
                let label = egui::RichText::new("Start routing").size(15.0).strong().color(Color32::WHITE);
                let button = egui::Button::new(label).fill(START_GREEN).min_size(vec2(132.0, 36.0));
                if ui.add_enabled(ready, button).clicked() {
                    self.start();
                }
            }

            ui.vertical(|ui| match (&self.router, &self.error) {
                (Some(r), _) => {
                    let s = &r.stats;
                    let dropouts = s.underruns.load(Ordering::Relaxed) + s.overruns.load(Ordering::Relaxed);
                    ui.label(egui::RichText::new(format!("Routing:  {}", describe_mapping(&self.settings.sources))).strong());
                    if s.stream_errors.load(Ordering::Relaxed) > 0 {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            "A device stopped responding. Check the connection, then press Stop and Start.",
                        );
                    } else {
                        note(ui, format!("{} Hz, dropouts: {dropouts}. Keep this window open while you use the browser app.", r.info.sample_rate));
                    }
                }
                (None, Some(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Could not start: {e}"));
                }
                (None, None) if ready => {
                    ui.label(format!("Ready:  {}", describe_mapping(&self.settings.sources)));
                    note(ui, "Nothing reaches the browser until you start routing.");
                }
                (None, None) => {
                    note(ui, "Choose an audio interface and a virtual cable to begin.");
                }
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.update_meters();
        let mut remap = false;

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.label("Sends the inputs you choose from your audio interface into a virtual cable, where a browser app can record them.");
                ui.add_space(10.0);

                if !self.has_virtual_cable() {
                    self.setup_notice(ui);
                    ui.add_space(10.0);
                }

                // The browser channels start a little past the middle, leaving room
                // for the wires between the two columns.
                let out_x = (ui.available_width() - BROWSER_W) * 0.56;
                remap |= self.device_row(ui, out_x);
                if let Some(d) = self.input_device() {
                    if d.raw && d.channels != d.default_channels {
                        note(ui, format!(
                            "This interface has {} inputs. Windows lets other apps see only {}, which is why the browser needs the virtual cable.",
                            d.channels, d.default_channels
                        ));
                    }
                }
                ui.add_space(6.0);
                remap |= self.patch(ui, out_x);

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(10.0);
                self.controls(ui);

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.settings.start_on_launch, "Start routing when the app opens");
                    if ui.button("Refresh devices").clicked() {
                        self.refresh_devices();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.hyperlink_to("Setup guide and troubleshooting", GUIDE_URL);
                    });
                });
            });
        });

        // A change of device or wiring takes effect immediately while routing.
        if remap && self.router.is_some() {
            self.start();
        }
        if self.settings != self.saved {
            save_settings(&self.settings);
            self.saved = self.settings.clone();
        }
        if self.router.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Channel Router")
            .with_inner_size([840.0, 400.0])
            .with_min_inner_size([700.0, 340.0]),
        ..Default::default()
    };
    eframe::run_native("Channel Router", options, Box::new(|_cc| Ok(Box::new(App::new()))))
}

#[cfg(test)]
mod tests {
    use super::{capture_side_name, default_sources, describe_mapping, meter_fraction, toggle_wire};

    #[test]
    fn wiring_an_input_moves_it_and_clicking_again_removes_it() {
        let mut sources = [vec![2], vec![0, 1]];
        // Move In 2 from Ch 2 to Ch 1.
        toggle_wire(&mut sources, 1, 0);
        assert_eq!(sources, [vec![1, 2], vec![0]]);
        // Click the channel it is wired to: disconnect.
        toggle_wire(&mut sources, 1, 0);
        assert_eq!(sources, [vec![2], vec![0]]);
        // Connect an unused input.
        toggle_wire(&mut sources, 1, 1);
        assert_eq!(sources, [vec![2], vec![0, 1]]);
    }

    #[test]
    fn default_mapping_puts_instrument_first() {
        assert_eq!(default_sources(3), [vec![2], vec![0, 1]]);
        assert_eq!(default_sources(4), [vec![2], vec![0, 1]]);
        assert_eq!(default_sources(2), [vec![0], vec![1]]);
        assert_eq!(default_sources(1), [vec![0], vec![]]);
    }

    #[test]
    fn meter_spans_minus_sixty_to_zero_db() {
        assert_eq!(meter_fraction(1.0), 1.0);
        assert_eq!(meter_fraction(0.0), 0.0);
        assert!((meter_fraction(0.0316) - 0.5).abs() < 0.01);
    }

    #[test]
    fn names_the_recording_end_of_the_cable() {
        assert_eq!(capture_side_name("CABLE Input(VB-Audio Virtual Cable)"), "CABLE Output");
        assert_eq!(capture_side_name("BlackHole 2ch"), "BlackHole 2ch");
        assert_eq!(capture_side_name(""), "the virtual cable");
    }

    #[test]
    fn describes_the_mapping_in_words() {
        assert_eq!(describe_mapping(&[vec![2], vec![0, 1]]), "In 3 to Ch 1,  In 1 + In 2 to Ch 2");
        assert_eq!(describe_mapping(&[vec![0], vec![]]), "In 1 to Ch 1");
        assert_eq!(describe_mapping(&[vec![], vec![]]), "Nothing is connected yet");
    }
}
