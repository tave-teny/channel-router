//! The desktop app. It shows the signal path left to right: the audio device and its
//! inputs, the wires into the virtual cable, and what the other app has to select.
//!
//! On Windows the app lives in the notification area: closing the window hides it
//! and routing goes on. Elsewhere, closing the window quits.

// A GUI app should not open a console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use channel_router::engine::{self, DeviceInfo, RouteConfig};
use channel_router::service::{Service, State};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke};
use serde::{Deserialize, Serialize};

const WINDOW_TITLE: &str = "Channel Router";
const VB_CABLE_URL: &str = "https://vb-audio.com/Cable/";
const BLACKHOLE_URL: &str = "https://existential.audio/blackhole/";
const GUIDE_URL: &str = "https://github.com/tave-teny/channel-router/blob/main/docs/guide.md";
/// Passed when the app is started at login: begin hidden in the notification area.
const MINIMIZED_FLAG: &str = "--minimized";

/// The app's own dark theme. It does not follow the system theme.
mod theme {
    use eframe::egui::Color32;

    /// Window background.
    pub const GROUND: Color32 = Color32::from_rgb(0x1d, 0x1f, 0x23);
    /// Buttons, selectors and other raised controls.
    pub const SURFACE: Color32 = Color32::from_rgb(0x2a, 0x2d, 0x34);
    pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x34, 0x38, 0x41);
    /// The recessed patch area.
    pub const WELL: Color32 = Color32::from_rgb(0x14, 0x15, 0x18);
    /// The empty part of a level bar.
    pub const TROUGH: Color32 = Color32::from_rgb(0x2a, 0x2d, 0x34);
    pub const EDGE: Color32 = Color32::from_rgb(0x3a, 0x3e, 0x48);
    pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xea, 0xee);
    /// Secondary text: about 6:1 against the ground, 7:1 against the well.
    pub const MUTED: Color32 = Color32::from_rgb(0x9c, 0xa3, 0xaf);
    /// Unused connection points.
    pub const IDLE: Color32 = Color32::from_rgb(0x5b, 0x61, 0x6d);
    /// The one accent: levels, the running state and the main action.
    pub const GREEN: Color32 = Color32::from_rgb(0x3e, 0xcf, 0x8e);
    pub const ON_GREEN: Color32 = Color32::from_rgb(0x0c, 0x1f, 0x16);
    pub const RED: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
    pub const AMBER: Color32 = Color32::from_rgb(0xf2, 0xa9, 0x3b);
    pub const BLUE: Color32 = Color32::from_rgb(0x5a, 0xa9, 0xff);
}

/// What each output channel is for, in the order the receiving app sees them.
const OUTPUT_CHANNELS: [(&str, &str); 2] = [("Ch 1", "Instrument"), ("Ch 2", "Computer audio")];
/// Wire colors per output channel: amber for the instrument, blue for computer audio.
const WIRE_COLORS: [Color32; 2] = [theme::AMBER, theme::BLUE];

const ROW_HEIGHT: f32 = 36.0;
/// Height of the caption line at the top of the patch area.
const CAPTION_H: f32 = 26.0;
/// Height of the line that names the second device between the two groups of inputs.
const GROUP_H: f32 = 24.0;
/// Horizontal layout of the patch area, measured from its left edge.
const PAD: f32 = 16.0;
/// Both sides use the same measures, mirrored: a label at the outer edge, then the
/// level bar, then the connection point facing the middle.
const LABEL_W: f32 = 108.0;
const METER_W: f32 = 120.0;
const IN_METER_X: f32 = PAD + LABEL_W + 14.0;
/// Distance of a connection point from its own edge of the patch area.
const IN_DOT_X: f32 = IN_METER_X + METER_W + 22.0;

/// What is remembered between launches.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
struct Settings {
    input: String,
    /// An optional second input device. Its channels are numbered after the first's.
    #[serde(default)]
    input2: String,
    output: String,
    /// Zero-based input channels for output Ch 1 and Ch 2.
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

/// The name another app shows for the recording end of a virtual cable.
fn capture_side_name(playback_name: &str) -> String {
    if playback_name.to_lowercase().contains("cable input") {
        "CABLE Output".to_string()
    } else if playback_name.is_empty() {
        "the virtual cable".to_string()
    } else {
        playback_name.to_string()
    }
}

/// Connects `input` to output channel `ch`, or disconnects it if it is already wired
/// there. An input feeds one output channel at a time, so wiring it to one channel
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

/// Applies the app's theme to egui: colors, corner radii and spacing.
fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.global_style()).clone();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = theme::GROUND;
    v.window_fill = theme::SURFACE;
    v.extreme_bg_color = theme::WELL;
    v.faint_bg_color = theme::SURFACE;
    v.override_text_color = Some(theme::TEXT);
    v.hyperlink_color = theme::MUTED;
    v.warn_fg_color = theme::AMBER;
    v.error_fg_color = theme::RED;
    v.selection.bg_fill = theme::GREEN.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, theme::GREEN);

    let radius = egui::CornerRadius::same(6);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, theme::EDGE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, theme::TEXT);
    w.noninteractive.corner_radius = radius;
    for (state, fill) in [
        (&mut w.inactive, theme::SURFACE),
        (&mut w.hovered, theme::SURFACE_HOVER),
        (&mut w.active, theme::SURFACE_HOVER),
        (&mut w.open, theme::SURFACE_HOVER),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, theme::EDGE);
        state.fg_stroke = Stroke::new(1.0, theme::TEXT);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }

    style.spacing.item_spacing = vec2(10.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    ctx.set_global_style(style);
}

/// A label above a control: a direction word that carries the meaning ("From",
/// "To"), then what it refers to in the quieter color.
fn field_label(ui: &mut egui::Ui, direction: &str, what: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(egui::RichText::new(direction).size(13.5).strong().color(theme::TEXT));
        ui.label(egui::RichText::new(what).size(12.5).color(theme::MUTED));
    })
    .response
}

/// A filled arrowhead pointing right, with its tip at `tip`.
fn arrowhead(tip: Pos2, color: Color32) -> egui::Shape {
    egui::Shape::convex_polygon(
        vec![tip, tip + vec2(-10.0, -5.5), tip + vec2(-10.0, 5.5)],
        color,
        Stroke::NONE,
    )
}

/// Paints a horizontal level bar into `rect`. `level` is 0..1 on the -60..0 dB scale.
fn paint_meter(ui: &egui::Ui, rect: Rect, level: f32) {
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, theme::TROUGH);
    if level > 0.0 {
        let mut fill = rect;
        fill.set_width(rect.width() * level.clamp(0.0, 1.0));
        // Close to full scale means the signal is about to clip.
        let color = if level > 0.95 { theme::RED } else { theme::GREEN };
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

/// The notification-area icon, its menu, and showing and hiding the window.
#[cfg(windows)]
mod tray {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use eframe::egui;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOW};

    /// Shows or hides the app window through the operating system. The rest of the
    /// app keeps running either way.
    pub fn set_window_visible(visible: bool) {
        unsafe {
            let Ok(hwnd) = FindWindowW(None, &HSTRING::from(super::WINDOW_TITLE)) else { return };
            let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
            if visible {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    /// A green dot on a dark disc, drawn here so the app ships without image files.
    fn icon() -> Option<Icon> {
        const SIZE: i32 = 32;
        let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
                let d = (dx * dx + dy * dy).sqrt();
                let pixel: [u8; 4] = if d <= 7.0 {
                    [0x3e, 0xcf, 0x8e, 0xff]
                } else if d <= 14.5 {
                    [0x1d, 0x1f, 0x23, 0xff]
                } else {
                    [0, 0, 0, 0]
                };
                rgba.extend_from_slice(&pixel);
            }
        }
        Icon::from_rgba(rgba, SIZE as u32, SIZE as u32).ok()
    }

    /// Creates the icon. Clicking it opens the window; its menu opens the window or
    /// quits. `quit` is raised when the user chooses Quit.
    pub fn create(ctx: &egui::Context, quit: Arc<AtomicBool>) -> Option<TrayIcon> {
        let open = MenuItem::new("Open Channel Router", true, None);
        let exit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append(&open).ok()?;
        menu.append(&exit).ok()?;
        let (open_id, exit_id) = (open.id().clone(), exit.id().clone());

        let menu_ctx = ctx.clone();
        let on_menu: Arc<dyn Fn(MenuEvent) + Send + Sync> = Arc::new(move |event: MenuEvent| {
            if event.id == exit_id {
                quit.store(true, Ordering::Relaxed);
            }
            if event.id == open_id || event.id == exit_id {
                // Quitting also shows the window, so the app's own loop wakes up and
                // closes it.
                set_window_visible(true);
                menu_ctx.request_repaint();
            }
        });
        MenuEvent::set_event_handler(Some(on_menu));
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                set_window_visible(true);
                click_ctx.request_repaint();
            }
        }));

        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(super::WINDOW_TITLE)
            .with_icon(icon()?)
            .build()
            .ok()
    }
}

/// Starting the app when the user signs in to Windows.
#[cfg(windows)]
mod login {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "ChannelRouter";
    /// Keeps the registry tool from flashing a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> bool {
        Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    pub fn is_enabled() -> bool {
        reg(&["query", RUN_KEY, "/v", VALUE])
    }

    /// Adds or removes the sign-in entry. Returns whether it worked.
    pub fn set_enabled(enabled: bool) -> bool {
        if !enabled {
            return reg(&["delete", RUN_KEY, "/v", VALUE, "/f"]);
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let command = format!("\"{}\" {}", exe.display(), super::MINIMIZED_FLAG);
        reg(&["add", RUN_KEY, "/v", VALUE, "/t", "REG_SZ", "/d", &command, "/f"])
    }
}

struct App {
    settings: Settings,
    saved: Settings,
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
    service: Service,
    /// Smoothed meter values, 0..1.
    in_levels: Vec<f32>,
    out_levels: [f32; 2],
    /// The input the user clicked first while making a connection.
    armed: Option<usize>,
    /// Raised when the user chooses Quit in the notification-area menu.
    quit: Arc<AtomicBool>,
    /// The content height the window was last fitted to.
    fitted_height: f32,
    /// Frames left in which to hide the window, when started hidden at sign-in.
    hide_frames: u8,
    #[cfg(windows)]
    tray: Option<tray_icon::TrayIcon>,
    #[cfg(windows)]
    open_at_login: bool,
}

impl App {
    fn new(ctx: &egui::Context, start_hidden: bool) -> Self {
        apply_theme(ctx);
        let settings = load_settings();
        let repaint = ctx.clone();
        let quit = Arc::new(AtomicBool::new(false));
        let mut app = App {
            saved: settings.clone(),
            settings,
            inputs: vec![],
            outputs: vec![],
            service: Service::new(move || repaint.request_repaint()),
            in_levels: vec![],
            out_levels: [0.0; 2],
            armed: None,
            fitted_height: 0.0,
            // The window toolkit shows a new window by itself right after its first
            // frame, so hiding has to be repeated over the first few frames.
            hide_frames: if start_hidden { 3 } else { 0 },
            #[cfg(windows)]
            tray: tray::create(ctx, quit.clone()),
            #[cfg(windows)]
            open_at_login: login::is_enabled(),
            quit,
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
        // Debug builds can pretend no virtual cable is installed, to look at that state.
        if cfg!(debug_assertions) && std::env::var_os("CHANNEL_ROUTER_PRETEND_NO_CABLE").is_some() {
            self.outputs.retain(|d| !engine::is_virtual_cable(&d.name));
        }

        // Pick an installed virtual cable automatically: on first run, and when the
        // output chosen earlier is no longer there. A deliberate other choice stays.
        let missing = !self.outputs.iter().any(|d| d.name == self.settings.output);
        if self.settings.output.is_empty() || missing {
            if let Some(d) = self.outputs.iter().find(|d| engine::is_virtual_cable(&d.name)) {
                self.settings.output = d.name.clone();
            }
        }
    }

    fn input_device(&self) -> Option<&DeviceInfo> {
        self.inputs.iter().find(|d| d.name == self.settings.input)
    }

    fn second_device(&self) -> Option<&DeviceInfo> {
        self.inputs.iter().find(|d| !self.settings.input2.is_empty() && d.name == self.settings.input2)
    }

    /// Channel counts of the first and, if chosen, the second input device.
    fn channel_groups(&self) -> (usize, usize) {
        let first = self.input_device().map_or(0, |d| d.channels);
        // A second device only counts once there is a first one.
        let second = if first > 0 { self.second_device().map_or(0, |d| d.channels) } else { 0 };
        (first, second)
    }

    fn input_channels(&self) -> usize {
        let (first, second) = self.channel_groups();
        first + second
    }

    /// Unwires every input of the second device, whose channels come after `first`.
    fn unwire_second(&mut self, first: usize) {
        for list in self.settings.sources.iter_mut() {
            list.retain(|&c| c < first);
        }
    }

    /// Removes the wire of an input, wherever it goes.
    fn disconnect(&mut self, input: usize) {
        for list in self.settings.sources.iter_mut() {
            list.retain(|&c| c != input);
        }
        self.armed = None;
    }

    fn is_wired(&self, input: usize) -> bool {
        self.settings.sources.iter().any(|list| list.contains(&input))
    }

    /// True when the chosen output is still among the devices that were found.
    fn output_present(&self) -> bool {
        self.outputs.iter().any(|d| d.name == self.settings.output)
    }

    fn has_virtual_cable(&self) -> bool {
        self.outputs.iter().any(|d| engine::is_virtual_cable(&d.name))
    }

    /// Asks the background service for the route described by the settings. The
    /// service starts it as soon as the devices are there and brings it back after
    /// one was unplugged.
    fn start(&mut self) {
        let mut inputs = vec![self.settings.input.clone()];
        if !self.settings.input2.is_empty() {
            inputs.push(self.settings.input2.clone());
        }
        self.service.start(RouteConfig {
            inputs,
            output: self.settings.output.clone(),
            sources: self.settings.sources.clone(),
            sum: self.settings.sum,
            buffer_ms: 20.0,
            no_raw: false,
        });
    }

    fn stop(&mut self) {
        self.service.stop();
        self.in_levels.iter_mut().for_each(|v| *v = 0.0);
        self.out_levels = [0.0; 2];
    }

    /// Pulls fresh peaks from the audio threads and lets the meters fall back slowly.
    fn update_meters(&mut self, state: &State) {
        self.in_levels.resize(self.input_channels(), 0.0);
        let Some(running) = &state.running else {
            self.in_levels.iter_mut().for_each(|v| *v = (*v - 0.04).max(0.0));
            self.out_levels.iter_mut().for_each(|v| *v = (*v - 0.04).max(0.0));
            return;
        };
        for (c, level) in self.in_levels.iter_mut().enumerate() {
            *level = meter_fraction(running.stats.take_in_peak(c)).max(*level - 0.04);
        }
        for (c, level) in self.out_levels.iter_mut().enumerate() {
            *level = meter_fraction(running.stats.take_out_peak(c)).max(*level - 0.04);
        }
    }

    fn setup_notice(&mut self, ui: &mut egui::Ui) {
        let mut refresh = false;
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::AMBER))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new("Install a virtual cable first").strong());
                ui.horizontal_wrapped(|ui| {
                    if cfg!(target_os = "macos") {
                        ui.hyperlink_to(egui::RichText::new("Get BlackHole 2ch").color(theme::TEXT).underline(), BLACKHOLE_URL);
                    } else {
                        ui.hyperlink_to(egui::RichText::new("Get VB-CABLE (www.vb-cable.com)").color(theme::TEXT).underline(), VB_CABLE_URL);
                        ui.label(egui::RichText::new("VB-CABLE is a donationware, all participations are welcome.").color(theme::MUTED));
                    }
                });
                ui.horizontal(|ui| {
                    refresh = ui.button("I installed it").clicked();
                    ui.label(egui::RichText::new("Checks again for the virtual cable.").size(12.5).color(theme::MUTED));
                });
            });
        if refresh {
            self.refresh_devices();
        }
    }

    /// The device choices, in two equal halves like the two sides of the patch area
    /// below them.
    fn device_row(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let gap = 14.0;
        let half = (ui.available_width() - gap) / 2.0;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            ui.allocate_ui_with_layout(vec2(half, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.set_width(half);
                let label = field_label(ui, "From", "your audio device");
                if let Some(d) = self.input_device() {
                    if d.raw && d.channels != d.default_channels {
                        label.on_hover_text(format!(
                            "This device has {} inputs. Windows lets other apps see only {}.",
                            d.channels, d.default_channels
                        ));
                    }
                }
                egui::ComboBox::from_id_salt("input")
                    .width(half - 8.0)
                    .truncate()
                    .selected_text(if self.settings.input.is_empty() { "Choose..." } else { &self.settings.input })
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

                // Some interfaces show up as several devices, with the instrument on
                // one and the computer's sound on another. A second device covers that.
                let first = self.input_device().map_or(0, |d| d.channels);
                if self.settings.input2.is_empty() {
                    if first > 0 && ui.link(egui::RichText::new("Add a second device").size(12.5)).clicked() {
                        if let Some(d) = self.inputs.iter().find(|d| d.name != self.settings.input) {
                            self.settings.input2 = d.name.clone();
                            changed = true;
                        }
                    }
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("Remove").clicked() {
                            self.settings.input2.clear();
                            self.unwire_second(first);
                            self.armed = None;
                            changed = true;
                        }
                        let mut chosen = None;
                        egui::ComboBox::from_id_salt("input2")
                            .width(ui.available_width() - 8.0)
                            .truncate()
                            .selected_text(&self.settings.input2)
                            .show_ui(ui, |ui| {
                                for d in &self.inputs {
                                    let label = format!("{}  ({} inputs)", d.name, d.channels);
                                    if ui.selectable_label(self.settings.input2 == d.name, label).clicked() && self.settings.input2 != d.name {
                                        chosen = Some(d.name.clone());
                                    }
                                }
                            });
                        if let Some(name) = chosen {
                            self.settings.input2 = name;
                            self.unwire_second(first);
                            self.armed = None;
                            changed = true;
                        }
                    });
                }
            });

            // The destination is another app. The device that carries the sound there
            // is found automatically when a known one is installed, so most people
            // never have to open this list.
            ui.allocate_ui_with_layout(vec2(half, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.set_width(half);
                let present = self.output_present();
                let recommended = present && engine::is_virtual_cable(&self.settings.output);
                let selected = if self.settings.output.is_empty() {
                    "Choose...".to_string()
                } else if present {
                    self.settings.output.clone()
                } else {
                    format!("{}  (not found)", self.settings.output)
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new("To").size(13.5).strong().color(theme::TEXT));
                    ui.label(egui::RichText::new("another app, through").size(12.5).color(theme::MUTED));
                    if recommended {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("Recommended").size(12.5).color(theme::GREEN));
                        });
                    }
                });
                egui::ComboBox::from_id_salt("output")
                    .width(half - 8.0)
                    .truncate()
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        let mut pick = |ui: &mut egui::Ui, d: &DeviceInfo, label: String| {
                            if ui.selectable_label(self.settings.output == d.name, label).clicked() && self.settings.output != d.name {
                                self.settings.output = d.name.clone();
                                changed = true;
                            }
                        };
                        // Known virtual cables come first and are marked.
                        for d in self.outputs.iter().filter(|d| engine::is_virtual_cable(&d.name)) {
                            pick(ui, d, format!("{}   (recommended)", d.name));
                        }
                        ui.separator();
                        ui.label(egui::RichText::new("Other outputs play out loud").size(12.5).color(theme::MUTED));
                        for d in self.outputs.iter().filter(|d| !engine::is_virtual_cable(&d.name)) {
                            pick(ui, d, d.name.clone());
                        }
                    });
            });
        });

        if self.second_device().is_some() && !engine::same_hardware(&self.settings.input, &self.settings.input2) {
            ui.colored_label(theme::AMBER, "These are two separate devices. Their timing can drift apart over time.");
        }
        if self.output_present() && !engine::is_virtual_cable(&self.settings.output) {
            ui.colored_label(theme::AMBER, "This output plays out loud. Other apps cannot record from it.");
        }
        changed
    }

    /// The patch area: inputs on the left, output channels on the right, a wire for
    /// each connection. Click an input, then an output channel, to toggle a wire.
    fn patch(&mut self, ui: &mut egui::Ui) -> bool {
        let (first, second) = self.channel_groups();
        let channels = first + second;
        // The second device's inputs sit below a line that names the device.
        let group_gap = if second > 0 { GROUP_H } else { 0.0 };
        let block = channels.max(2) as f32 * ROW_HEIGHT + group_gap;
        let height = CAPTION_H + block + 16.0;
        let (rect, background) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        ui.painter().rect_filled(rect, 10.0, theme::WELL);

        let font = FontId::proportional(14.0);
        let small = FontId::proportional(12.5);
        if channels == 0 {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Choose your audio device", font, theme::MUTED);
            return false;
        }
        let mut changed = false;

        // Captions say which side is which: sound enters on the left and leaves on
        // the right.
        let caption_y = rect.top() + 6.0 + CAPTION_H / 2.0;
        ui.painter().text(pos2(rect.left() + PAD, caption_y), Align2::LEFT_CENTER, "Sound comes in", small.clone(), theme::MUTED);
        ui.painter().text(pos2(rect.right() - PAD, caption_y), Align2::RIGHT_CENTER, "Sound goes out", small.clone(), theme::MUTED);

        let top = rect.top() + 6.0 + CAPTION_H;
        let in_y = |c: usize| top + ROW_HEIGHT * (c as f32 + 0.5) + if c >= first { group_gap } else { 0.0 };
        // Center the two output channels against the block of inputs.
        let out_top = top + (block - 2.0 * ROW_HEIGHT) / 2.0;
        let out_y = |ch: usize| out_top + ROW_HEIGHT * (ch as f32 + 0.5);
        let in_dot = |c: usize| pos2(rect.left() + IN_DOT_X, in_y(c));
        let out_dot = |ch: usize| pos2(rect.right() - IN_DOT_X, out_y(ch));
        let connected_to = |sources: &[Vec<usize>; 2], c: usize| -> Option<usize> {
            (0..2).find(|&ch| sources[ch].contains(&c))
        };
        if second > 0 {
            let y = top + first as f32 * ROW_HEIGHT + GROUP_H / 2.0;
            let area = Rect::from_min_max(pos2(rect.left() + PAD, y - GROUP_H / 2.0), pos2(rect.left() + IN_DOT_X - 14.0, y + GROUP_H / 2.0));
            ui.painter().with_clip_rect(area).text(area.left_center(), Align2::LEFT_CENTER, &self.settings.input2, small.clone(), theme::MUTED);
        }

        // Wires first, so the dots sit on top of them.
        for ch in 0..2 {
            for &c in &self.settings.sources[ch] {
                if c < channels {
                    ui.painter().add(wire(in_dot(c), out_dot(ch) - vec2(8.0, 0.0), Stroke::new(2.5, WIRE_COLORS[ch])));
                }
            }
        }
        // While an input is selected, show where a click would connect it.
        if let Some(c) = self.armed {
            for ch in 0..2 {
                if !self.settings.sources[ch].contains(&c) {
                    ui.painter().add(wire(in_dot(c), out_dot(ch) - vec2(8.0, 0.0), Stroke::new(1.0, theme::IDLE)));
                }
            }
        }

        // Inputs: label, meter, connection dot.
        for c in 0..channels {
            let y = in_y(c);
            let target = connected_to(&self.settings.sources, c);
            let hit = Rect::from_min_max(pos2(rect.left() + 6.0, y - ROW_HEIGHT / 2.0), pos2(rect.left() + IN_DOT_X + 14.0, y + ROW_HEIGHT / 2.0));
            let response = ui
                .interact(hit, ui.scope_id().with(("in", c)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.armed = if self.armed == Some(c) { None } else { Some(c) };
            }
            // A right-click removes the wire at once.
            if response.secondary_clicked() && target.is_some() {
                self.disconnect(c);
                changed = true;
            }
            let target = connected_to(&self.settings.sources, c);
            let armed = self.armed == Some(c);
            if armed || response.hovered() {
                ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, theme::SURFACE);
            }
            ui.painter().text(
                pos2(rect.left() + PAD, y),
                Align2::LEFT_CENTER,
                format!("In {}", c + 1),
                font.clone(),
                if target.is_some() || armed { theme::TEXT } else { theme::MUTED },
            );
            let meter = Rect::from_min_size(pos2(rect.left() + IN_METER_X, y - 3.0), vec2(METER_W, 6.0));
            paint_meter(ui, meter, self.in_levels.get(c).copied().unwrap_or(0.0));

            let dot = in_dot(c);
            match target {
                Some(ch) => ui.painter().circle_filled(dot, 6.0, WIRE_COLORS[ch]),
                None => ui.painter().circle_stroke(dot, 5.5, Stroke::new(1.5, theme::IDLE)),
            };
            if armed {
                ui.painter().circle_stroke(dot, 10.0, Stroke::new(2.0, theme::TEXT));
            }
        }

        // Output channels, mirrored: arrowhead, meter, then the name at the edge.
        let right = rect.right() - 6.0;
        for ch in 0..2 {
            let y = out_y(ch);
            let dot = out_dot(ch);
            let hit = Rect::from_min_max(pos2(dot.x - 14.0, y - ROW_HEIGHT / 2.0), pos2(right, y + ROW_HEIGHT / 2.0));
            let mut response = ui.interact(hit, ui.scope_id().with(("out", ch)), Sense::click());
            if self.armed.is_some() {
                response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.hovered() {
                    ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, theme::SURFACE);
                }
            }
            if response.clicked() {
                if let Some(c) = self.armed.take() {
                    toggle_wire(&mut self.settings.sources, c, ch);
                    changed = true;
                }
            }

            // The wire ends in an arrowhead: sound flows into the output channel.
            let color = if self.settings.sources[ch].is_empty() { theme::IDLE } else { WIRE_COLORS[ch] };
            ui.painter().add(arrowhead(dot + vec2(4.0, 0.0), color));
            let (name, purpose) = OUTPUT_CHANNELS[ch];
            let edge = rect.right() - PAD;
            ui.painter().text(pos2(edge, y - 7.0), Align2::RIGHT_CENTER, purpose, font.clone(), theme::TEXT);
            ui.painter().text(pos2(edge, y + 9.0), Align2::RIGHT_CENTER, name, small.clone(), theme::MUTED);
            let meter = Rect::from_min_size(pos2(dot.x + 22.0, y - 3.0), vec2(METER_W, 6.0));
            paint_meter(ui, meter, self.out_levels[ch]);
        }

        // A click on empty space cancels a half-made connection.
        if background.clicked() {
            self.armed = None;
        }
        changed
    }

    /// One short line under the patch area: how to rewire on the left, and what to
    /// select in the receiving app on the right.
    fn hint(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let text = match self.armed {
            Some(c) => format!("In {} selected. Click a channel to connect it.", c + 1),
            None if self.input_channels() > 0 => "Click an input, then a channel, to connect. Right-click an input to remove its wire.".to_string(),
            None => String::new(),
        };
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(text).size(12.5).color(theme::MUTED));
            // The selected input's wire can be removed right here.
            if let Some(c) = self.armed.filter(|&c| self.is_wired(c)) {
                if ui.small_button("Remove wire").clicked() {
                    self.disconnect(c);
                    changed = true;
                }
            }
            // The last hop happens in whichever app records the sound, so say it where
            // the output ends.
            if self.output_present() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new(capture_side_name(&self.settings.output)).size(13.5).strong());
                    ui.label(egui::RichText::new("In the other app, select").size(12.5).color(theme::MUTED));
                });
            }
        });
        changed
    }

    fn controls(&mut self, ui: &mut egui::Ui, state: &State) {
        let ready = !self.settings.input.is_empty() && !self.settings.output.is_empty();
        ui.horizontal(|ui| {
            let size = vec2(124.0, 36.0);
            if state.wanted {
                if ui.add(egui::Button::new(egui::RichText::new("Stop").size(15.0)).min_size(size)).clicked() {
                    self.stop();
                }
            } else {
                let label = egui::RichText::new("Start").size(15.0).strong().color(theme::ON_GREEN);
                let button = egui::Button::new(label).fill(theme::GREEN).stroke(Stroke::NONE).min_size(size);
                if ui.add_enabled(ready, button).clicked() {
                    self.start();
                }
            }

            // State: a dot and a few words.
            let (dot, text, color) = match (&state.running, state.wanted) {
                (Some(r), _) => {
                    let s = &r.stats;
                    let dropouts = s.underruns.load(Ordering::Relaxed) + s.overruns.load(Ordering::Relaxed);
                    let extra = if dropouts > 3 { format!("  ·  {dropouts} dropouts") } else { String::new() };
                    (theme::GREEN, format!("Routing{extra}"), theme::TEXT)
                }
                // Wanted but not up: the service keeps trying, so say what it waits for.
                (None, true) => (theme::AMBER, "Waiting for the device".to_string(), theme::AMBER),
                (None, false) => (theme::IDLE, "Stopped".to_string(), theme::MUTED),
            };
            let (dot_rect, _) = ui.allocate_exact_size(vec2(10.0, 36.0), Sense::hover());
            ui.painter().circle_filled(dot_rect.center(), 4.5, dot);
            let status = ui.label(egui::RichText::new(text).color(color));
            if let (None, true, Some(reason)) = (&state.running, state.wanted, &state.error) {
                status.on_hover_text(reason);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.hyperlink_to("Help", GUIDE_URL);
                if ui.button("Refresh").on_hover_text("Look for devices again").clicked() {
                    self.refresh_devices();
                }
                #[cfg(windows)]
                if ui
                    .checkbox(&mut self.open_at_login, "Open at sign-in")
                    .on_hover_text("Start hidden in the notification area when you sign in to Windows")
                    .changed()
                {
                    if login::set_enabled(self.open_at_login) {
                        // Opening at sign-in is only useful if routing starts too.
                        self.settings.start_on_launch |= self.open_at_login;
                    } else {
                        self.open_at_login = !self.open_at_login;
                    }
                }
                ui.checkbox(&mut self.settings.start_on_launch, "Start when opened");
            });
        });
        // The reason for waiting, in words, when there is one.
        if let (None, true, Some(reason)) = (&state.running, state.wanted, &state.error) {
            ui.label(egui::RichText::new(reason).size(12.5).color(theme::MUTED));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Started at sign-in: go straight to the notification area.
        #[cfg(windows)]
        if self.hide_frames > 0 && self.tray.is_some() {
            self.hide_frames -= 1;
            tray::set_window_visible(false);
            ctx.request_repaint();
        }

        // Delete removes the wire of the selected input.
        let mut key_remap = false;
        if let Some(c) = self.armed {
            if ctx.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
                self.disconnect(c);
                key_remap = true;
            }
        }

        // Closing the window hides it; the notification-area menu quits.
        #[cfg(windows)]
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() && !self.quit.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::set_window_visible(false);
        }
        if self.quit.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let state = self.service.state();
        self.update_meters(&state);
        let mut remap = key_remap;

        let panel = egui::Frame::new().fill(theme::GROUND).inner_margin(egui::Margin::symmetric(18, 16));
        egui::CentralPanel::default().frame(panel).show(ui, |ui| {
            let scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if !self.has_virtual_cable() {
                    self.setup_notice(ui);
                    ui.add_space(8.0);
                }
                remap |= self.device_row(ui);
                ui.add_space(4.0);
                remap |= self.patch(ui);
                remap |= self.hint(ui);
                ui.add_space(8.0);
                self.controls(ui, &state);
            });
            // Grow or shrink the window to its content, so nothing important ends up
            // below the fold when a notice or a second device adds rows.
            let needed = (scroll.content_size.y + 34.0).clamp(300.0, 760.0);
            if (needed - self.fitted_height).abs() > 1.0 {
                self.fitted_height = needed;
                let width = ctx.content_rect().width();
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(width, needed)));
            }
        });

        // A change of device or wiring takes effect immediately while routing.
        if remap && state.wanted {
            self.start();
        }
        if self.settings != self.saved {
            save_settings(&self.settings);
            self.saved = self.settings.clone();
        }
        // Meters need frequent redraws; waiting only needs an occasional look.
        if state.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if state.wanted {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}

fn main() -> eframe::Result {
    // At sign-in the app starts hidden; its notification-area icon opens the window.
    let minimized = cfg!(windows) && std::env::args().any(|a| a == MINIMIZED_FLAG);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([800.0, 392.0])
            .with_min_inner_size([720.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(WINDOW_TITLE, options, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, minimized)))))
}

#[cfg(test)]
mod tests {
    use super::{capture_side_name, default_sources, meter_fraction, toggle_wire};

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
}
