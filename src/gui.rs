//! The desktop app. It shows the signal path left to right: the audio device and its
//! inputs, the wires into the virtual cable, and what the other app has to select.
//! The devices are chosen right there, in selectors that head each side.
//!
//! On Windows the app lives in the notification area: closing the window hides it
//! and routing goes on. Elsewhere, closing the window quits.
//!
//! On macOS the app brings its own virtual device, "Channel Router". It exists while
//! the app is open, unless the user turns it off, and is the output the app prefers.

// A GUI app should not open a console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use channel_router::engine::{self, DeviceInfo, RouteConfig};
use channel_router::own_device;
use channel_router::service::{Service, State};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke};
use serde::{Deserialize, Serialize};

const WINDOW_TITLE: &str = "Channel Router";
const VB_CABLE_URL: &str = "https://vb-audio.com/Cable/";
const BLACKHOLE_URL: &str = "https://existential.audio/blackhole/";
const RELEASES_URL: &str = "https://github.com/tave-teny/channel-router/releases/latest";
/// What Help opens: how to use the app. Someone who can press Help has it installed, so
/// this is not the setup guide.
const HELP_URL: &str = "https://github.com/tave-teny/channel-router/blob/main/docs/using.md";
/// Passed when the app is started at login: begin hidden in the notification area.
const MINIMIZED_FLAG: &str = "--minimized";
/// How long the app waits before it switches routing on by itself after opening, so
/// the user sees it coming and can stop it.
const RESUME_DELAY: Duration = Duration::from_secs(3);
/// What to do when the app is already running, instead of asking. Windows only.
/// `--replace` closes the running copy and starts; `--exit-if-running` ends quietly.
const REPLACE_FLAG: &str = "--replace";
const EXIT_IF_RUNNING_FLAG: &str = "--exit-if-running";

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
    /// The one accent: levels and the running state.
    pub const GREEN: Color32 = Color32::from_rgb(0x3e, 0xcf, 0x8e);
    pub const RED: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
    pub const AMBER: Color32 = Color32::from_rgb(0xf2, 0xa9, 0x3b);
    pub const BLUE: Color32 = Color32::from_rgb(0x5a, 0xa9, 0xff);
    pub const PINK: Color32 = Color32::from_rgb(0xf4, 0x7f, 0xc0);
    pub const TEAL: Color32 = Color32::from_rgb(0x4f, 0xd1, 0xc5);
    pub const VIOLET: Color32 = Color32::from_rgb(0xb3, 0x93, 0xff);
    pub const LIME: Color32 = Color32::from_rgb(0xc2, 0xdc, 0x5a);
}

/// Wire colors per output channel, so crossing wires stay easy to follow. Past the
/// last color they repeat; the channel names still tell the wires apart.
const WIRE_COLORS: [Color32; 6] = [theme::AMBER, theme::BLUE, theme::PINK, theme::TEAL, theme::VIOLET, theme::LIME];
const MAX_OUTPUT_CHANNELS: usize = 16;

/// On macOS any of these block sizes can be asked for. On Windows the output device
/// decides which sizes it accepts, and most accept only one; see `block_options`.
const BLOCK_SIZE_OPTION: bool = cfg!(target_os = "macos");
/// Block sizes on offer, in frames.
const BLOCK_SIZES: [u32; 6] = [32, 64, 128, 256, 512, 1024];
/// At 48 kHz this gives about 12 ms from the audio device to the other app.
const DEFAULT_BLOCK: u32 = 64;
/// Sizes offered on Windows, as far as the output device accepts them.
const WINDOWS_BLOCK_SIZES: [u32; 5] = [128, 192, 256, 384, 480];
/// The Windows default: clearly less delay than the system's 480, with room to spare.
const WINDOWS_DEFAULT_BLOCK: u32 = 256;

/// The block sizes to offer for an output device that accepts `range` (smallest and
/// largest, in frames), and which one to use when nothing valid was chosen yet.
fn windows_block_options(range: Option<(u32, u32)>) -> Vec<u32> {
    let Some((min, max)) = range else { return vec![] };
    let mut sizes: Vec<u32> = WINDOWS_BLOCK_SIZES.iter().copied().filter(|s| (min..=max).contains(s)).collect();
    // Always include the ends of the range, so the device's own limits can be chosen.
    for edge in [min, max] {
        if !sizes.contains(&edge) {
            sizes.push(edge);
        }
    }
    sizes.sort_unstable();
    sizes
}

const ROW_HEIGHT: f32 = 36.0;
/// Height of the line of labels at the top of the patch area.
const CAPTION_H: f32 = 26.0;
/// Height of the line with the device selectors, below the labels.
const SELECT_H: f32 = 40.0;
/// Height of the line with the second device's selector, between the groups of inputs.
const SELECT2_H: f32 = 44.0;
/// Height of the line with the link that adds a second device.
const LINK_H: f32 = 26.0;
/// Height of the two lines below the output channels that say what to select in the
/// other app.
const NEXT_STEP_H: f32 = 48.0;
/// Horizontal layout of the patch area, measured from its left edge.
const PAD: f32 = 16.0;
/// Both sides use the same measures, mirrored: a label at the outer edge, then the
/// level bar, then the connection point facing the middle.
const LABEL_W: f32 = 108.0;
const METER_W: f32 = 120.0;
const IN_METER_X: f32 = PAD + LABEL_W + 14.0;
/// Distance of a connection point from its own edge of the patch area.
const IN_DOT_X: f32 = IN_METER_X + METER_W + 22.0;
/// Width of a device selector: from the edge to just past the level bar.
const SELECT_W: f32 = IN_METER_X + METER_W - PAD;

/// What is remembered about one route between launches.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct RouteSettings {
    input: String,
    /// An optional second input device. Its channels are numbered after the first's.
    #[serde(default)]
    input2: String,
    output: String,
    /// Zero-based input channels for output Ch 1 and Ch 2. Earlier versions read a
    /// settings file only when this holds exactly two lists, so further channels are
    /// kept apart, in `more_sources`.
    sources: [Vec<usize>; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more_sources: Vec<Vec<usize>>,
    sum: bool,
    /// Whether routing was on when the app was last used. It opens the same way.
    ///
    /// It is stored under the name earlier versions used for "start when opened",
    /// which meant much the same. Those versions refuse a settings file without that
    /// name and then overwrite it with defaults, so going back to one, or running one
    /// beside this version, would lose the user's choices.
    #[serde(default, rename = "start_on_launch")]
    routing_on: bool,
    /// The output routing was last switched on with. If the output is another one
    /// when the app opens, routing waits for the user to look and switch it on.
    #[serde(default)]
    routed_output: String,
    /// True when the app chose the output by itself. It may then move on to a better
    /// one; an output the user picked stays.
    #[serde(default)]
    output_auto: bool,
    /// Block size asked of the devices, in frames, where it can be chosen.
    #[serde(default = "default_block")]
    block_frames: u32,
}

fn default_block() -> u32 {
    DEFAULT_BLOCK
}

impl Default for RouteSettings {
    fn default() -> Self {
        RouteSettings {
            input: String::new(),
            input2: String::new(),
            output: String::new(),
            sources: [vec![], vec![]],
            more_sources: vec![],
            sum: false,
            // Off until the user has chosen the devices and switched it on once.
            routing_on: false,
            routed_output: String::new(),
            output_auto: false,
            block_frames: DEFAULT_BLOCK,
        }
    }
}

impl RouteSettings {
    fn wires(&self) -> Vec<Vec<usize>> {
        self.sources.iter().chain(&self.more_sources).cloned().collect()
    }

    fn set_wires(&mut self, mut wires: Vec<Vec<usize>>) {
        while wires.len() > 2 && wires.last().is_some_and(Vec::is_empty) {
            wires.pop();
        }
        wires.resize(wires.len().max(2), vec![]);
        let more = wires.split_off(2);
        self.sources = [wires[0].clone(), wires[1].clone()];
        self.more_sources = more;
    }
}

/// What is remembered between launches. The first route's fields sit at the top
/// level, where earlier versions, which knew one route only, look for them.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
struct Settings {
    #[serde(flatten)]
    first: RouteSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more_routes: Vec<RouteSettings>,
    /// The user turned off the app's own virtual device (macOS).
    #[serde(default)]
    own_device_off: bool,
    #[serde(default)]
    update_check_off: bool,
}

impl Settings {
    fn routes(&self) -> Vec<RouteSettings> {
        std::iter::once(&self.first).chain(&self.more_routes).cloned().collect()
    }
}

fn settings_path() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        if let Some(dir) = std::env::var_os("CHANNEL_ROUTER_CONFIG_DIR") {
            return Some(PathBuf::from(dir).join("settings.json"));
        }
    }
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
fn default_sources(channels: usize) -> Vec<Vec<usize>> {
    match channels {
        0 => vec![vec![], vec![]],
        1 => vec![vec![0], vec![]],
        2 => vec![vec![0], vec![1]],
        _ => vec![vec![2], vec![0, 1]],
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
/// removes it from the others.
fn toggle_wire(sources: &mut Vec<Vec<usize>>, input: usize, ch: usize) {
    if sources.len() <= ch {
        sources.resize(ch + 1, vec![]);
    }
    if sources[ch].contains(&input) {
        sources[ch].retain(|&x| x != input);
    } else {
        for list in sources.iter_mut() {
            list.retain(|&x| x != input);
        }
        sources[ch].push(input);
        sources[ch].sort_unstable();
    }
}

fn wire_hue(ch: usize) -> Color32 {
    WIRE_COLORS[ch % WIRE_COLORS.len()]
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

/// Lays out ordinary controls in a fixed spot, without moving the surrounding layout.
fn place<R>(ui: &mut egui::Ui, spot: egui::UiBuilder, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut child = ui.new_child(spot);
    add(&mut child)
}

/// A check mark, drawn here so it looks the same on every system. It stands for
/// "recommended"; give it that as hover text.
fn check_mark(ui: &mut egui::Ui, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    let c = rect.center();
    let points = vec![c + vec2(-5.5, 0.5), c + vec2(-1.5, 4.5), c + vec2(5.5, -4.0)];
    ui.painter().add(egui::Shape::line(points, Stroke::new(2.0, color)));
    response
}

/// An amber warning triangle centered on `center`. Give it the warning as hover text.
fn caution_mark(ui: &mut egui::Ui) -> egui::Response {
    let (spot, response) = ui.allocate_exact_size(vec2(22.0, 24.0), Sense::hover());
    let center = spot.center();
    let points = vec![center + vec2(0.0, -9.0), center + vec2(10.0, 8.0), center + vec2(-10.0, 8.0)];
    ui.painter().add(egui::Shape::convex_polygon(points, theme::AMBER, Stroke::NONE));
    ui.painter().line_segment([center + vec2(0.0, -3.0), center + vec2(0.0, 2.5)], Stroke::new(2.0, theme::WELL));
    ui.painter().circle_filled(center + vec2(0.0, 5.2), 1.2, theme::WELL);
    response
}

/// True when both input devices have a wire: the first one's inputs come before
/// `first`, the second one's from there up to `channels`.
fn drifts(sources: &[Vec<usize>], first: usize, channels: usize) -> bool {
    let wired = |range: std::ops::Range<usize>| sources.iter().flatten().any(|c| range.contains(c));
    wired(0..first) && wired(first..channels)
}

/// A square button with a cross, for taking something away.
fn remove_button(ui: &mut egui::Ui, what: &str) -> egui::Response {
    let side = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, what));
    let fill = if response.hovered() { theme::SURFACE_HOVER } else { theme::SURFACE };
    ui.painter().rect(rect, 6.0, fill, Stroke::new(1.0, theme::EDGE), egui::StrokeKind::Inside);
    let (c, r) = (rect.center(), 4.5);
    let stroke = Stroke::new(1.6, theme::TEXT);
    ui.painter().line_segment([c + vec2(-r, -r), c + vec2(r, r)], stroke);
    ui.painter().line_segment([c + vec2(-r, r), c + vec2(r, -r)], stroke);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(what)
}

fn route_summary(r: &RouteSettings) -> String {
    let mut inputs: Vec<&str> = [r.input.as_str(), r.input2.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    if inputs.is_empty() {
        inputs.push("No input chosen");
    }
    let output = if r.output.is_empty() { "no output chosen" } else { &r.output };
    format!("{}\nto {output}", inputs.join(" + "))
}

fn route_tab(ui: &mut egui::Ui, selected: bool, name: &str, dot: Color32, note: Option<&str>) -> egui::Response {
    let text = if selected { theme::TEXT } else { theme::MUTED };
    let name_galley = ui.painter().layout_no_wrap(name.to_string(), FontId::proportional(14.0), text);
    let note_galley = note.map(|n| ui.painter().layout_no_wrap(n.to_string(), FontId::proportional(12.5), theme::MUTED));
    let (pad, dot_r, gap) = (12.0, 4.0, 8.0);
    let note_width = note_galley.as_ref().map_or(0.0, |g| 6.0 + g.size().x);
    let width = pad + dot_r * 2.0 + gap + name_galley.size().x + note_width + pad;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, name));
    let painter = ui.painter();
    if selected {
        painter.rect(rect, 8.0, theme::SURFACE, Stroke::new(1.0, theme::EDGE), egui::StrokeKind::Inside);
    } else if response.hovered() {
        painter.rect_filled(rect, 8.0, theme::SURFACE_HOVER.gamma_multiply(0.6));
    }
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), 10.0, Stroke::new(1.5, theme::TEXT), egui::StrokeKind::Outside);
    }
    let mid = rect.center().y;
    let mut x = rect.left() + pad;
    painter.circle_filled(pos2(x + dot_r, mid), dot_r, dot);
    x += dot_r * 2.0 + gap;
    let name_width = name_galley.size().x;
    painter.galley(pos2(x, mid - name_galley.size().y / 2.0), name_galley, text);
    x += name_width + 6.0;
    if let Some(g) = note_galley {
        painter.galley(pos2(x, mid - g.size().y / 2.0), g, theme::MUTED);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn add_tab(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Add a route"));
    if response.hovered() {
        ui.painter().rect_filled(rect, 8.0, theme::SURFACE_HOVER.gamma_multiply(0.6));
    }
    let (c, r) = (rect.center(), 6.0);
    let stroke = Stroke::new(1.6, if response.hovered() { theme::TEXT } else { theme::MUTED });
    ui.painter().line_segment([c + vec2(-r, 0.0), c + vec2(r, 0.0)], stroke);
    ui.painter().line_segment([c + vec2(0.0, -r), c + vec2(0.0, r)], stroke);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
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

/// An on/off switch, drawn by hand so it matches the theme. `track` is its color when
/// on. It answers to the mouse, to Space and Enter when focused, and to screen readers.
fn switch(ui: &mut egui::Ui, on: bool, enabled: bool, track: Color32) -> egui::Response {
    let size = vec2(46.0, 26.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(size.x, 36.0), sense);
    let rect = Rect::from_center_size(rect.center(), size);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, on, "Routing"));
    let t = ui.ctx().animate_bool_with_time(response.id, on, 0.12);
    let off = if response.hovered() && enabled { theme::SURFACE_HOVER } else { theme::SURFACE };
    let fill = lerp_color(off, track, t);
    let painter = ui.painter();
    painter.rect_filled(rect, size.y / 2.0, fill);
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), size.y / 2.0 + 2.0, Stroke::new(1.5, theme::TEXT), egui::StrokeKind::Outside);
    }
    let knob_x = egui::lerp((rect.left() + 13.0)..=(rect.right() - 13.0), t);
    let knob = if enabled { theme::TEXT } else { theme::MUTED };
    painter.circle_filled(pos2(knob_x, rect.center().y), 9.0, knob);
    response.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default })
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// What Windows adds when the app is started while it is already running: asking the
/// user, and closing the running copy in an orderly way. Telling whether a copy is
/// running is `claim_instance`, the same on every system.
#[cfg(windows)]
mod single_instance {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use eframe::egui;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::{
        CreateEventW, OpenEventW, OpenProcess, SetEvent, TerminateProcess, WaitForSingleObject, EVENT_MODIFY_STATE,
        INFINITE, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, MessageBoxW, IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO,
    };

    const QUIT_EVENT: PCWSTR = w!("Local\\ChannelRouter.Quit");

    /// Asks whether to close the running copy and start again. False keeps it.
    pub fn ask_to_replace() -> bool {
        let text = HSTRING::from(
            "Channel Router is already running.\n\nClose it and start again?\n\n\
             Yes: close the running one and start a new one\n\
             No: keep it and show its window",
        );
        let answer = unsafe {
            MessageBoxW(None, &text, &HSTRING::from(super::WINDOW_TITLE), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND)
        };
        answer == IDYES
    }

    /// Lets a later copy ask this one to quit, the same way its Quit menu does, so it
    /// ends in an orderly way and takes its notification-area icon with it.
    pub fn listen_for_quit(ctx: &egui::Context, quit: Arc<AtomicBool>) {
        let Ok(event) = (unsafe { CreateEventW(None, false, false, QUIT_EVENT) }) else { return };
        let (ctx, event) = (ctx.clone(), event.0 as isize);
        std::thread::spawn(move || {
            unsafe { WaitForSingleObject(HANDLE(event as _), INFINITE) };
            quit.store(true, Ordering::Relaxed);
            // A hidden window does not redraw, so show it to let the app's loop see `quit`.
            super::tray::set_window_visible(true);
            ctx.request_repaint();
        });
    }

    /// Closes the running copy. It is asked to quit first, the way its own menu does;
    /// a copy that has not gone after a few seconds, such as one that does not know
    /// the request, is ended by force.
    pub fn end_running() {
        unsafe {
            // Found through its window, before it is asked to go.
            let mut pid = 0;
            if let Ok(hwnd) = FindWindowW(None, &HSTRING::from(super::WINDOW_TITLE)) {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            let process = match pid {
                0 => None,
                pid if pid == std::process::id() => None,
                pid => OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid).ok(),
            };
            let asked = match OpenEventW(EVENT_MODIFY_STATE, false, QUIT_EVENT) {
                Ok(event) => {
                    let _ = SetEvent(event);
                    let _ = CloseHandle(event);
                    true
                }
                Err(_) => false,
            };
            if let Some(process) = process {
                let patience = if asked { Duration::from_secs(4) } else { Duration::ZERO };
                if WaitForSingleObject(process, patience.as_millis() as u32).0 != 0 {
                    let _ = TerminateProcess(process, 0);
                }
                let _ = CloseHandle(process);
            }
        }
    }
}

/// What macOS adds when the app is started while it is already running, and how a
/// later copy talks to the running one. The running copy listens on a socket next to
/// the settings; a later copy asks it to show its window or to quit. Telling whether
/// a copy is running is `claim_instance`, the same on every system.
#[cfg(target_os = "macos")]
mod single_instance {
    use std::ffi::c_void;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use eframe::egui;

    fn socket_path() -> Option<PathBuf> {
        super::settings_path().map(|p| p.with_file_name("instance.sock"))
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    }

    /// Runs `work` on the main thread, where the window system has to be used.
    fn on_main_thread(work: impl FnOnce() + Send + 'static) {
        extern "C" fn run(context: *mut c_void) {
            let work = unsafe { Box::from_raw(context.cast::<Box<dyn FnOnce() + Send>>()) };
            work();
        }
        let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(work));
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(boxed).cast(), run) };
    }

    /// Asks whether to close the running copy and start again. False keeps it.
    pub fn ask_to_replace() -> bool {
        let script = "display dialog \"Channel Router is already running.\" & return & return & \
                      \"Close it and start again, or keep it and show its window?\" \
                      with title \"Channel Router\" buttons {\"Close and Start Again\", \"Keep It\"} \
                      default button \"Keep It\"";
        std::process::Command::new("/usr/bin/osascript")
            .args(["-e", script])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("Close and Start Again"))
    }

    /// Lets a later copy ask this one to show its window or to quit. Quitting goes the
    /// same way as the Quit in the app's own menu, so the app ends in an orderly way.
    pub fn listen(ctx: &egui::Context, quit: Arc<AtomicBool>) {
        let Some(path) = socket_path() else { return };
        // This copy holds the lock, so a socket left there belongs to nobody.
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = UnixListener::bind(&path) else { return };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let mut request = String::new();
                let _ = stream.read_to_string(&mut request);
                if request.trim() == "quit" {
                    quit.store(true, Ordering::Relaxed);
                }
                // Either way the window comes up: to be seen, or so that the app's
                // loop runs and sees `quit`.
                let ctx = ctx.clone();
                on_main_thread(move || {
                    super::tray::set_window_visible(true);
                    ctx.request_repaint();
                });
            }
        });
    }

    /// Sends a request to the running copy. False if it is not listening.
    pub fn request(what: &str) -> bool {
        let Some(path) = socket_path() else { return false };
        UnixStream::connect(path).and_then(|mut s| s.write_all(what.as_bytes())).is_ok()
    }

    /// Closes the running copy: asks it to quit, and after a few seconds ends it by
    /// force. `note` is what that copy wrote into the lock file; its second line is
    /// the process ID.
    pub fn end_running(note: &str) {
        let asked = request("quit");
        let Some(pid) = note.lines().nth(1).and_then(|l| l.trim().parse::<u32>().ok()) else { return };
        let alive = || std::process::Command::new("/bin/kill").args(["-0", &pid.to_string()]).output().is_ok_and(|o| o.status.success());
        let mut waited = Duration::ZERO;
        while asked && alive() && waited < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(100));
            waited += Duration::from_millis(100);
        }
        if alive() {
            let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
        }
    }
}

/// The menu bar icon, its menu, and showing and hiding the window.
#[cfg(target_os = "macos")]
mod tray {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use eframe::egui;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    /// Shows or hides the app window. Hidden, the app also leaves the Dock, so the
    /// menu bar icon is the one place to find it; the rest of the app keeps running.
    /// Has to be called on the main thread.
    pub fn set_window_visible(visible: bool) {
        let Some(main) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(main);
        // The menu bar icon is a window too; only the app's own window is touched.
        let windows = app.windows();
        let own = windows.iter().filter(|w| w.title().to_string() == super::WINDOW_TITLE);
        if visible {
            app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            for window in own {
                window.makeKeyAndOrderFront(None);
            }
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        } else {
            for window in own {
                window.orderOut(None);
            }
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }

    /// The app icon at the size the menu bar shows.
    fn icon() -> Option<Icon> {
        let image = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-32.png")).ok()?;
        Icon::from_rgba(image.rgba, image.width, image.height).ok()
    }

    /// Creates the icon. Clicking it opens its menu, which opens the window or quits.
    /// `quit` is raised when the user chooses Quit.
    pub fn create(ctx: &egui::Context, quit: Arc<AtomicBool>) -> Option<TrayIcon> {
        let open = MenuItem::new("Open Channel Router", true, None);
        let exit = MenuItem::new("Quit Channel Router", true, None);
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

        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(super::WINDOW_TITLE)
            .with_icon(icon()?)
            .build()
            .ok()
    }
}

/// Starting the app when the user logs in to the Mac: a launch agent, which is a small
/// file in the user's Library that names the program to start.
#[cfg(target_os = "macos")]
mod login {
    use std::path::PathBuf;

    const LABEL: &str = "io.github.tave-teny.channel-router";

    fn agent_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    }

    /// The program the agent starts, if there is an agent.
    fn registered() -> Option<String> {
        let text = std::fs::read_to_string(agent_path()?).ok()?;
        let after = text.split("<key>ProgramArguments</key>").nth(1)?;
        let start = after.find("<string>")? + "<string>".len();
        let end = after[start..].find("</string>")? + start;
        Some(after[start..end].replace("&amp;", "&"))
    }

    pub fn is_enabled() -> bool {
        agent_path().is_some_and(|p| p.exists())
    }

    /// Adds or removes the agent. Returns whether it worked. It takes effect at the
    /// next login.
    pub fn set_enabled(enabled: bool) -> bool {
        let Some(path) = agent_path() else { return false };
        if !enabled {
            return !path.exists() || std::fs::remove_file(path).is_ok();
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let exe = exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>{flag}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
</dict>
</plist>
"#,
            flag = super::MINIMIZED_FLAG
        );
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(path, plist).is_ok()
    }

    /// Points the agent at this copy of the app when the program it names is gone:
    /// the app was moved, or a copy run from another folder was deleted.
    pub fn repair() {
        if registered().is_some_and(|program| !std::path::Path::new(&program).exists()) {
            set_enabled(true);
        }
    }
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

    /// Tells the user, in a Windows notification, that closing the window did not end
    /// the app. Without it the window just vanishes while the sound goes on.
    pub fn notify_still_running(tray: &TrayIcon) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_INFO, NIIF_USER, NIM_MODIFY, NOTIFYICONDATAW};

        fn put(text: &str, into: &mut [u16]) {
            let last = into.len() - 1;
            for (slot, unit) in into[..last].iter_mut().zip(text.encode_utf16()) {
                *slot = unit;
            }
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(tray.window_handle() as _),
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_USER,
            ..Default::default()
        };
        put("Channel Router is still running", &mut data.szInfoTitle);
        put("Routing goes on in the background. To end it, open the app and choose Quit Channel Router.", &mut data.szInfo);
        // The tray-icon crate numbers its icons from a counter it does not expose. The
        // app has one icon, so its number is small: changing an icon that does not
        // exist fails, and the first number that works is the one.
        for id in 1..=8 {
            data.uID = id;
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
                break;
            }
        }
    }

    /// The app icon at the size the notification area shows.
    fn icon() -> Option<Icon> {
        let image = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-32.png")).ok()?;
        Icon::from_rgba(image.rgba, image.width, image.height).ok()
    }

    /// Creates the icon. Clicking it opens the window; its menu opens the window or
    /// quits. `quit` is raised when the user chooses Quit.
    pub fn create(ctx: &egui::Context, quit: Arc<AtomicBool>) -> Option<TrayIcon> {
        let open = MenuItem::new("Open Channel Router", true, None);
        let exit = MenuItem::new("Quit Channel Router", true, None);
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
    use std::path::Path;

    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const VALUE: PCWSTR = w!("ChannelRouter");

    /// The command Windows runs at sign-in for this app, if one is registered.
    fn registered() -> Option<String> {
        let mut text = vec![0u16; 2048];
        let mut bytes = (text.len() * 2) as u32;
        let found = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes))
        };
        if found.is_err() {
            return None;
        }
        let len = (bytes as usize / 2).min(text.len());
        Some(String::from_utf16_lossy(&text[..len]).trim_end_matches('\0').to_string())
    }

    /// The command that starts this copy of the app hidden.
    fn own_command() -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" {}", exe.display(), super::MINIMIZED_FLAG))
    }

    /// The program a sign-in command starts: what is inside its first pair of quotes,
    /// or its first word.
    pub fn target_of(command: &str) -> &str {
        match command.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or(rest),
            None => command.split_whitespace().next().unwrap_or(command),
        }
    }

    pub fn is_enabled() -> bool {
        registered().is_some()
    }

    /// Adds or removes the sign-in entry. Returns whether it worked.
    pub fn set_enabled(enabled: bool) -> bool {
        if !enabled {
            return unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) }.is_ok();
        }
        let Some(command) = own_command() else { return false };
        let wide = HSTRING::from(command);
        // The size counts the terminating zero, in bytes.
        let bytes = ((wide.len() + 1) * 2) as u32;
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(wide.as_ptr().cast()), bytes) }.is_ok()
    }

    /// Points the sign-in entry at this copy of the app when the program it names is
    /// gone: the app was moved, or a copy run from another folder was deleted. An
    /// entry that still works is left alone, even if it names another copy.
    pub fn repair() {
        let Some(command) = registered() else { return };
        if !Path::new(target_of(&command)).exists() {
            set_enabled(true);
        }
    }
}
#[cfg(any(windows, target_os = "macos"))]
mod updates {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use channel_router::update::{self, Method, Next, Release};
    use eframe::egui::{self, Stroke};

    use super::theme;

    const FIRST_CHECK: Duration = Duration::from_secs(10);
    const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
    const SHOW_ANSWER: Duration = Duration::from_secs(8);

    enum Event {
        Checked { asked: bool, result: Result<Option<Release>, String> },
        Installed(Result<Next, String>),
    }

    enum Status {
        Quiet,
        Checking,
        Answered { until: Instant, text: &'static str, detail: Option<String> },
    }

    enum Offer {
        None,
        Found(Release),
        Downloading(Release, Arc<AtomicU64>),
        Waiting(Release),
        Failed(Release, String),
    }

    pub struct Updates {
        enabled: Arc<AtomicBool>,
        sender: Sender<Event>,
        inbox: Receiver<Event>,
        ctx: egui::Context,
        status: Status,
        offer: Offer,
        dismissed: Option<String>,
    }

    fn describe(error: anyhow::Error) -> String {
        format!("{error:#}")
    }

    impl Updates {
        pub fn new(ctx: &egui::Context, enabled: bool) -> Self {
            let (sender, inbox) = mpsc::channel();
            let enabled = Arc::new(AtomicBool::new(enabled));
            let (on, to, wake) = (enabled.clone(), sender.clone(), ctx.clone());
            std::thread::spawn(move || {
                std::thread::sleep(FIRST_CHECK);
                loop {
                    if on.load(Ordering::Relaxed) {
                        let result = update::check().map_err(describe);
                        if to.send(Event::Checked { asked: false, result }).is_err() {
                            return;
                        }
                        wake.request_repaint();
                    }
                    std::thread::sleep(CHECK_EVERY);
                }
            });
            Updates { enabled, sender, inbox, ctx: ctx.clone(), status: Status::Quiet, offer: Offer::None, dismissed: None }
        }

        pub fn set_enabled(&mut self, on: bool) {
            self.enabled.store(on, Ordering::Relaxed);
            if on {
                self.check(false);
            }
        }

        fn check(&mut self, asked: bool) {
            if asked {
                self.status = Status::Checking;
            }
            let (to, wake) = (self.sender.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let result = update::check().map_err(describe);
                let _ = to.send(Event::Checked { asked, result });
                wake.request_repaint();
            });
        }

        fn busy(&self) -> bool {
            matches!(self.offer, Offer::Downloading(..) | Offer::Waiting(..))
        }

        fn start(&mut self, release: Release) {
            let Some(package) = release.package.clone().filter(|_| release.method != Method::Page) else {
                self.ctx.open_url(egui::OpenUrl::new_tab(&release.page));
                return;
            };
            let received = Arc::new(AtomicU64::new(0));
            let (to, wake, progress, method) = (self.sender.clone(), self.ctx.clone(), received.clone(), release.method);
            std::thread::spawn(move || {
                let result = update::download(&package, &progress).and_then(|file| update::install(method, &file)).map_err(describe);
                let _ = to.send(Event::Installed(result));
                wake.request_repaint();
            });
            self.offer = Offer::Downloading(release, received);
        }

        pub fn poll(&mut self) -> bool {
            let mut quit = false;
            while let Ok(event) = self.inbox.try_recv() {
                match event {
                    Event::Checked { asked, result } => {
                        if asked {
                            self.status = match &result {
                                Ok(Some(_)) => Status::Quiet,
                                Ok(None) => Status::Answered { until: Instant::now() + SHOW_ANSWER, text: "Up to date", detail: None },
                                Err(e) => Status::Answered {
                                    until: Instant::now() + SHOW_ANSWER,
                                    text: "Could not check",
                                    detail: Some(e.clone()),
                                },
                            };
                            if let Status::Answered { until, .. } = &self.status {
                                self.ctx.request_repaint_after(until.saturating_duration_since(Instant::now()));
                            }
                        }
                        if let Ok(Some(release)) = result {
                            let declined = self.dismissed.as_deref() == Some(release.version.as_str());
                            if !self.busy() && (asked || !declined) {
                                self.offer = Offer::Found(release);
                            }
                        }
                    }
                    Event::Installed(result) => {
                        let release = match std::mem::replace(&mut self.offer, Offer::None) {
                            Offer::Downloading(release, _) => release,
                            other => {
                                self.offer = other;
                                continue;
                            }
                        };
                        match result {
                            Ok(Next::Quit) => quit = true,
                            Ok(Next::Wait) => self.offer = Offer::Waiting(release),
                            Err(e) => self.offer = Offer::Failed(release, e),
                        }
                    }
                }
            }
            if matches!(self.offer, Offer::Downloading(..)) {
                self.ctx.request_repaint_after(Duration::from_millis(100));
            }
            quit
        }

        pub fn notice(&mut self, ui: &mut egui::Ui) -> bool {
            if matches!(self.offer, Offer::None) {
                return false;
            }
            let quiet = |text: &str| egui::RichText::new(text).size(12.5).color(theme::MUTED);
            let mut start = None;
            let mut dismiss = false;
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BLUE))
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match &self.offer {
                        Offer::None => {}
                        Offer::Found(release) => {
                            ui.label(egui::RichText::new(format!("Channel Router {} is available", release.version)).strong());
                            ui.horizontal(|ui| {
                                let (action, note) = match release.method {
                                    Method::Installer if cfg!(windows) => {
                                        ("Update now", "The app closes, updates and opens again. Routing picks up where it was.")
                                    }
                                    Method::Installer => ("Update now", "Opens the installer, which asks for your password."),
                                    Method::Bundle => ("Update now", "The app closes, updates and opens again. Routing picks up where it was."),
                                    Method::Page => ("Download", "Opens the download page."),
                                };
                                if ui.button(action).clicked() {
                                    start = Some(release.clone());
                                }
                                ui.hyperlink_to("What's new", &release.page);
                                ui.label(quiet(note));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    dismiss = ui.button(quiet("Not now")).clicked();
                                });
                            });
                        }
                        Offer::Downloading(release, received) => {
                            ui.label(egui::RichText::new(format!("Downloading Channel Router {}", release.version)).strong());
                            let size = release.package.as_ref().map_or(1, |p| p.size.max(1));
                            let done = received.load(Ordering::Relaxed) as f32 / size as f32;
                            ui.add(egui::ProgressBar::new(done.clamp(0.0, 1.0)).show_percentage());
                        }
                        Offer::Waiting(release) => {
                            ui.label(egui::RichText::new(format!("Finish installing Channel Router {} in the installer", release.version)).strong());
                            ui.horizontal(|ui| {
                                ui.label(quiet("Channel Router closes while it installs. Open it again afterwards."));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    dismiss = ui.button(quiet("Hide")).clicked();
                                });
                            });
                        }
                        Offer::Failed(release, error) => {
                            ui.label(egui::RichText::new(format!("Channel Router {} could not be installed", release.version)).strong());
                            ui.label(quiet(&format!("The update stopped: {error}.")));
                            ui.horizontal(|ui| {
                                if ui.button("Try again").clicked() {
                                    start = Some(release.clone());
                                }
                                ui.hyperlink_to("Download it yourself", &release.page);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    dismiss = ui.button(quiet("Not now")).clicked();
                                });
                            });
                        }
                    }
                });
            if dismiss {
                if let Offer::Found(r) | Offer::Waiting(r) | Offer::Failed(r, _) = &self.offer {
                    self.dismissed = Some(r.version.clone());
                }
                self.offer = Offer::None;
            }
            if let Some(release) = start {
                self.start(release);
            }
            true
        }

        pub fn version(&mut self, ui: &mut egui::Ui) {
            let quiet = |text: &str| egui::RichText::new(text).size(12.5).color(theme::MUTED);
            let checking = matches!(self.status, Status::Checking);
            let link = ui
                .add_enabled(!checking && !self.busy(), egui::Link::new(quiet(&format!("v{}", update::current_version()))))
                .on_hover_text("Check for updates now");
            if link.clicked() {
                self.check(true);
            }
            match &self.status {
                Status::Quiet => {}
                Status::Checking => {
                    ui.label(quiet("Checking…"));
                    ui.spinner();
                }
                Status::Answered { until, text, detail } => {
                    if Instant::now() >= *until {
                        self.status = Status::Quiet;
                    } else {
                        let answer = ui.label(quiet(text));
                        if let Some(detail) = detail {
                            answer.on_hover_text(detail);
                        }
                    }
                }
            }
        }
    }
}

/// The answer of a block size lookup: which output it was for and what it accepts.
struct BlockRange {
    output: String,
    range: Option<(u32, u32)>,
}

/// How often to look for devices while nothing is being chosen, and while a list of
/// devices is open.
const SCAN_IDLE: Duration = Duration::from_secs(3);
const SCAN_WHILE_CHOOSING: Duration = Duration::from_secs(1);

/// The devices that can be opened right now: inputs, then outputs.
fn scan_devices() -> (Vec<DeviceInfo>, Vec<DeviceInfo>) {
    let mut inputs = engine::input_devices().unwrap_or_default();
    let mut outputs = engine::output_devices().unwrap_or_default();
    inputs.retain(|d| d.error.is_none());
    outputs.retain(|d| d.error.is_none());
    (inputs, outputs)
}

/// Looks for devices on a thread of its own, because asking the system can take a
/// moment and the window must not stall. The window asks; the answer is picked up on
/// a later frame.
struct DeviceScan {
    requests: std::sync::mpsc::Sender<()>,
    found: Arc<std::sync::Mutex<Option<(Vec<DeviceInfo>, Vec<DeviceInfo>)>>>,
    asked: std::time::Instant,
}

impl DeviceScan {
    fn new(ctx: &egui::Context) -> Self {
        let (requests, inbox) = std::sync::mpsc::channel::<()>();
        let found = Arc::new(std::sync::Mutex::new(None));
        let (shared, ctx) = (found.clone(), ctx.clone());
        let _ = std::thread::Builder::new().name("device-scan".into()).spawn(move || {
            while inbox.recv().is_ok() {
                // Several requests may have piled up; one look answers them all.
                while inbox.try_recv().is_ok() {}
                *shared.lock().unwrap() = Some(scan_devices());
                ctx.request_repaint();
            }
        });
        DeviceScan { requests, found, asked: std::time::Instant::now() }
    }

    /// Asks for a fresh look, unless one was asked for less than `every` ago.
    fn ask(&mut self, every: Duration) {
        if self.asked.elapsed() >= every {
            self.asked = std::time::Instant::now();
            let _ = self.requests.send(());
        }
    }

    fn take(&mut self) -> Option<(Vec<DeviceInfo>, Vec<DeviceInfo>)> {
        self.found.lock().unwrap().take()
    }
}

#[derive(Default)]
struct Devices {
    inputs: Vec<DeviceInfo>,
    outputs: Vec<DeviceInfo>,
}

impl Devices {
    fn input(&self, name: &str) -> Option<&DeviceInfo> {
        self.inputs.iter().find(|d| !name.is_empty() && d.name == name)
    }

    fn output(&self, name: &str) -> Option<&DeviceInfo> {
        self.outputs.iter().find(|d| !name.is_empty() && d.name == name)
    }

    fn has_virtual_cable(&self) -> bool {
        self.outputs.iter().any(|d| engine::is_virtual_cable(&d.name))
    }
}

/// Looks up the block sizes an output accepts. Looking it up opens the device, which
/// can take seconds on the thread that draws the window, so a helper thread does it
/// and the answer is picked up on a later frame.
struct BlockLookups {
    answers: std::sync::mpsc::Sender<BlockRange>,
    inbox: std::sync::mpsc::Receiver<BlockRange>,
    ctx: egui::Context,
}

impl BlockLookups {
    fn ask(&self, output: String) {
        let (answers, ctx) = (self.answers.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let range = engine::output_block_range(&output);
            let _ = answers.send(BlockRange { output, range });
            ctx.request_repaint();
        });
    }
}

const LATENCY_SPAN: Duration = Duration::from_secs(5);

fn latency_text(l: &engine::Latency, span: Option<(f32, f32)>, blocks: (usize, usize), rate: u32) -> (String, String, String) {
    let total = format!("{:.0} ms", l.total_ms);
    let (parts, mut details) = if l.measured {
        (
            format!("({:.0} ms here, {:.0} ms in the devices)", l.buffer_ms, l.devices_ms()),
            format!(
                "{:.1} ms from your audio device to the output, measured:\n  {:.1} ms waiting in Channel Router\n  {:.1} ms in the devices, which hand sound over in blocks",
                l.total_ms,
                l.buffer_ms,
                l.devices_ms()
            ),
        )
    } else {
        (
            "(only the time here)".to_string(),
            format!(
                "{:.1} ms waiting in Channel Router.\nThese devices do not share a clock, so the time sound spends inside them cannot be measured and is not counted.",
                l.total_ms
            ),
        )
    };
    if let Some((lo, hi)) = span {
        details.push_str(&format!("\nOver the last {} s: {lo:.1} to {hi:.1} ms", LATENCY_SPAN.as_secs()));
    }
    let (in_block, out_block) = blocks;
    if in_block > 0 && out_block > 0 && rate > 0 {
        let ms = |frames: usize| frames as f32 * 1000.0 / rate as f32;
        details.push_str(&format!(
            "\nBlocks: input {in_block} frames ({:.1} ms), output {out_block} frames ({:.1} ms), at {rate} Hz",
            ms(in_block),
            ms(out_block)
        ));
    }
    details.push_str("\nThe app that records adds its own delay on top.");
    (total, parts, details)
}

struct Route {
    settings: RouteSettings,
    service: Service,
    /// Smoothed meter values, 0..1.
    in_levels: Vec<f32>,
    out_levels: Vec<f32>,
    /// The input the user clicked first while making a connection.
    armed: Option<usize>,
    /// When routing will switch on by itself, while the app counts down to it.
    resume_at: Option<std::time::Instant>,
    /// The block sizes the chosen output accepts on Windows, and which output that
    /// was looked up for.
    block_range: Option<(u32, u32)>,
    block_range_of: String,
    latency_span: VecDeque<(std::time::Instant, f32, f32)>,
}

impl Route {
    fn new(settings: RouteSettings, ctx: &egui::Context) -> Self {
        let repaint = ctx.clone();
        Route {
            settings,
            service: Service::new(move || repaint.request_repaint()),
            in_levels: vec![],
            out_levels: vec![],
            armed: None,
            resume_at: None,
            block_range: None,
            block_range_of: String::new(),
            latency_span: VecDeque::new(),
        }
    }

    /// The block sizes the user can choose between. Empty when there is no choice.
    fn block_options(&mut self, lookups: &BlockLookups) -> Vec<u32> {
        if BLOCK_SIZE_OPTION {
            return BLOCK_SIZES.to_vec();
        }
        // Ask once per output; until the answer is in, there is nothing to choose.
        if self.block_range_of != self.settings.output {
            self.block_range_of = self.settings.output.clone();
            self.block_range = None;
            lookups.ask(self.settings.output.clone());
        }
        windows_block_options(self.block_range)
    }

    /// The block size to ask the devices for. On Windows the engine fits it to what
    /// the output device accepts, so it is safe to ask before the range is known.
    fn chosen_block(&self) -> Option<u32> {
        if BLOCK_SIZE_OPTION {
            return Some(self.settings.block_frames);
        }
        if !cfg!(windows) {
            return None;
        }
        let chosen = self.settings.block_frames;
        Some(if WINDOWS_BLOCK_SIZES.contains(&chosen) { chosen } else { WINDOWS_DEFAULT_BLOCK })
    }

    /// Channel counts of the first and, if chosen, the second input device.
    fn channel_groups(&self, devs: &Devices) -> (usize, usize) {
        let first = devs.input(&self.settings.input).map_or(0, |d| d.channels);
        // A second device only counts once there is a first one.
        let second = if first > 0 { devs.input(&self.settings.input2).map_or(0, |d| d.channels) } else { 0 };
        (first, second)
    }

    fn input_channels(&self, devs: &Devices) -> usize {
        let (first, second) = self.channel_groups(devs);
        first + second
    }

    fn output_channels(&self, devs: &Devices) -> usize {
        let device = devs.output(&self.settings.output).map_or(0, |d| d.channels);
        device.max(self.settings.wires().len()).clamp(2, MAX_OUTPUT_CHANNELS)
    }

    fn channels_the_output_lacks(&self, devs: &Devices) -> Option<usize> {
        let device = devs.output(&self.settings.output)?.channels;
        (self.settings.wires().len() > device).then_some(device)
    }

    fn edit_wires(&mut self, change: impl FnOnce(&mut Vec<Vec<usize>>)) {
        let mut wires = self.settings.wires();
        change(&mut wires);
        self.settings.set_wires(wires);
    }

    /// Unwires every input of the second device, whose channels come after `first`.
    fn unwire_second(&mut self, first: usize) {
        self.edit_wires(|wires| wires.iter_mut().for_each(|list| list.retain(|&c| c < first)));
    }

    /// Removes the wire of an input, wherever it goes.
    fn disconnect(&mut self, input: usize) {
        self.edit_wires(|wires| wires.iter_mut().for_each(|list| list.retain(|&c| c != input)));
        self.armed = None;
    }

    fn is_wired(&self, input: usize) -> bool {
        self.settings.wires().iter().any(|list| list.contains(&input))
    }

    /// Asks the background service for the route described by the settings. The
    /// service starts it as soon as the devices are there and brings it back after
    /// one was unplugged.
    fn start(&mut self) {
        let mut inputs = vec![self.settings.input.clone()];
        if !self.settings.input2.is_empty() {
            inputs.push(self.settings.input2.clone());
        }
        let block = self.chosen_block();
        // Remembered, so the app opens the same way next time.
        self.settings.routing_on = true;
        self.settings.routed_output = self.settings.output.clone();
        self.service.start(RouteConfig {
            inputs,
            output: self.settings.output.clone(),
            sources: self.settings.wires(),
            sum: self.settings.sum,
            // The buffer is sized from the block sizes of the devices. Only where
            // those are left to the audio library is a fixed 20 ms asked for.
            buffer_ms: if block.is_some() || cfg!(windows) { 0.0 } else { 20.0 },
            block_frames: block,
            no_raw: false,
        });
    }

    fn stop(&mut self) {
        self.settings.routing_on = false;
        self.service.stop();
        self.in_levels.iter_mut().for_each(|v| *v = 0.0);
        self.out_levels.iter_mut().for_each(|v| *v = 0.0);
    }

    /// True when both ends of the route have been chosen.
    fn configured(&self) -> bool {
        !self.settings.input.is_empty() && !self.settings.output.is_empty()
    }

    /// True when routing to the chosen output makes no sound in the room: it is a
    /// virtual cable or the app's own device, which only other apps listen to.
    fn output_is_silent(&self) -> bool {
        engine::is_virtual_cable(&self.settings.output) || own_device::is_own_device(&self.settings.output)
    }

    /// True when the output is not the one routing was last switched on with. The app
    /// moves to another output by itself when the old one is gone, and the user may
    /// have changed it while routing was off.
    fn output_changed(&self) -> bool {
        !self.settings.routed_output.is_empty() && self.settings.routed_output != self.settings.output
    }

    /// Opens the route the way it was left: routing if it was routing. Nothing is
    /// asked, because the cases where switching on by itself could surprise are held
    /// back by rule instead, and the switch then says why it is off:
    ///
    /// - the output is a real one, such as speakers. Sound would come out of it at
    ///   once, and with a microphone as the input it would howl;
    /// - the output is not the one from last time.
    ///
    /// Even then it does not switch on at the instant the window appears. It counts
    /// down a few seconds first, in plain sight, and switching off during the count
    /// cancels it. Sound that starts by surprise is unpleasant when something further
    /// on plays it back, and this gives the user the moment to stop it. Opened hidden
    /// at sign-in there is nobody to show a count to, so routing starts right away.
    fn resume(&mut self, hidden: bool) {
        if self.settings.routing_on && self.configured() && self.output_is_silent() && !self.output_changed() {
            if hidden {
                self.start();
            } else {
                self.resume_at = Some(std::time::Instant::now() + RESUME_DELAY);
            }
        }
    }

    /// Switches routing on when the count is over. Returns the seconds still to go.
    fn count_down(&mut self, state: &State, ctx: &egui::Context) -> Option<u64> {
        let at = self.resume_at?;
        let left = at.saturating_duration_since(std::time::Instant::now());
        if state.wanted {
            self.resume_at = None;
            return None;
        }
        if left.is_zero() {
            self.resume_at = None;
            self.start();
            return None;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        Some(left.as_secs() + 1)
    }

    /// Pulls fresh peaks and latency from the audio threads and lets the meters fall
    /// back slowly.
    fn update_meters(&mut self, state: &State, devs: &Devices) {
        self.in_levels.resize(self.input_channels(devs), 0.0);
        self.out_levels.resize(self.output_channels(devs), 0.0);
        let now = std::time::Instant::now();
        self.latency_span.retain(|(at, _, _)| now.duration_since(*at) <= LATENCY_SPAN);
        let Some(running) = &state.running else {
            self.in_levels.iter_mut().for_each(|v| *v = (*v - 0.04).max(0.0));
            self.out_levels.iter_mut().for_each(|v| *v = (*v - 0.04).max(0.0));
            self.latency_span.clear();
            return;
        };
        for (c, level) in self.in_levels.iter_mut().enumerate() {
            *level = meter_fraction(running.stats.take_in_peak(c)).max(*level - 0.04);
        }
        for (c, level) in self.out_levels.iter_mut().enumerate() {
            *level = meter_fraction(running.stats.take_out_peak(c)).max(*level - 0.04);
        }
        if let Some((lo, hi)) = running.stats.take_latency_span() {
            self.latency_span.push_back((now, lo, hi));
        }
    }

    fn recent_latency(&self) -> Option<(f32, f32)> {
        let lo = self.latency_span.iter().map(|s| s.1).reduce(f32::min)?;
        let hi = self.latency_span.iter().map(|s| s.2).reduce(f32::max)?;
        Some((lo, hi))
    }

    /// The color of the wires into an output channel: full while sound is routed,
    /// dimmed while it is not, so the path itself shows whether anything flows.
    fn wire_color(ch: usize, flowing: bool) -> Color32 {
        if flowing { wire_hue(ch) } else { wire_hue(ch).gamma_multiply(0.38) }
    }

    /// The top line of a route: one switch for it, and what state it is in. It leads
    /// the route because it answers the first question, "is it working?", before the
    /// path below shows how. Returns true when the user asks to remove the route.
    ///
    /// Opening the app is what starts routing, so there is no step to launch it and no
    /// pair of Start and Stop buttons. What is left is a state that can be switched
    /// off and on again, in one place, and a switch is the control for that. It also
    /// keeps its word apart from Quit, which ends the app.
    fn header(&mut self, ui: &mut egui::Ui, state: &State, removable: bool, lookups: &BlockLookups) -> bool {
        let ready = self.configured();
        // Counting down to switching on by itself: the switch already shows on, in
        // amber, so switching it off is the way to cancel.
        let counting = self.count_down(state, ui.ctx());
        let mut remove = false;
        let mut block_changed = false;
        let quiet = |text: &str| egui::RichText::new(text).color(theme::MUTED);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if removable && remove_button(ui, "Remove this route").clicked() {
                    remove = true;
                }
                // Shown only when there is a choice: always on macOS, and on Windows
                // when the output device accepts more than one size.
                let options = self.block_options(lookups);
                if options.len() > 1 {
                    // Show the nearest size on offer at or below the one being asked for.
                    let asked = self.chosen_block().unwrap_or(options[0]);
                    let current = options.iter().copied().filter(|&s| s <= asked).max().unwrap_or(options[0]);
                    egui::ComboBox::from_id_salt("block")
                        .width(96.0)
                        .selected_text(quiet(&format!("{current} frames")))
                        .show_ui(ui, |ui| {
                            for frames in options {
                                if ui.selectable_label(current == frames, format!("{frames} frames")).clicked() && current != frames {
                                    self.settings.block_frames = frames;
                                    block_changed = true;
                                }
                            }
                        });
                    ui.label(quiet("Block size")).on_hover_text(
                        "How much sound the devices hand over at a time. Smaller means less delay; choose a larger one if the sound drops out.",
                    );
                }

                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let track = match (&state.running, state.wanted || counting.is_some()) {
                        (Some(_), _) => theme::GREEN,
                        (None, true) => theme::AMBER,
                        (None, false) => theme::IDLE,
                    };
                    let on = state.wanted || counting.is_some();
                    let hover = if on { "Switch this route off. The app stays open." } else { "Switch this route on" };
                    if switch(ui, on, ready, track).on_hover_text(hover).clicked() {
                        self.resume_at = None;
                        if on {
                            self.stop();
                        } else {
                            self.start();
                        }
                    }
                    ui.add_space(4.0);

                    let (text, color) = match (&state.running, state.wanted) {
                        (Some(r), _) => {
                            let s = &r.stats;
                            let dropouts = s.underruns.load(Ordering::Relaxed) + s.overruns.load(Ordering::Relaxed);
                            let extra = if dropouts > 3 { format!("  ·  {dropouts} dropouts") } else { String::new() };
                            (format!("Routing{extra}"), theme::TEXT)
                        }
                        // Wanted but not up: the service keeps trying, so say what it waits for.
                        (None, true) => ("Waiting for the device".to_string(), theme::AMBER),
                        (None, false) if counting.is_some() => {
                            (format!("Routing starts in {} s  ·  switch off to cancel", counting.unwrap_or(0)), theme::AMBER)
                        }
                        // Off is not a neutral state for the user: say why, or what it costs.
                        (None, false) if !ready => ("Choose your audio device to begin".to_string(), theme::MUTED),
                        (None, false) if !self.output_is_silent() => {
                            ("Off  ·  this output plays out loud, so switch it on yourself".to_string(), theme::MUTED)
                        }
                        // Held back when the app opened; see `resume`.
                        (None, false) if self.settings.routing_on && self.output_changed() => {
                            ("Off  ·  the output is not the one from last time. Check it, then switch on".to_string(), theme::MUTED)
                        }
                        (None, false) => ("Off  ·  the other app receives no sound".to_string(), theme::MUTED),
                    };
                    let status = ui.add(egui::Label::new(egui::RichText::new(text).size(15.0).color(color)).truncate());
                    if let (None, true, Some(reason)) = (&state.running, state.wanted, &state.error) {
                        status.on_hover_text(reason);
                    }

                    // The route's own share of the delay, and the devices' share, so
                    // either can be told apart from what the receiving app adds.
                    if let Some(r) = &state.running {
                        if let Some(latency) = r.stats.latency() {
                            let blocks = (r.stats.in_block.load(Ordering::Relaxed), r.stats.out_block.load(Ordering::Relaxed));
                            let (total, parts, details) =
                                latency_text(&latency, self.recent_latency(), blocks, r.info.sample_rate);
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(egui::RichText::new("·").size(15.0).color(theme::MUTED));
                            let response = ui
                                .horizontal(|ui| {
                                    ui.label(egui::RichText::new(total).size(15.0));
                                    ui.add(egui::Label::new(egui::RichText::new(parts).size(12.5).color(theme::MUTED)).truncate());
                                })
                                .response;
                            response.on_hover_cursor(egui::CursorIcon::Help).on_hover_text(details);
                        }
                    }
                });
            });
        });
        // The reason for waiting, in words, when there is one.
        if let (None, true, Some(reason)) = (&state.running, state.wanted, &state.error) {
            ui.label(egui::RichText::new(reason).size(12.5).color(theme::MUTED));
        }
        if block_changed && state.wanted {
            self.start();
        }
        remove
    }

    fn tab_look(&self, state: &State) -> (Color32, String) {
        match (&state.running, state.wanted || self.resume_at.is_some()) {
            (Some(r), _) => (theme::GREEN, r.stats.latency().map_or("on".to_string(), |l| format!("{:.0} ms", l.total_ms))),
            (None, true) => (theme::AMBER, "waiting".to_string()),
            (None, false) => (theme::IDLE, "off".to_string()),
        }
    }

    /// The patch area: the whole signal path in one place. On the left, each input
    /// device is chosen in a selector that heads its inputs; on the right, the output
    /// is chosen above its channels. A wire shows each connection. Click an input,
    /// then an output channel, to toggle a wire. Returns true when the route changed.
    fn patch(&mut self, ui: &mut egui::Ui, devs: &Devices, flowing: bool) -> bool {
        let (first, second) = self.channel_groups(devs);
        let channels = first + second;
        let outs = self.output_channels(devs);
        let lacks_from = self.channels_the_output_lacks(devs).unwrap_or(usize::MAX);
        let wires = self.settings.wires();
        // A second device only shows once the first one is there: its selector sits
        // below the first device's inputs, and without those it has no place.
        let has_second = !self.settings.input2.is_empty() && first > 0;
        // The second device's selector sits between the two groups of inputs. Without
        // a second device, a link to add one sits below the inputs.
        let second_head = if has_second { SELECT2_H } else { 0.0 };
        let link_h = if !has_second && first > 0 { LINK_H } else { 0.0 };
        let rows_h = channels.max(2) as f32 * ROW_HEIGHT + second_head;
        // The right side holds the output channels and, below them, what to do next.
        let body_h = (rows_h + link_h).max(outs as f32 * ROW_HEIGHT + NEXT_STEP_H);
        let height = 8.0 + CAPTION_H + SELECT_H + body_h + 12.0;
        let (rect, background) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        ui.painter().rect_filled(rect, 10.0, theme::WELL);

        let font = FontId::proportional(14.0);
        let mut changed = false;

        let label_top = rect.top() + 8.0;
        let select_top = label_top + CAPTION_H;
        let top = select_top + SELECT_H;
        let left = rect.left() + PAD;
        let right = rect.right() - PAD;
        let in_y = |c: usize| top + ROW_HEIGHT * (c as f32 + 0.5) + if c >= first { second_head } else { 0.0 };
        let out_y = |ch: usize| top + ROW_HEIGHT * (ch as f32 + 0.5);
        let in_dot = |c: usize| pos2(rect.left() + IN_DOT_X, in_y(c));
        let out_dot = |ch: usize| pos2(rect.right() - IN_DOT_X, out_y(ch));
        let connected_to = |c: usize| -> Option<usize> { (0..wires.len()).find(|&ch| wires[ch].contains(&c)) };
        // A piece of the patch area that holds ordinary controls.
        let slot = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
        let row = |r: Rect| egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center));

        // Left heading: where the sound comes from.
        place(ui, row(slot(left, label_top, SELECT_W, CAPTION_H)), |ui| {
            let label = field_label(ui, "From", "your audio device");
            if let Some(d) = devs.input(&self.settings.input) {
                if d.raw && d.channels != d.default_channels {
                    label.on_hover_text(format!(
                        "This device has {} inputs. Windows lets other apps see only {}.",
                        d.channels, d.default_channels
                    ));
                }
            }
        });
        place(ui, row(slot(left, select_top, SELECT_W, SELECT_H - 6.0)), |ui| {
            let mut chosen = None;
            egui::ComboBox::from_id_salt("input")
                .width(SELECT_W)
                .truncate()
                .selected_text(if self.settings.input.is_empty() {
                    "Choose...".to_string()
                } else if first == 0 {
                    // Chosen earlier, but not among the devices found now.
                    format!("{}  (not found)", self.settings.input)
                } else {
                    self.settings.input.clone()
                })
                .show_ui(ui, |ui| {
                    for d in &devs.inputs {
                        let label = format!("{}  ({} inputs)", d.name, d.channels);
                        if ui.selectable_label(self.settings.input == d.name, label).clicked() && self.settings.input != d.name {
                            chosen = Some((d.name.clone(), d.channels));
                        }
                    }
                });
            if let Some((name, channels)) = chosen {
                self.settings.input = name;
                self.settings.set_wires(default_sources(channels));
                self.armed = None;
                changed = true;
            }
        });

        // Some interfaces show up as several devices, with the instrument on one and
        // the computer's sound on another. A second device covers that.
        if has_second {
            let y = top + first as f32 * ROW_HEIGHT + 6.0;
            place(ui, row(slot(left, y, SELECT_W, SELECT2_H - 10.0)), |ui| {
                let mut chosen = None;
                // Two separate pieces of hardware run on separate clocks. That matters
                // as soon as both have a wire, whichever channels the wires go to.
                let caution = drifts(&wires, first, channels) && !engine::same_hardware(&self.settings.input, &self.settings.input2);
                egui::ComboBox::from_id_salt("input2")
                    .width(SELECT_W - 40.0 - if caution { 32.0 } else { 0.0 })
                    .truncate()
                    .selected_text(&self.settings.input2)
                    .show_ui(ui, |ui| {
                        for d in &devs.inputs {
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
                if caution {
                    caution_mark(ui).on_hover_text(
                        "These are two separate devices. Their timing drifts apart over time, so the two do not stay in step.",
                    );
                }
                if remove_button(ui, "Remove this device").clicked() {
                    self.settings.input2.clear();
                    self.unwire_second(first);
                    self.armed = None;
                    changed = true;
                }
            });
        } else if first > 0 {
            let y = top + rows_h;
            place(ui, row(slot(left, y, SELECT_W, LINK_H)), |ui| {
                if ui.link(egui::RichText::new("Add a second device").size(12.5)).clicked() {
                    if let Some(d) = devs.inputs.iter().find(|d| d.name != self.settings.input) {
                        self.settings.input2 = d.name.clone();
                        changed = true;
                    }
                }
            });
        }

        // Right heading: the destination is another app. The device that carries the
        // sound there is found automatically when a known one is installed, so most
        // people never have to open this list.
        let present = devs.output(&self.settings.output).is_some();
        let recommended = present && engine::is_virtual_cable(&self.settings.output);
        let selected = if self.settings.output.is_empty() {
            "Choose...".to_string()
        } else if present {
            self.settings.output.clone()
        } else {
            format!("{}  (not found)", self.settings.output)
        };
        place(ui, row(slot(right - SELECT_W, label_top, SELECT_W, CAPTION_H)), |ui| {
            field_label(ui, "To", "another app, through");
            if recommended {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    check_mark(ui, theme::GREEN).on_hover_text("Recommended");
                });
            }
        });
        place(ui, row(slot(right - SELECT_W, select_top, SELECT_W, SELECT_H - 6.0)), |ui| {
            let mut chosen = None;
            egui::ComboBox::from_id_salt("output")
                .width(SELECT_W)
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    let mut pick = |ui: &mut egui::Ui, d: &DeviceInfo| {
                        let label = if d.channels > 2 { format!("{}  ({} channels)", d.name, d.channels) } else { d.name.clone() };
                        if ui.selectable_label(self.settings.output == d.name, label).clicked() && self.settings.output != d.name {
                            chosen = Some((d.name.clone(), d.channels));
                        }
                    };
                    // Known virtual cables come first, above the line.
                    for d in devs.outputs.iter().filter(|d| engine::is_virtual_cable(&d.name)) {
                        pick(ui, d);
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("Other outputs play out loud").size(12.5).color(theme::MUTED));
                    for d in devs.outputs.iter().filter(|d| !engine::is_virtual_cable(&d.name)) {
                        pick(ui, d);
                    }
                });
            if let Some((name, out_channels)) = chosen {
                self.settings.output = name;
                self.settings.output_auto = false;
                self.edit_wires(|wires| wires.truncate(out_channels.min(MAX_OUTPUT_CHANNELS)));
                changed = true;
            }
        });

        if channels == 0 {
            // Nothing to wire yet. Say what to do, right under the selector: choose a
            // device, or plug in the one that was chosen before.
            let message = if self.settings.input.is_empty() {
                "Choose the interface your instrument is plugged into."
            } else {
                "This device is not connected. Plug it in, or choose another one."
            };
            ui.painter().text(pos2(left, top + 12.0), Align2::LEFT_CENTER, message, FontId::proportional(12.5), theme::MUTED);
            return changed;
        }

        // Wires first, so the dots sit on top of them.
        for (ch, list) in wires.iter().enumerate().take(outs) {
            for &c in list {
                if c < channels {
                    ui.painter().add(wire(in_dot(c), out_dot(ch) - vec2(8.0, 0.0), Stroke::new(2.5, Self::wire_color(ch, flowing))));
                }
            }
        }
        // While an input is selected, show where a click would connect it.
        if let Some(c) = self.armed.filter(|&c| c < channels) {
            for ch in 0..outs {
                if !wires.get(ch).is_some_and(|list| list.contains(&c)) {
                    ui.painter().add(wire(in_dot(c), out_dot(ch) - vec2(8.0, 0.0), Stroke::new(1.0, theme::IDLE)));
                }
            }
        }

        // Inputs: label, meter, connection dot.
        for c in 0..channels {
            let y = in_y(c);
            let hit = Rect::from_min_max(pos2(rect.left() + 6.0, y - ROW_HEIGHT / 2.0), pos2(rect.left() + IN_DOT_X + 14.0, y + ROW_HEIGHT / 2.0));
            let response = ui
                .interact(hit, ui.scope_id().with(("in", c)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.armed = if self.armed == Some(c) { None } else { Some(c) };
            }
            let mut target = connected_to(c);
            // A right-click removes the wire at once.
            if response.secondary_clicked() && target.is_some() {
                self.disconnect(c);
                changed = true;
                target = None;
            }
            let armed = self.armed == Some(c);
            if armed || response.hovered() {
                ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, theme::SURFACE);
            }
            ui.painter().text(
                pos2(left, y),
                Align2::LEFT_CENTER,
                format!("In {}", c + 1),
                font.clone(),
                if target.is_some() || armed { theme::TEXT } else { theme::MUTED },
            );
            let meter = Rect::from_min_size(pos2(rect.left() + IN_METER_X, y - 3.0), vec2(METER_W, 6.0));
            paint_meter(ui, meter, self.in_levels.get(c).copied().unwrap_or(0.0));

            let dot = in_dot(c);
            match target {
                Some(ch) => ui.painter().circle_filled(dot, 6.0, Self::wire_color(ch, flowing)),
                None => ui.painter().circle_stroke(dot, 5.5, Stroke::new(1.5, theme::IDLE)),
            };
            if armed {
                ui.painter().circle_stroke(dot, 10.0, Stroke::new(2.0, theme::TEXT));
            }
            // The selected input's wire can be removed right where it starts.
            if armed && target.is_some() {
                let center = dot + vec2(30.0, 0.0);
                let spot = Rect::from_center_size(center, vec2(22.0, 22.0));
                let remove = ui
                    .interact(spot, ui.scope_id().with(("unwire", c)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Remove this wire");
                let fill = if remove.hovered() { theme::SURFACE_HOVER } else { theme::SURFACE };
                ui.painter().circle(center, 9.5, fill, Stroke::new(1.0, theme::EDGE));
                let stroke = Stroke::new(1.6, theme::TEXT);
                ui.painter().line_segment([center + vec2(-3.5, -3.5), center + vec2(3.5, 3.5)], stroke);
                ui.painter().line_segment([center + vec2(-3.5, 3.5), center + vec2(3.5, -3.5)], stroke);
                if remove.clicked() {
                    self.disconnect(c);
                    changed = true;
                }
            }
        }

        // Output channels, mirrored: arrowhead, meter, then the name at the edge.
        for ch in 0..outs {
            let y = out_y(ch);
            let dot = out_dot(ch);
            let hit = Rect::from_min_max(pos2(dot.x - 14.0, y - ROW_HEIGHT / 2.0), pos2(rect.right() - 6.0, y + ROW_HEIGHT / 2.0));
            let mut response = ui.interact(hit, ui.scope_id().with(("out", ch)), Sense::click());
            if self.armed.is_some() {
                response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.hovered() {
                    ui.painter().rect_filled(hit.shrink2(vec2(0.0, 3.0)), 6.0, theme::SURFACE);
                }
            }
            if response.clicked() {
                if let Some(c) = self.armed.take() {
                    self.edit_wires(|wires| toggle_wire(wires, c, ch));
                    changed = true;
                }
            }

            // The wire ends in an arrowhead: sound flows into the output channel.
            let fed = wires.get(ch).is_some_and(|list| !list.is_empty());
            let color = if fed { Self::wire_color(ch, flowing) } else { theme::IDLE };
            ui.painter().add(arrowhead(dot + vec2(4.0, 0.0), color));
            // Named the way the receiving app numbers them. What each one carries is
            // up to the user, so the names say nothing about it.
            let name_color = if ch >= lacks_from { theme::AMBER } else { theme::TEXT };
            ui.painter().text(pos2(right, y), Align2::RIGHT_CENTER, format!("Ch {}", ch + 1), font.clone(), name_color);
            let meter = Rect::from_min_size(pos2(dot.x + 22.0, y - 3.0), vec2(METER_W, 6.0));
            paint_meter(ui, meter, self.out_levels.get(ch).copied().unwrap_or(0.0));
        }

        // The last hop happens in whichever app records the sound, so say it where the
        // path ends: below the output channels.
        if present {
            let x = right - SELECT_W;
            let y = top + outs as f32 * ROW_HEIGHT + 14.0;
            ui.painter().text(pos2(x, y), Align2::LEFT_CENTER, "In the other app, select", FontId::proportional(12.5), theme::MUTED);
            ui.painter().text(
                pos2(x, y + 19.0),
                Align2::LEFT_CENTER,
                capture_side_name(&self.settings.output),
                FontId::proportional(14.0),
                theme::TEXT,
            );
        }

        // A click on empty space cancels a half-made connection.
        if background.clicked() {
            self.armed = None;
        }
        changed
    }

    /// Cautions about the chosen devices, below the patch area. `shares_output_with`
    /// is the number of another route that sends to the same output.
    fn cautions(&self, ui: &mut egui::Ui, devs: &Devices, shares_output_with: Option<usize>) {
        if devs.output(&self.settings.output).is_some() && !engine::is_virtual_cable(&self.settings.output) {
            ui.colored_label(theme::AMBER, "This output plays out loud. Other apps cannot record from it.");
        }
        if let Some(has) = self.channels_the_output_lacks(devs) {
            ui.colored_label(
                theme::AMBER,
                format!(
                    "This output has {has} channels, so Ch {} and on cannot be sent. Remove those wires, or give the device more channels in the system's sound settings.",
                    has + 1
                ),
            );
        }
        if let Some(n) = shares_output_with {
            ui.colored_label(theme::AMBER, format!("Route {n} also sends to this output. The other app hears both mixed together."));
        }
    }

    /// One short line under the patch area: how to rewire.
    fn hint(&self, ui: &mut egui::Ui, devs: &Devices) {
        let text = match self.armed {
            Some(c) if self.is_wired(c) => format!("In {} selected. Click a channel to move its wire, or the cross to remove it.", c + 1),
            Some(c) => format!("In {} selected. Click a channel to connect it.", c + 1),
            None if self.input_channels(devs) > 0 => "Click an input, then a channel, to connect. Right-click an input to remove its wire.".to_string(),
            None => return,
        };
        ui.label(egui::RichText::new(text).size(12.5).color(theme::MUTED));
    }
}

struct App {
    routes: Vec<Route>,
    current: usize,
    own_device_off: bool,
    update_check_off: bool,
    #[cfg(any(windows, target_os = "macos"))]
    updates: updates::Updates,
    saved: Settings,
    devices: Devices,
    /// Raised when the user chooses Quit in the notification-area menu.
    quit: Arc<AtomicBool>,
    /// The content height the window was last fitted to.
    fitted_height: f32,
    /// Frames left in which to hide the window, when started hidden at sign-in.
    hide_frames: u8,
    /// Whether the user was already told that closing the window keeps the app running.
    #[cfg(windows)]
    close_notified: bool,
    #[cfg(any(windows, target_os = "macos"))]
    tray: Option<tray_icon::TrayIcon>,
    #[cfg(any(windows, target_os = "macos"))]
    open_at_login: bool,
    /// True when the driver of the app's own virtual device is installed.
    own_installed: bool,
    block_lookups: BlockLookups,
    ctx: egui::Context,
    /// Looks for devices in the background, so the lists keep up with what is plugged in.
    scan: DeviceScan,
    /// Keeps the app's own virtual device present. Dropping it takes the device away.
    own: Option<own_device::Holder>,
}

impl App {
    fn new(ctx: &egui::Context, start_hidden: bool) -> Self {
        apply_theme(ctx);
        let settings = load_settings();
        let quit = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        single_instance::listen_for_quit(ctx, quit.clone());
        #[cfg(target_os = "macos")]
        single_instance::listen(ctx, quit.clone());
        let (answers, inbox) = std::sync::mpsc::channel();
        let mut app = App {
            routes: settings.routes().into_iter().map(|r| Route::new(r, ctx)).collect(),
            current: 0,
            own_device_off: settings.own_device_off,
            update_check_off: settings.update_check_off,
            #[cfg(any(windows, target_os = "macos"))]
            updates: updates::Updates::new(ctx, !settings.update_check_off),
            saved: settings,
            devices: Devices::default(),
            fitted_height: 0.0,
            // The window toolkit shows a new window by itself right after its first
            // frame, so hiding has to be repeated over the first few frames.
            hide_frames: if start_hidden { 3 } else { 0 },
            #[cfg(windows)]
            close_notified: false,
            #[cfg(any(windows, target_os = "macos"))]
            tray: tray::create(ctx, quit.clone()),
            #[cfg(any(windows, target_os = "macos"))]
            open_at_login: {
                // A sign-in entry left behind by a copy that no longer exists is
                // taken over before it is read.
                login::repair();
                login::is_enabled()
            },
            own_installed: own_device::installed(),
            block_lookups: BlockLookups { answers, inbox, ctx: ctx.clone() },
            ctx: ctx.clone(),
            scan: DeviceScan::new(ctx),
            own: None,
            quit,
        };
        app.sync_own_device();
        app.refresh_devices();
        for route in &mut app.routes {
            route.resume(start_hidden);
        }
        app
    }

    fn settings(&self) -> Settings {
        Settings {
            first: self.routes[0].settings.clone(),
            more_routes: self.routes[1..].iter().map(|r| r.settings.clone()).collect(),
            own_device_off: self.own_device_off,
            update_check_off: self.update_check_off,
        }
    }

    /// Brings up the app's own virtual device, or takes it away, to match the
    /// settings. Returns once the change is visible in the device lists.
    fn sync_own_device(&mut self) {
        if self.own_device_off {
            self.own = None;
        } else if self.own.is_none() && self.own_installed {
            self.own = own_device::Holder::start();
        }
    }

    /// Applies a change of the own-device setting.
    fn set_own_device(&mut self, on: bool) {
        self.own_device_off = !on;
        self.sync_own_device();
        self.refresh_devices();
        for route in &mut self.routes {
            if route.service.state().wanted {
                route.start();
            }
        }
    }

    fn refresh_devices(&mut self) {
        // The driver may have been installed while the app was open.
        if !self.own_installed && own_device::installed() {
            self.own_installed = true;
            self.sync_own_device();
        }
        let (inputs, outputs) = scan_devices();
        self.apply_devices(inputs, outputs);
    }

    /// Keeps the device lists current while the window is in use: asks the background
    /// scan for a fresh look every few seconds, more often while a list is open, and
    /// takes over what it found.
    fn follow_devices(&mut self) {
        let every = if self.ctx.any_popup_open() { SCAN_WHILE_CHOOSING } else { SCAN_IDLE };
        self.scan.ask(every);
        if let Some((inputs, outputs)) = self.scan.take() {
            let same = |a: &[DeviceInfo], b: &[DeviceInfo]| {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (&x.name, x.channels, x.sample_rate) == (&y.name, y.channels, y.sample_rate))
            };
            if !same(&inputs, &self.devices.inputs) || !same(&outputs, &self.devices.outputs) {
                self.apply_devices(inputs, outputs);
            }
        }
        self.ctx.request_repaint_after(every);
    }

    /// Takes over freshly found devices and settles which output the first route uses.
    fn apply_devices(&mut self, inputs: Vec<DeviceInfo>, outputs: Vec<DeviceInfo>) {
        self.devices = Devices { inputs, outputs };
        // Debug builds can pretend no virtual cable is installed, to look at that state.
        if cfg!(debug_assertions) && std::env::var_os("CHANNEL_ROUTER_PRETEND_NO_CABLE").is_some() {
            self.devices.outputs.retain(|d| !engine::is_virtual_cable(&d.name));
        }

        // Pick a virtual cable automatically: on first run, and when the output chosen
        // earlier is no longer there. The app's own device comes first, and an output
        // the app picked itself gives way to it. A deliberate other choice stays.
        let outputs = &self.devices.outputs;
        let own = outputs.iter().find(|d| own_device::is_own_device(&d.name));
        let best = own.or_else(|| outputs.iter().find(|d| engine::is_virtual_cable(&d.name)));
        let first = &mut self.routes[0].settings;
        let missing = !outputs.iter().any(|d| d.name == first.output);
        let better = first.output_auto && own.is_some_and(|d| d.name != first.output);
        if first.output.is_empty() || missing || better {
            if let Some(d) = best {
                first.output = d.name.clone();
                first.output_auto = true;
            }
        }
    }

    fn add_route(&mut self) {
        let used: Vec<&str> = self.routes.iter().map(|r| r.settings.output.as_str()).collect();
        let cables = || self.devices.outputs.iter().filter(|d| engine::is_virtual_cable(&d.name));
        let output = cables().find(|d| !used.contains(&d.name.as_str())).or_else(|| cables().next());
        let settings = RouteSettings {
            output: output.map(|d| d.name.clone()).unwrap_or_default(),
            block_frames: self.routes[0].settings.block_frames,
            ..RouteSettings::default()
        };
        self.routes.push(Route::new(settings, &self.ctx));
    }

    fn show_route(&mut self, i: usize) {
        if i != self.current {
            for route in &mut self.routes {
                route.armed = None;
            }
        }
        self.current = i;
    }

    fn shares_output_with(&self, i: usize) -> Option<usize> {
        let output = &self.routes[i].settings.output;
        if output.is_empty() {
            return None;
        }
        self.routes.iter().enumerate().find(|(j, r)| *j != i && &r.settings.output == output).map(|(j, _)| j + 1)
    }

    fn setup_notice(&mut self, ui: &mut egui::Ui) {
        // The app's own device is installed but switched off: offer to switch it on.
        if self.own_installed && self.own_device_off {
            let mut turn_on = false;
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::AMBER))
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(egui::RichText::new("The Channel Router device is turned off").strong());
                    ui.horizontal(|ui| {
                        turn_on = ui.button("Turn it on").clicked();
                        ui.label(egui::RichText::new("Other apps receive the sound through it.").size(12.5).color(theme::MUTED));
                    });
                });
            if turn_on {
                self.set_own_device(true);
            }
            return;
        }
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
                        // The installer brings the app's own device. BlackHole works too.
                        ui.hyperlink_to(egui::RichText::new("Get the Channel Router installer").color(theme::TEXT).underline(), RELEASES_URL);
                        ui.label(egui::RichText::new("It adds the Channel Router device. Or use").color(theme::MUTED));
                        ui.hyperlink_to(egui::RichText::new("BlackHole 2ch").color(theme::TEXT).underline(), BLACKHOLE_URL);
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

    /// Below the routes: settings, and the line about the life of the app.
    fn controls(&mut self, ui: &mut egui::Ui, any_wanted: bool) {
        let mut own_device_wanted = None;
        let quiet = |text: &str| egui::RichText::new(text).color(theme::MUTED);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            #[cfg(any(windows, target_os = "macos"))]
            if ui
                .checkbox(&mut self.open_at_login, quiet(if cfg!(windows) { "Open at sign-in" } else { "Open at login" }))
                .on_hover_text(if cfg!(windows) {
                    "Start hidden in the notification area when you sign in to Windows"
                } else {
                    "Start hidden in the menu bar when you log in to this Mac"
                })
                .changed()
            {
                if !login::set_enabled(self.open_at_login) {
                    self.open_at_login = !self.open_at_login;
                }
            }
            if self.own_installed {
                let mut on = !self.own_device_off;
                if ui
                    .checkbox(&mut on, quiet("Channel Router device"))
                    .on_hover_text("Show a device named Channel Router to other apps while this app is open")
                    .changed()
                {
                    own_device_wanted = Some(on);
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            {
                let mut on = !self.update_check_off;
                if ui
                    .checkbox(&mut on, quiet("Check for updates"))
                    .on_hover_text("Look once a day on GitHub for a new version")
                    .changed()
                {
                    self.update_check_off = !on;
                    self.updates.set_enabled(on);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // No button to look for devices again: the app does that by itself.
                ui.hyperlink_to("Help", HELP_URL);
                #[cfg(any(windows, target_os = "macos"))]
                self.updates.version(ui);
            });
        });

        // The life of the app, on the last line. Closing the window only hides it, so
        // the line says so, and ending the app sits beside the sentence that explains
        // why it needs a button of its own.
        #[cfg(any(windows, target_os = "macos"))]
        if self.tray.is_some() {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let note = if any_wanted {
                    "Closing this window keeps routing going in the background."
                } else {
                    "Closing this window keeps the app in the background."
                };
                ui.label(egui::RichText::new(note).size(12.5).color(theme::MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(quiet("Quit Channel Router")).on_hover_text("Stops routing and ends the app").clicked() {
                        self.quit.store(true, Ordering::Relaxed);
                    }
                });
            });
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = any_wanted;
        if let Some(on) = own_device_wanted {
            self.set_own_device(on);
        }
    }

    fn take_block_ranges(&mut self) {
        while let Ok(answer) = self.block_lookups.inbox.try_recv() {
            // An answer for an output the user has since moved away from is stale.
            for route in self.routes.iter_mut().filter(|r| r.settings.output == answer.output) {
                route.block_range = answer.range;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Started at sign-in: go straight to the notification area or the menu bar.
        #[cfg(any(windows, target_os = "macos"))]
        if self.hide_frames > 0 && self.tray.is_some() {
            self.hide_frames -= 1;
            tray::set_window_visible(false);
            ctx.request_repaint();
        }

        #[cfg(any(windows, target_os = "macos"))]
        if self.updates.poll() {
            self.quit.store(true, Ordering::Relaxed);
        }

        // Delete removes the wire of the selected input.
        let mut key_remap = None;
        if let Some((i, c)) = self.routes.iter().enumerate().find_map(|(i, r)| r.armed.map(|c| (i, c))) {
            if ctx.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
                self.routes[i].disconnect(c);
                key_remap = Some(i);
            }
        }

        // Closing the window hides it; the menu of the icon quits.
        #[cfg(any(windows, target_os = "macos"))]
        if ctx.input(|i| i.viewport().close_requested()) && self.tray.is_some() && !self.quit.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::set_window_visible(false);
            // Once each time the app runs is enough to learn where it went.
            #[cfg(windows)]
            if let (Some(tray), false) = (&self.tray, self.close_notified) {
                tray::notify_still_running(tray);
                self.close_notified = true;
            }
        }
        if self.quit.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Debug builds can save a picture of the window and quit, to look at a layout:
        // CHANNEL_ROUTER_SCREENSHOT=<file> writes width, height (u32, little endian)
        // and then the RGBA pixels.
        if cfg!(debug_assertions) {
            if let Some(path) = std::env::var_os("CHANNEL_ROUTER_SCREENSHOT") {
                if ctx.cumulative_frame_nr() == 120 {
                    let shot = egui::ScreenshotCallback::new(move |image| {
                        let mut bytes = Vec::with_capacity(8 + image.pixels.len() * 4);
                        bytes.extend_from_slice(&(image.width() as u32).to_le_bytes());
                        bytes.extend_from_slice(&(image.height() as u32).to_le_bytes());
                        bytes.extend(image.pixels.iter().flat_map(|p| p.to_array()));
                        let _ = std::fs::write(&path, bytes);
                        std::process::exit(0);
                    });
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(shot));
                }
                ctx.request_repaint();
            }
        }

        self.follow_devices();
        self.take_block_ranges();
        let states: Vec<State> = self.routes.iter().map(|r| r.service.state()).collect();
        for (route, state) in self.routes.iter_mut().zip(&states) {
            route.update_meters(state, &self.devices);
        }
        let mut remapped: Vec<bool> = (0..self.routes.len()).map(|i| key_remap == Some(i)).collect();
        let mut removed = None;
        let mut added = false;
        let mut opened = None;

        let panel = egui::Frame::new().fill(theme::GROUND).inner_margin(egui::Margin::symmetric(18, 16));
        egui::CentralPanel::default().frame(panel).show(ui, |ui| {
            let scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if !self.devices.has_virtual_cable() {
                    self.setup_notice(ui);
                    ui.add_space(8.0);
                }
                #[cfg(any(windows, target_os = "macos"))]
                if self.updates.notice(ui) {
                    ui.add_space(8.0);
                }
                let count = self.routes.len();
                if count > 1 {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (i, (route, state)) in self.routes.iter().zip(&states).enumerate() {
                            let (dot, note) = route.tab_look(state);
                            let tab = route_tab(ui, i == self.current, &format!("Route {}", i + 1), dot, Some(&note));
                            if tab.on_hover_text(route_summary(&route.settings)).clicked() {
                                opened = Some(i);
                            }
                        }
                        if add_tab(ui).on_hover_text("Add a route").clicked() {
                            added = true;
                        }
                    });
                    ui.add_space(2.0);
                    ui.separator();
                    ui.add_space(6.0);
                }
                let i = self.current;
                let shares = self.shares_output_with(i);
                let route = &mut self.routes[i];
                ui.push_id(("route", i), |ui| {
                    if route.header(ui, &states[i], count > 1, &self.block_lookups) {
                        removed = Some(i);
                    }
                    ui.add_space(6.0);
                    remapped[i] |= route.patch(ui, &self.devices, states[i].wanted);
                    route.cautions(ui, &self.devices, shares);
                    route.hint(ui, &self.devices);
                });
                if count == 1 {
                    ui.add_space(4.0);
                    if ui
                        .link(egui::RichText::new("Add a route").size(12.5))
                        .on_hover_text("Route another device, or the same one, to another output at the same time")
                        .clicked()
                    {
                        added = true;
                    }
                }
                ui.add_space(8.0);
                let any_wanted = states.iter().any(|s| s.wanted);
                self.controls(ui, any_wanted);
            });
            // Grow or shrink the window to its content, so nothing important ends up
            // below the fold when a notice, a second device or a route adds rows.
            let needed = (scroll.content_size.y + 34.0).clamp(300.0, 900.0);
            if (needed - self.fitted_height).abs() > 1.0 {
                self.fitted_height = needed;
                let width = ctx.content_rect().width();
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(width, needed)));
            }
        });

        // A change of device or wiring takes effect immediately while routing.
        for ((route, state), remap) in self.routes.iter_mut().zip(&states).zip(&remapped) {
            if *remap && state.wanted {
                route.start();
            }
        }
        if let Some(i) = opened {
            self.show_route(i);
        }
        if let Some(i) = removed {
            self.routes.remove(i);
            self.show_route(i.min(self.routes.len() - 1));
        }
        if added {
            self.add_route();
            self.show_route(self.routes.len() - 1);
        }
        let settings = self.settings();
        if settings != self.saved {
            save_settings(&settings);
            self.saved = settings;
        }
        // Meters need frequent redraws; waiting only needs an occasional look.
        if states.iter().any(|s| s.running.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if states.iter().any(|s| s.wanted) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}


/// Whether this is the only running copy of the app.
enum Instance {
    /// It is. The lock, when there is one, has to be kept for as long as the app runs.
    Only(Option<std::fs::File>),
    /// Another copy is already running. It left a note: where its program is, and on
    /// a second line its process ID.
    Second(String),
}

/// Finds out whether another copy of the app is running, and claims the place if not.
/// Two copies would both play into the same device, and the one that quits would take
/// the "Channel Router" device away from the other.
///
/// The claim is a locked file next to the settings. The system releases it when the
/// process ends, however it ends, so a crash never leaves the app locked out. If the
/// file cannot be made or locked for some other reason, the app starts anyway.
fn claim_instance() -> Instance {
    let Some(path) = settings_path().map(|p| p.with_file_name("instance.lock")) else {
        return Instance::Only(None);
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(mut file) = std::fs::File::options().create(true).truncate(false).read(true).write(true).open(&path) else {
        return Instance::Only(None);
    };
    use std::io::{Read, Write};
    match file.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut running = String::new();
            let _ = file.read_to_string(&mut running);
            Instance::Second(running)
        }
        _ => {
            // Note where this copy lives and which process it is, so a later start can
            // bring it to the front or close it.
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let note = format!("{exe}\n{}\n", std::process::id());
            let _ = file.set_len(0).and_then(|()| file.write_all(note.as_bytes()));
            Instance::Only(Some(file))
        }
    }
}

/// Brings the window of the copy that is already running to the front. `note` is
/// what that copy wrote into the lock file.
fn show_running_instance(note: &str) {
    #[cfg(windows)]
    {
        let _ = note;
        tray::set_window_visible(true);
    }
    // On macOS the running copy is asked to show its window, which may be hidden. A
    // copy too old to listen is brought to the front by opening the app bundle it
    // came from, if it came from one.
    #[cfg(target_os = "macos")]
    if !single_instance::request("show") {
        let program = note.lines().next().unwrap_or("");
        if let Some(end) = program.find(".app/") {
            let _ = std::process::Command::new("/usr/bin/open").arg(&program[..end + 4]).status();
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = note;
}

/// Decides what a start does when another copy is already running. `None` means this
/// copy ends; otherwise it has taken the place of the other and holds the lock.
#[cfg(any(windows, target_os = "macos"))]
fn second_start(program: &str, minimized: bool) -> Option<Option<std::fs::File>> {
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    let quiet = has(EXIT_IF_RUNNING_FLAG) || minimized;
    // The flags answer in advance; otherwise the user is asked.
    let replace = has(REPLACE_FLAG) || (!quiet && single_instance::ask_to_replace());
    if !replace {
        if !quiet {
            show_running_instance(program);
        }
        return None;
    }
    #[cfg(windows)]
    single_instance::end_running();
    #[cfg(target_os = "macos")]
    single_instance::end_running(program);
    // The lock is free once the other copy is gone.
    let until = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        if let Instance::Only(lock) = claim_instance() {
            return Some(lock);
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn second_start(program: &str, minimized: bool) -> Option<Option<std::fs::File>> {
    if !minimized {
        show_running_instance(program);
    }
    None
}

fn main() -> eframe::Result {
    // At sign-in the app starts hidden; its icon in the notification area or the menu
    // bar opens the window.
    let minimized = cfg!(any(windows, target_os = "macos")) && std::env::args().any(|a| a == MINIMIZED_FLAG);
    // Only one copy runs. What a second start does: it ends, and shows the window of
    // the running copy, which may be hidden. The user can also have it close the
    // running copy and take its place; see `second_start`. The quiet start at sign-in
    // never asks and never shows anything.
    let _lock = match claim_instance() {
        Instance::Only(lock) => lock,
        Instance::Second(program) => match second_start(&program, minimized) {
            Some(lock) => lock,
            None => return Ok(()),
        },
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(WINDOW_TITLE)
        .with_inner_size([800.0, 392.0])
        .with_min_inner_size([720.0, 360.0]);
    // The icon of the window itself: the title bar and the taskbar. On macOS the app
    // bundle's icon is used instead.
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(WINDOW_TITLE, options, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, minimized)))))
}

#[cfg(test)]
mod tests {
    use super::{windows_block_options, capture_side_name, default_sources, drifts, latency_text, meter_fraction, toggle_wire, RouteSettings, Settings};
    use channel_router::engine::Latency;
    #[cfg(windows)]
    #[test]
    fn reads_the_program_out_of_a_sign_in_command() {
        use super::login::target_of;
        assert_eq!(target_of(r#""C:\Program Files\Channel Router\channel-router.exe" --minimized"#), r"C:\Program Files\Channel Router\channel-router.exe");
        assert_eq!(target_of(r"C:\Apps\channel-router.exe --minimized"), r"C:\Apps\channel-router.exe");
        assert_eq!(target_of(""), "");
    }
    #[test]
    fn windows_offers_only_block_sizes_the_output_accepts() {
        // VB-CABLE accepts 128 to 480 frames.
        assert_eq!(windows_block_options(Some((128, 480))), vec![128, 192, 256, 384, 480]);
        // A device with an odd range still gets its own limits.
        assert_eq!(windows_block_options(Some((160, 441))), vec![160, 192, 256, 384, 441]);
        // One size only, or unknown: nothing to choose.
        assert!(windows_block_options(None).is_empty());
    }

    #[test]
    fn two_devices_drift_only_when_both_are_wired() {
        // Two inputs on the first device, one on the second.
        assert!(drifts(&[vec![0], vec![2]], 2, 3));
        assert!(drifts(&[vec![0], vec![], vec![2]], 2, 3));
        assert!(drifts(&[vec![0, 2], vec![]], 2, 3));
        assert!(!drifts(&[vec![0], vec![1]], 2, 3));
        assert!(!drifts(&[vec![], vec![2]], 2, 3));
        assert!(!drifts(&[vec![0], vec![1]], 2, 2));
    }

    #[test]
    fn wiring_an_input_moves_it_and_clicking_again_removes_it() {
        let mut sources = vec![vec![2], vec![0, 1]];
        // Move In 2 from Ch 2 to Ch 1.
        toggle_wire(&mut sources, 1, 0);
        assert_eq!(sources, [vec![1, 2], vec![0]]);
        // Click the channel it is wired to: disconnect.
        toggle_wire(&mut sources, 1, 0);
        assert_eq!(sources, [vec![2], vec![0]]);
        // Connect an unused input.
        toggle_wire(&mut sources, 1, 1);
        assert_eq!(sources, [vec![2], vec![0, 1]]);
        toggle_wire(&mut sources, 1, 3);
        assert_eq!(sources, [vec![2], vec![0], vec![], vec![1]]);
    }

    #[test]
    fn wires_past_the_second_channel_are_kept_apart_and_trimmed() {
        let mut route = RouteSettings::default();
        route.set_wires(vec![vec![2], vec![0], vec![], vec![1], vec![]]);
        assert_eq!(route.sources, [vec![2], vec![0]]);
        assert_eq!(route.more_sources, [vec![], vec![1]]);
        assert_eq!(route.wires(), [vec![2], vec![0], vec![], vec![1]]);
        route.set_wires(vec![vec![1]]);
        assert_eq!(route.sources, [vec![1], vec![]]);
        assert!(route.more_sources.is_empty());
    }

    /// The fields version 0.2.0 needs to read a settings file. Without any of them it
    /// overwrites the file with defaults.
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Earlier {
        input: String,
        output: String,
        sources: [Vec<usize>; 2],
        sum: bool,
        start_on_launch: bool,
    }

    #[test]
    fn earlier_versions_still_read_settings_with_several_routes() {
        let mut first = RouteSettings { input: "iRig HD X".into(), output: "CABLE Input".into(), routing_on: true, ..Default::default() };
        first.set_wires(vec![vec![2], vec![0, 1], vec![2]]);
        let second = RouteSettings { input: "Mic".into(), output: "BlackHole 16ch".into(), ..Default::default() };
        let settings = Settings { first, more_routes: vec![second], ..Default::default() };
        let json = serde_json::to_string(&settings).unwrap();
        let earlier: Earlier = serde_json::from_str(&json).unwrap();
        assert_eq!((earlier.input.as_str(), earlier.sources, earlier.start_on_launch), ("iRig HD X", [vec![2], vec![0, 1]], true));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert!(back == settings);
        assert_eq!(back.routes().len(), 2);
    }

    #[test]
    fn settings_of_earlier_versions_become_one_route() {
        let json = r#"{"input":"iRig","input2":"","output":"CABLE Input","sources":[[2],[0,1]],"sum":false,"start_on_launch":true,"own_device_off":false,"block_frames":256}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        let routes = settings.routes();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].wires(), [vec![2], vec![0, 1]]);
        assert!(routes[0].routing_on);
        assert_eq!(routes[0].block_frames, 256);
    }

    #[test]
    fn latency_is_told_in_parts_when_measured() {
        let measured = Latency { total_ms: 12.4, buffer_ms: 5.3, measured: true };
        let (total, parts, details) = latency_text(&measured, Some((11.8, 13.0)), (480, 256), 48_000);
        assert_eq!(total, "12 ms");
        assert_eq!(parts, "(5 ms here, 7 ms in the devices)");
        assert!(details.contains("11.8 to 13.0 ms"));
        assert!(details.contains("input 480 frames (10.0 ms)"));

        let estimated = Latency { total_ms: 5.3, buffer_ms: 5.3, measured: false };
        let (_, parts, details) = latency_text(&estimated, None, (0, 0), 48_000);
        assert_eq!(parts, "(only the time here)");
        assert!(!details.contains("Blocks"));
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
        assert_eq!(capture_side_name("Channel Router"), "Channel Router");
        assert_eq!(capture_side_name(""), "the virtual cable");
    }
}
