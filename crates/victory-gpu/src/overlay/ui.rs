//! What the overlay shows: the compact HUD in the upper left corner and the
//! menu (tabs: stats, lighting, switches, diagnostics, title), built with
//! egui from a [`Stats`] snapshot the presenter's panel takes
//! (`host/panel.rs`).
//!
//! The look ([`apply_style`]): night-blue, nearly black translucent cards,
//! light text in three sizes, and the sunset's pink to orange and a teal
//! used sparingly (the active tab, slider fills, switches that are on,
//! headings' marks, good numbers).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use egui::epaint::{CornerRadius, Mesh, Shadow};
use egui::{Align, Align2, Color32, FontId, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

use super::feed::TitleKnob;
use crate::live::{Entry, Kind};

/// egui has a text field's keyboard focus (Esc is then its, not the menu's).
static WANTS_KEYBOARD: AtomicBool = AtomicBool::new(false);

pub(crate) fn wants_keyboard() -> bool {
    WANTS_KEYBOARD.load(Relaxed)
}

pub(crate) fn set_wants_keyboard(wants: bool) {
    WANTS_KEYBOARD.store(wants, Relaxed);
}

/// The seconds of frames the graph shows.
pub(crate) const GRAPH_SECONDS: f32 = 10.0;

// The palette.
const NIGHT: Color32 = Color32::from_rgba_premultiplied(9, 10, 20, 236);
const CARD: Color32 = Color32::from_rgba_premultiplied(22, 24, 44, 200);
const CARD_EDGE: Color32 = Color32::from_rgba_premultiplied(18, 18, 26, 26);
const TEXT: Color32 = Color32::from_rgb(232, 235, 245);
const DIM: Color32 = Color32::from_rgb(150, 156, 180);
const FAINT: Color32 = Color32::from_rgb(98, 104, 132);
const PINK: Color32 = Color32::from_rgb(255, 79, 163);
const ORANGE: Color32 = Color32::from_rgb(255, 154, 60);
const TEAL: Color32 = Color32::from_rgb(47, 214, 200);
const AMBER: Color32 = Color32::from_rgb(255, 196, 87);
const BAD: Color32 = Color32::from_rgb(255, 92, 122);

fn gray_alpha(gray: u8, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(gray, gray, gray, alpha)
}

/// The overlay's look, put on a context once.
pub(crate) fn apply_style(ctx: &egui::Context) {
    use egui::TextStyle;
    ctx.set_visuals(egui::Visuals::dark());
    ctx.style_mut(|s| {
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
        let sp = &mut s.spacing;
        sp.item_spacing = vec2(8.0, 7.0);
        sp.button_padding = vec2(10.0, 5.0);
        sp.window_margin = Margin::same(16);
        sp.interact_size = vec2(36.0, 24.0);
        sp.slider_width = 150.0;
        sp.combo_width = 150.0;
        sp.icon_width = 16.0;
        sp.scroll.bar_width = 6.0;
        sp.scroll.floating = true;
        let v = &mut s.visuals;
        v.window_fill = NIGHT;
        v.panel_fill = NIGHT;
        v.window_stroke = Stroke::new(1.0f32, gray_alpha(255, 22));
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(140) };
        v.popup_shadow = Shadow { offset: [0, 6], blur: 16, spread: 0, color: Color32::from_black_alpha(120) };
        v.extreme_bg_color = Color32::from_rgba_premultiplied(5, 6, 12, 230);
        v.faint_bg_color = gray_alpha(255, 6);
        v.code_bg_color = gray_alpha(255, 10);
        v.hyperlink_color = TEAL;
        v.selection.bg_fill = PINK.gamma_multiply(0.75);
        v.selection.stroke = Stroke::new(1.0f32, TEXT);
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        let radius = CornerRadius::same(7);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = CARD;
        w.noninteractive.weak_bg_fill = CARD;
        w.noninteractive.bg_stroke = Stroke::new(1.0f32, gray_alpha(255, 14));
        w.noninteractive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.noninteractive.corner_radius = radius;
        w.inactive.bg_fill = Color32::from_rgb(34, 36, 62);
        w.inactive.weak_bg_fill = Color32::from_rgb(30, 32, 56);
        w.inactive.bg_stroke = Stroke::new(1.0f32, gray_alpha(255, 16));
        w.inactive.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.inactive.corner_radius = radius;
        w.hovered.bg_fill = Color32::from_rgb(46, 48, 82);
        w.hovered.weak_bg_fill = Color32::from_rgb(42, 44, 76);
        w.hovered.bg_stroke = Stroke::new(1.0f32, PINK.gamma_multiply(0.6));
        w.hovered.fg_stroke = Stroke::new(1.5f32, Color32::WHITE);
        w.hovered.corner_radius = radius;
        w.hovered.expansion = 0.0;
        w.active.bg_fill = Color32::from_rgb(56, 58, 98);
        w.active.weak_bg_fill = Color32::from_rgb(52, 54, 92);
        w.active.bg_stroke = Stroke::new(1.0f32, PINK);
        w.active.fg_stroke = Stroke::new(1.5f32, Color32::WHITE);
        w.active.corner_radius = radius;
        w.active.expansion = 0.0;
        w.open = w.active;
    });
}

/// The translator threads' numbers, per frame over the last second
/// (`crate::list::thin`).
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Translators {
    pub(crate) calls: f64,
    pub(crate) ms: f64,
    pub(crate) lists: f64,
    pub(crate) abandoned: f64,
    pub(crate) late_lists: f64,
    pub(crate) late_ms: f64,
    pub(crate) latest_ms: f64,
}

/// Frame generation's rates over the last second (`crate::framegen`).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Generation {
    /// Frames the swap chain presented, real and generated.
    pub(crate) presented_fps: f64,
    /// The game's own frames.
    pub(crate) real_fps: f64,
    /// `presented_fps` is the swap chain's count, not real frames times the
    /// share of them a frame was generated for.
    pub(crate) measured: bool,
    /// The share of real frames a frame was generated before.
    pub(crate) share: f64,
    /// The share of generated frames given the HUD-less picture (the
    /// title's UI kept out of interpolation).
    pub(crate) hudless: f64,
}

/// What the overlay shows, taken a few times a second.
#[derive(Clone, Default)]
pub(crate) struct Stats {
    pub(crate) fps: f64,
    pub(crate) frame_ms: f64,
    pub(crate) p90_ms: f64,
    pub(crate) low1_fps: f64,
    pub(crate) max_ms: f64,
    /// The card's busy share (percent) and the milliseconds that is a frame.
    pub(crate) card_busy: f64,
    pub(crate) card_ms: f64,
    /// The submitting thread's work per frame.
    pub(crate) submit_ms: f64,
    /// Copies and texture refreshes per frame (ms).
    pub(crate) copies_ms: f64,
    pub(crate) textures_ms: f64,
    /// Recording the title's lists into ours per frame, all threads
    /// (diagnostics builds: `crate::copystat`).
    pub(crate) record_ms: Option<f64>,
    pub(crate) draws: u64,
    pub(crate) dropped: u64,
    pub(crate) size: (u32, u32),
    pub(crate) gpu_name: String,
    pub(crate) cpu_name: String,
    pub(crate) cpu_pct: f32,
    pub(crate) cores_pct: Vec<f32>,
    /// Bytes. A failed query is `None`, not 0.
    pub(crate) vram_local: Option<(u64, u64)>,
    pub(crate) vram_dedicated: Option<u64>,
    pub(crate) vram_shared: Option<u64>,
    pub(crate) vram_parts: [u64; 4],
    pub(crate) vram_other: Option<u64>,
    pub(crate) commit: u64,
    pub(crate) ram_used: u64,
    pub(crate) ram_total: u64,
    pub(crate) commit_used: u64,
    pub(crate) commit_total: u64,
    pub(crate) translators: Option<Translators>,
    /// Slots, due, waiting for memory, partly uploaded, oldest due (frames);
    /// uploads and bytes since the start.
    pub(crate) texture_queue: [u64; 5],
    pub(crate) texture_uploads: (u64, u64),
    /// Being made; made, loaded, started early (since the start); by path
    /// (library, library recompiled, driver cache, fresh): count, us, longest
    /// us; shader cache hits and misses.
    pub(crate) pipelines_making: u64,
    pub(crate) pipelines: [u64; 3],
    pub(crate) pipeline_paths: [[u64; 3]; 4],
    pub(crate) shader_cache: (u64, u64),
    /// Our frame clock's interval and the title's (ms).
    pub(crate) interval_ms: Option<f64>,
    pub(crate) title_interval_ms: Option<f64>,
    /// Frame times (ms) and when (seconds since the overlay began).
    pub(crate) history: VecDeque<(f32, f32)>,
    pub(crate) now: f32,
    /// With FSR frame generation's swap chain: its rates (`fps` above is the
    /// game's frames).
    pub(crate) generation: Option<Generation>,
}

/// The frame rate the HUD shows big, and what it says under "FPS": the
/// presented frames while frames are generated (the game's below), else the
/// game's.
pub(crate) fn shown_rate(s: &Stats) -> (f64, Option<String>) {
    match s.generation {
        Some(g) if g.share > 0.0 => {
            // (Estimated: the swap chain's count was not to be had.)
            let estimated = if g.measured { "" } else { " · est." };
            (g.presented_fps, Some(format!("real {:.0}{estimated}", g.real_fps)))
        }
        _ => (s.fps, None),
    }
}

/// What the menu asks the presenter to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    /// The counters to the log now.
    DumpCounters,
    /// The video memory's use to the log now.
    LogVideoMemory,
    /// The pipeline library saved now.
    SavePipelines,
    /// A frame recorded (`VICTORY_RECORD`'s trigger file).
    Record,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Tab {
    #[default]
    Stats,
    Lighting,
    Switches,
    Diagnostics,
    Title,
    Cheats,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Stats, "Stats"),
    (Tab::Lighting, "Lighting"),
    (Tab::Switches, "Switches"),
    (Tab::Diagnostics, "Tools"),
    (Tab::Title, "Game settings"),
    (Tab::Cheats, "Cheats"),
];

/// The tabs shown: the Cheats tab only once it is switched on
/// (`VICTORY_CHEATS`, Switches → Overlay).
fn shown_tabs() -> impl Iterator<Item = (Tab, &'static str)> {
    let cheats = crate::live::CHEATS.get();
    TABS.into_iter().filter(move |(t, _)| *t != Tab::Cheats || cheats)
}

/// The menu's own state between frames.
#[derive(Default)]
pub(crate) struct MenuState {
    pub(crate) tab: Tab,
    pub(crate) note: Option<(String, f32)>,
    /// The title's levels chosen and not applied yet.
    pub(crate) title_edits: Vec<(&'static str, u32)>,
    /// How high the tab's content was the frame before (points).
    pub(crate) content_height: f32,
    /// The FSR upscaler chosen for the next start: profile (`off`,
    /// `quality`, `balanced`, `performance`) and version (`3`, `4`), read
    /// from the saved settings once.
    pub(crate) fsr_next: Option<(String, String)>,
}

/// The FSR profiles the menu offers for the next start: saved value, label.
const FSR_PROFILES: [(&str, &str); 4] =
    [("off", "Off (the game's own)"), ("quality", "Quality · 2560×1440"), ("balanced", "Balanced · 2258×1270"), ("performance", "Performance · 1920×1080")];
const FSR_VERSIONS: [(&str, &str); 2] = [("3", "FSR 3.1"), ("4", "FSR 4 where the card has it")];

/// What the saved settings say for the next start (`fsr_profile`,
/// `fsr_version`), with the defaults (off, 3) for anything else.
pub(crate) fn fsr_next(profile: Option<&str>, version: Option<&str>) -> (String, String) {
    let pick = |v: Option<&str>, choices: &[(&str, &str)], default: &str| {
        let v = v.map(str::trim).unwrap_or(default);
        choices.iter().find(|(k, _)| *k == v).map_or(default, |(k, _)| *k).to_owned()
    };
    (pick(profile, &FSR_PROFILES, "off"), pick(version, &FSR_VERSIONS, "3"))
}

pub(crate) fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn gib_or(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "N/A".to_owned(), |b| format!("{:.1}", gib(b)))
}

/// The video memory lines: the process's use against the system's budget,
/// and the card's capacity and the shared memory used.
pub(crate) fn video_memory_lines(local: Option<(u64, u64)>, dedicated: Option<u64>, shared: Option<u64>) -> [String; 2] {
    [
        format!("{} of {} GiB budget", gib_or(local.map(|s| s.0)), gib_or(local.map(|s| s.1))),
        format!("capacity {} GiB · shared {} GiB", gib_or(dedicated), gib_or(shared)),
    ]
}

/// Good, so so, bad: for frames a second.
fn fps_color(fps: f64) -> Color32 {
    if fps >= 28.0 {
        TEAL
    } else if fps >= 18.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a frame time (ms).
fn frame_color(ms: f32) -> Color32 {
    if ms <= 38.0 {
        TEAL
    } else if ms <= 72.0 {
        AMBER
    } else {
        BAD
    }
}

/// For a share that is worse as it grows (percent): warn and bad from.
fn share_color(pct: f64, warn: f64, bad: f64) -> Color32 {
    if pct >= bad {
        BAD
    } else if pct >= warn {
        AMBER
    } else {
        TEXT
    }
}

/// A horizontal band from `left` to `right` colour.
fn gradient(painter: &egui::Painter, rect: Rect, left: Color32, right: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), left);
    mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right);
    mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A vertical band from `top` to `bottom` colour.
fn vertical_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// The sunset line: pink to orange, `height` high.
fn sunset_line(ui: &mut egui::Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    gradient(ui.painter(), rect, PINK, ORANGE);
}

/// A card: a section with a heading and a mark of the sunset's colour.
fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0f32, CARD_EDGE))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            if !title.is_empty() {
                ui.horizontal(|ui| {
                    let (mark, _) = ui.allocate_exact_size(vec2(3.0, 14.0), Sense::hover());
                    vertical_gradient(ui.painter(), mark, PINK, ORANGE);
                    ui.label(RichText::new(title).size(15.0).color(TEXT));
                });
                ui.add_space(2.0);
            }
            add(ui)
        })
        .inner
}

/// A row of a name (dim) and a value (right-aligned).
fn kv(ui: &mut egui::Ui, key: &str, value: impl Into<String>, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(13.0).color(DIM));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value.into()).size(13.0).color(color));
        });
    });
}

/// A switch that slides on and off; true if it changed.
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = rect.height() / 2.0;
        let off_fill = Color32::from_rgb(40, 42, 70);
        let fill = lerp_color(off_fill, TEAL.gamma_multiply(0.85), t);
        let p = ui.painter();
        p.rect(rect, radius, fill, Stroke::new(1.0f32, gray_alpha(255, if response.hovered() { 50 } else { 20 })), StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        p.circle(pos2(x, rect.center().y), radius - 3.5, Color32::WHITE, Stroke::NONE);
    }
    response
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A small button that takes little room.
fn small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(11.5).color(DIM))
            .fill(gray_alpha(255, 8))
            .stroke(Stroke::new(1.0f32, gray_alpha(255, 18)))
            .corner_radius(6.0)
            .min_size(vec2(0.0, 20.0)),
    )
}

/// The main button of a card (pink).
fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(13.5).color(Color32::WHITE))
            .fill(PINK.gamma_multiply(0.85))
            .stroke(Stroke::new(1.0f32, ORANGE.gamma_multiply(0.6)))
            .corner_radius(8.0)
            .min_size(vec2(96.0, 28.0)),
    )
}

/// A secondary button.
fn button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(13.5)).corner_radius(8.0).min_size(vec2(0.0, 28.0)))
}

/// The frame times of the last [`GRAPH_SECONDS`], newest on the right: a
/// teal line over a fading fill, frames over 72 ms marked.
fn graph(ui: &mut egui::Ui, stats: &Stats, height: f32, guides: bool) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, Color32::from_rgba_premultiplied(4, 5, 12, 150));
    let peak = stats.history.iter().map(|h| h.1).fold(40.0f32, f32::max).min(250.0);
    let top = [50.0f32, 100.0, 133.0, 200.0, 250.0].into_iter().find(|t| peak <= *t).unwrap_or(250.0);
    let y = |ms: f32| rect.bottom() - 3.0 - (ms / top).clamp(0.0, 1.0) * (rect.height() - 6.0);
    for (ms, text) in [(16.7f32, "60"), (33.3, "30"), (66.7, "15")] {
        if ms < top {
            let at = y(ms);
            painter.line_segment([pos2(rect.left() + 4.0, at), pos2(rect.right() - 4.0, at)], Stroke::new(1.0f32, gray_alpha(255, 14)));
            if guides && (ms / top > 0.2) {
                painter.text(pos2(rect.right() - 6.0, at - 1.0), Align2::RIGHT_BOTTOM, format!("{text} fps"), FontId::proportional(9.5), FAINT);
            }
        }
    }
    let x = |t: f32| rect.right() - 2.0 - (stats.now - t) / GRAPH_SECONDS * (rect.width() - 4.0);
    let points: Vec<Pos2> = stats
        .history
        .iter()
        .filter(|(t, _)| stats.now - t <= GRAPH_SECONDS)
        .map(|&(t, ms)| pos2(x(t), y(ms)))
        .collect();
    if points.len() >= 2 {
        let mut fill = Mesh::default();
        let base = rect.bottom() - 2.0;
        for p in &points {
            fill.colored_vertex(*p, TEAL.gamma_multiply(0.28));
            fill.colored_vertex(pos2(p.x, base), TEAL.gamma_multiply(0.0));
        }
        for i in 0..points.len() as u32 - 1 {
            let (a, b, c, d) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
            fill.add_triangle(a, b, c);
            fill.add_triangle(c, b, d);
        }
        painter.add(egui::Shape::mesh(fill));
        painter.add(egui::Shape::line(points, Stroke::new(1.5f32, TEAL)));
    }
    for &(t, ms) in stats.history.iter().filter(|(t, ms)| stats.now - t <= GRAPH_SECONDS && *ms > 72.0) {
        painter.circle_filled(pos2(x(t), y(ms)), 2.2, frame_color(ms));
    }
}

/// The compact HUD in the upper left corner.
pub(crate) fn hud(ctx: &egui::Context, stats: &Stats) {
    egui::Area::new(egui::Id::new("victory hud"))
        .anchor(Align2::LEFT_TOP, vec2(16.0, 16.0))
        .interactable(false)
        .order(egui::Order::Background)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_premultiplied(8, 9, 18, 205))
                .stroke(Stroke::new(1.0f32, gray_alpha(255, 18)))
                .corner_radius(12.0)
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(214.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        let (fps, real) = shown_rate(stats);
                        ui.label(RichText::new(format!("{fps:.0}")).size(32.0).color(fps_color(fps)));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add_space(if real.is_some() { 4.0 } else { 6.0 });
                            ui.label(RichText::new("FPS").size(10.5).color(DIM));
                            if let Some(real) = real {
                                ui.label(RichText::new(real).size(10.0).color(DIM));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.vertical(|ui| {
                                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                                    ui.label(RichText::new(format!("{:.1} ms", stats.frame_ms)).size(13.0).color(TEXT));
                                    ui.label(
                                        RichText::new(format!("p90 {:.0} · max {:.0}", stats.p90_ms, stats.max_ms))
                                            .size(10.5)
                                            .color(DIM),
                                    );
                                });
                            });
                        });
                    });
                    graph(ui, stats, 34.0, false);
                    ui.add_space(3.0);
                    let row = |ui: &mut egui::Ui, key: &str, value: String, color: Color32| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(key).size(11.5).color(DIM));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(value).size(11.5).color(color));
                            });
                        });
                    };
                    row(ui, "GPU busy", format!("{:.0}% · {:.1} ms", stats.card_busy, stats.card_ms), share_color(stats.card_busy, 90.0, 99.0));
                    row(ui, "Submit", format!("{:.1} ms", stats.submit_ms), if stats.submit_ms > 30.0 { AMBER } else { TEXT });
                    if let Some((used, budget)) = stats.vram_local {
                        let pct = used as f64 * 100.0 / budget.max(1) as f64;
                        // (Amber past the policy's line with a few points of
                        // slack, `crate::vram::target_percent`; red past the
                        // budget, where the system moves memory to the PC's.)
                        let warn = (crate::vram::target_percent() + 3) as f64;
                        row(ui, "VRAM", format!("{:.1} / {:.1} GB · {pct:.0}%", gib(used), gib(budget)), share_color(pct, warn, 100.0));
                    }
                    if let Some(t) = stats.translators {
                        row(ui, "Late lists", format!("{:.1} · {:.0} ms", t.late_lists, t.latest_ms), if t.late_lists >= 1.0 { AMBER } else { TEXT });
                    }
                    if stats.pipelines_making > 0 {
                        row(ui, "Pipelines", format!("{} compiling", stats.pipelines_making), AMBER);
                    }
                });
        });
}

/// One number of the stats tab's top row.
fn tile(ui: &mut egui::Ui, width: f32, value: String, unit: &str, label: &str, color: Color32) {
    egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0f32, CARD_EDGE)).corner_radius(10.0).inner_margin(Margin::symmetric(10, 8)).show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.label(RichText::new(value).size(22.0).color(color));
                    ui.label(RichText::new(unit).size(11.0).color(DIM));
                });
                ui.label(RichText::new(label).size(11.0).color(FAINT));
            });
        },
    );
}

/// A bar of `share` (0..1) filled teal, amber from 92%.
fn bar(ui: &mut egui::Ui, share: f64) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, gray_alpha(255, 14));
    let filled = Rect::from_min_size(rect.min, vec2(rect.width() * share.clamp(0.0, 1.0) as f32, rect.height()));
    p.rect_filled(filled, 3.0, if share >= 0.92 { AMBER } else { TEAL });
}

fn stats_tab(ui: &mut egui::Ui, s: &Stats) {
    let gap = ui.spacing().item_spacing.x;
    let width = (ui.available_width() - 3.0 * gap) / 4.0 - 20.0;
    ui.horizontal(|ui| {
        match shown_rate(s) {
            (fps, Some(_)) => tile(ui, width, format!("{fps:.0}"), "fps", "presented", fps_color(fps)),
            _ => tile(ui, width, format!("{:.0}", s.fps), "fps", "frame rate", fps_color(s.fps)),
        }
        tile(ui, width, format!("{:.1}", s.frame_ms), "ms", "frame time", frame_color(s.frame_ms as f32));
        tile(ui, width, format!("{:.0}", s.p90_ms), "ms", "90th percentile", frame_color(s.p90_ms as f32));
        tile(ui, width, format!("{:.0}", s.low1_fps), "fps", "1% low", fps_color(s.low1_fps));
    });
    card(ui, "Frame times", |ui| {
        graph(ui, s, 86.0, true);
        ui.label(RichText::new(format!("last {GRAPH_SECONDS:.0} s · worst {:.0} ms", s.max_ms)).size(11.0).color(FAINT));
    });
    card(ui, "Frame", |ui| {
        kv(ui, "GPU busy", format!("{:.0}% · {:.1} ms a frame", s.card_busy, s.card_ms), share_color(s.card_busy, 90.0, 99.0));
        kv(ui, "Submit thread", format!("{:.1} ms", s.submit_ms), TEXT);
        kv(ui, "Copies · textures", format!("{:.1} ms · {:.1} ms", s.copies_ms, s.textures_ms), TEXT);
        if let Some(ms) = s.record_ms {
            kv(ui, "Recording lists", format!("{ms:.1} ms (all threads)"), TEXT);
        }
        kv(ui, "Picture", format!("{} × {} · {} draws", s.size.0, s.size.1, s.draws), TEXT);
        kv(ui, "Upscaler", super::upscaler().unwrap_or_else(|| "the title's own".to_owned()), TEXT);
        if let Some(g) = s.generation {
            let presented = if g.measured { format!("{:.0}", g.presented_fps) } else { format!("about {:.0}", g.presented_fps) };
            kv(
                ui,
                "Frame generation",
                format!("{presented} presented a second · {:.0} the game's · generated before {:.0}% of them", g.real_fps, g.share * 100.0),
                TEXT,
            );
            if g.share > 0.0 {
                kv(
                    ui,
                    "Game's UI kept out",
                    format!("{:.0}% of generated frames (HUD-less picture, VICTORY_FRAMEGEN_HUDLESS)", g.hudless * 100.0),
                    if g.hudless < 0.5 { AMBER } else { TEXT },
                );
            }
        }
        if s.dropped > 0 {
            kv(ui, "Draws skipped", format!("{} a frame", s.dropped), AMBER);
        }
        let clock = match (s.interval_ms, s.title_interval_ms) {
            (Some(now), Some(title)) if (now - title).abs() > 0.01 => format!("{now:.2} ms (game's {title:.2})"),
            (Some(now), _) => format!("{now:.2} ms"),
            _ => "not started".to_owned(),
        };
        kv(ui, "Frame clock", clock, TEXT);
    });
    card(ui, "Translators", |ui| match s.translators {
        Some(t) => {
            kv(ui, "Calls", format!("{:.0} in {:.1} ms (all threads)", t.calls, t.ms), TEXT);
            kv(ui, "Lists", format!("{:.1} · {:.2} left in the middle", t.lists, t.abandoned), TEXT);
            kv(ui, "Submitted before translated", format!("{:.1} · {:.1} ms in all", t.late_lists, t.late_ms), if t.late_lists >= 1.0 { AMBER } else { TEXT });
            kv(ui, "Latest", format!("{:.1} ms", t.latest_ms), TEXT);
        }
        None => {
            ui.label(RichText::new("Off (VICTORY_THIN), or no second counted yet.").size(12.0).color(FAINT));
        }
    });
    card(ui, "Memory", |ui| {
        let [local, capacity] = video_memory_lines(s.vram_local, s.vram_dedicated, s.vram_shared);
        kv(ui, "Video memory", local, TEXT);
        if let Some((used, budget)) = s.vram_local {
            bar(ui, used as f64 / budget.max(1) as f64);
        }
        kv(ui, "", capacity, DIM);
        let [rt, tex, buf, bvh] = s.vram_parts;
        kv(
            ui,
            "Of it",
            format!("targets {:.1} · textures {:.1} · buffers {:.1} · BVH {:.1} · other {}", gib(rt), gib(tex), gib(buf), gib(bvh), gib_or(s.vram_other)),
            DIM,
        );
        kv(ui, "Our commit", format!("{:.1} GiB", gib(s.commit)), TEXT);
        kv(ui, "RAM", format!("{:.1} of {:.1} GiB", gib(s.ram_used), gib(s.ram_total)), TEXT);
        bar(ui, s.ram_used as f64 / s.ram_total.max(1) as f64);
        kv(ui, "System commit", format!("{:.1} of {:.1} GiB", gib(s.commit_used), gib(s.commit_total)), TEXT);
    });
    card(ui, "Textures and pipelines", |ui| {
        let q = s.texture_queue;
        kv(ui, "Texture queue", format!("{} due · {} waiting · {} partly", q[1], q[2], q[3]), if q[2] > 0 { AMBER } else { TEXT });
        kv(ui, "Oldest due", format!("{} frames", q[4]), TEXT);
        kv(ui, "Uploaded", format!("{} · {:.1} GiB", s.texture_uploads.0, gib(s.texture_uploads.1)), TEXT);
        let [made, loaded, early] = s.pipelines;
        kv(ui, "Pipelines compiling", s.pipelines_making.to_string(), if s.pipelines_making > 0 { AMBER } else { TEXT });
        kv(ui, "Pipelines", format!("{made} made · {loaded} loaded · {early} early"), TEXT);
        kv(ui, "Shader cache", format!("{} hits · {} misses", s.shader_cache.0, s.shader_cache.1), TEXT);
        let names = ["From the library", "Library, recompiled", "Driver's cache", "Compiled"];
        for (name, [n, us, most]) in names.iter().zip(s.pipeline_paths) {
            if n > 0 {
                kv(ui, name, format!("{n} · {:.1} ms each · longest {:.0} ms", us as f64 / n as f64 / 1e3, most as f64 / 1e3), DIM);
            }
        }
    });
    card(ui, "Processor", |ui| {
        kv(ui, &s.cpu_name, format!("{:.0}%", s.cpu_pct), TEXT);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let n = s.cores_pct.len().max(1);
        let w = rect.width() / n as f32;
        for (i, pct) in s.cores_pct.iter().enumerate() {
            let x = rect.left() + i as f32 * w;
            let column = Rect::from_min_max(pos2(x + 1.0, rect.top()), pos2(x + w - 1.0, rect.bottom()));
            painter.rect_filled(column, 2.0, gray_alpha(255, 12));
            let fill = Rect::from_min_max(pos2(column.left(), column.bottom() - column.height() * pct / 100.0), column.max);
            painter.rect_filled(fill, 2.0, if *pct >= 85.0 { ORANGE } else { TEAL.gamma_multiply(0.8) });
        }
        kv(ui, "GPU", s.gpu_name.clone(), DIM);
    });
}

/// The row of a live switch: its name, the variable it comes from (small),
/// its control and "Default" while it differs from the start.
fn entry(ui: &mut egui::Ui, e: &Entry) {
    let mut changed = false;
    ui.horizontal(|ui| {
        let names = ui
            .vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(e.label).size(14.0).color(TEXT));
                ui.label(RichText::new(e.name()).size(10.0).monospace().color(FAINT));
            })
            .response;
        names.on_hover_text(e.description);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match e.kind {
                Kind::Bool(b) => {
                    let mut on = b.get();
                    if toggle(ui, &mut on).on_hover_text(e.description).changed() {
                        b.set(on);
                        changed = true;
                    }
                }
                Kind::Number { value, min, max, decimals, unit } => {
                    let mut v = value.get();
                    let suffix = if unit.is_empty() { String::new() } else { format!(" {unit}") };
                    let response = ui.add(
                        egui::Slider::new(&mut v, min..=max)
                            .fixed_decimals(decimals)
                            .suffix(suffix)
                            .clamping(egui::SliderClamping::Never),
                    );
                    if response.changed() {
                        value.store(v);
                        changed = true;
                    }
                    // (A drag changes it every frame: said once let go.)
                    if response.drag_stopped() || (response.changed() && !response.dragged()) {
                        tracing::info!("menu: {} = {}", value.name, value.get());
                    }
                    if e.name() == "VICTORY_FRAME_INTERVAL_MS" {
                        let fps = if v > 0.0 { format!("{:.0} fps", 1000.0 / v) } else { "no cap".to_owned() };
                        ui.label(RichText::new(fps).size(11.5).color(DIM));
                    }
                }
            }
            // Left of the control, so that nothing moves when it shows.
            if ui.add_visible(e.changed(), |ui: &mut egui::Ui| small_button(ui, "Default")).on_hover_text("Back to what the run started with").clicked() {
                e.reset();
            }
        });
    });
    if changed && let Some(apply) = e.apply {
        apply();
    }
}

fn entries_card(ui: &mut egui::Ui, title: &str, group: &str) {
    card(ui, title, |ui| {
        for (i, e) in crate::live::entries().iter().filter(|e| e.group == group).enumerate() {
            if i > 0 {
                ui.add_space(2.0);
            }
            entry(ui, e);
        }
    });
}

fn lighting_tab(ui: &mut egui::Ui, ambient_on: bool) {
    if !ambient_on {
        note(ui, "The indirect light stand-in is off this run (VICTORY_AMBIENT not set at launch, or the game traces its rays). These change nothing until then.", AMBER);
    }
    entries_card(ui, "Indirect light stand-in", "Lighting");
    ui.horizontal(|ui| {
        if button(ui, "Reset lighting").on_hover_text("Every lighting value back to what the run started with (F9)").clicked() {
            crate::ambient::reset();
            tracing::info!("menu: lighting back to what the run started with");
        }
        ui.label(RichText::new("F6 / F7 level · F8 creases · F9 reset").size(11.0).color(FAINT));
    });
}

/// A line of text in a soft band of its colour.
fn note(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(0.12)).corner_radius(8.0).inner_margin(Margin::symmetric(10, 7)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).size(12.0).color(color));
    });
}

fn switches_tab(ui: &mut egui::Ui) {
    entries_card(ui, "Frame pacing", "Frame pacing");
    entries_card(ui, "Pipelines", "Pipelines");
    entries_card(ui, "Textures", "Textures");
    entries_card(ui, "Overlay", "Overlay");
    card(ui, "Set at launch", |ui| {
        ui.label(RichText::new("Read once when the game starts; change them for the next run.").size(11.5).color(FAINT));
        let env = crate::live::environment();
        if env.is_empty() {
            ui.label(RichText::new("No VICTORY_* variable is set.").size(12.0).color(DIM));
        }
        egui::CollapsingHeader::new(RichText::new(format!("{} variables", env.len())).size(12.5).color(DIM)).default_open(false).show(ui, |ui| {
            for (name, value) in env {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).size(11.0).monospace().color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(value).size(11.0).monospace().color(TEXT));
                    });
                });
            }
        });
    });
}

fn diagnostics_tab(ui: &mut egui::Ui, actions: &mut Vec<Action>, state: &mut MenuState, now: f32) {
    let mut row = |ui: &mut egui::Ui, text: &str, help: &str, action: Action, enabled: bool| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(text).size(14.0).color(if enabled { TEXT } else { FAINT }));
                ui.label(RichText::new(help).size(11.0).color(FAINT));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(enabled, egui::Button::new(RichText::new("Run").size(13.0)).corner_radius(8.0).min_size(vec2(64.0, 26.0))).clicked() {
                    actions.push(action);
                    state.note = Some((format!("{text}: done, see the log"), now));
                }
            });
        });
    };
    card(ui, "Log", |ui| {
        row(ui, "Counters to the log", "One line with everything the Stats tab shows", Action::DumpCounters, true);
        row(ui, "Video memory to the log", "Budget, use and what holds it", Action::LogVideoMemory, true);
    });
    card(ui, "Caches and captures", |ui| {
        row(ui, "Save the pipeline library", "As at the end of the run", Action::SavePipelines, true);
        if cfg!(feature = "diagnostics") {
            let record = std::env::var_os("VICTORY_RECORD").is_some_and(|v| !v.is_empty());
            row(
                ui,
                "Record a frame",
                if record { "Writes the recorder's trigger file (once a run)" } else { "Needs VICTORY_RECORD=<folder> at launch" },
                Action::Record,
                record,
            );
        }
    });
    if let Some((text, at)) = &state.note
        && now - at < 4.0
    {
        note(ui, text, TEAL);
    }
}

/// What the menu calls a quality level of the title's, and what its values
/// mean where that is known.
fn knob_label(name: &str) -> &'static str {
    match name {
        "ambientLightingQuality" => "Ambient lighting",
        "directionalShadowQuality" => "Sun shadows",
        "globalIlluminationQuality" => "Global illumination",
        "hairQuality" => "Hair",
        "lightingQuality" => "Lighting",
        "localShadowQuality" => "Local light shadows",
        "mirrorQuality" => "Mirrors",
        "particleQuality" => "Particles",
        "reflectionQuality" => "Reflections",
        "tessellation" => "Tessellation",
        "textureQuality" => "Textures",
        "volumetricsQuality" => "Volumetrics",
        "waterQuality" => "Water",
        "decalQuality" => "Decals",
        "particleLightingQuality" => "Particle lighting",
        "scatteringVolumeQuality" => "Light scattering",
        "terrainQuality" => "Terrain",
        "terrainShadowQuality" => "Terrain shadows",
        "treeQuality" => "Trees",
        "imposterQuality" => "Far trees",
        "volumetricsLightingQuality" => "Volumetric lighting",
        "waterLightingQuality" => "Water lighting",
        "waterReflectionQuality" => "Water reflections",
        "waterRefractionQuality" => "Water refraction",
        "waterSimulationQuality" => "Water simulation",
        "waterTessellationQuality" => "Water tessellation",
        _ => "",
    }
}

/// The text of value `v` of a level.
pub(crate) fn knob_value(name: &str, v: u32) -> String {
    match (name, v) {
        ("directionalShadowQuality", 0) => "1536 px cascades".to_owned(),
        ("directionalShadowQuality", 1) => "1280 px cascades".to_owned(),
        ("directionalShadowQuality", 2) => "2048 px cascades".to_owned(),
        ("directionalShadowQuality", 3) => "4096 px cascades".to_owned(),
        ("localShadowQuality", 0) => "384 px tiles".to_owned(),
        ("localShadowQuality", 1 | 2) => format!("512 px tiles ({v})"),
        ("localShadowQuality", 3) => "1024 px tiles".to_owned(),
        _ => format!("Level {v}"),
    }
}

/// The values offered for a level: up to 3 (the values seen and decoded
/// stay within it), or up to what it holds or held.
fn knob_choices(k: &TitleKnob) -> std::ops::RangeInclusive<u32> {
    0..=k.max.min(3).max(k.value).max(k.start)
}

/// FSR frame generation (live where the run allows it) and the PC upscaler
/// for the next start (its profile sets the game's render size when it
/// loads, so it cannot change while it runs).
fn upscaling_card(ui: &mut egui::Ui, state: &mut MenuState) {
    card(ui, "Upscaling and frame generation", |ui| {
        if let Some(e) = crate::live::entries().iter().find(|e| e.group == "Frame generation") {
            entry(ui, e);
        }
        let (line, live) = crate::framegen::status_line();
        if live {
            ui.label(RichText::new(line).size(11.0).color(FAINT));
        } else {
            note(ui, &line, AMBER);
        }
        ui.add_space(6.0);
        let (profile, version) = state
            .fsr_next
            .get_or_insert_with(|| {
                fsr_next(super::saved("fsr_profile").as_deref(), super::saved("fsr_version").as_deref())
            })
            .clone();
        let mut picked = (profile.clone(), version.clone());
        let label = |choices: &[(&str, &'static str)], v: &str| choices.iter().find(|(k, _)| *k == v).map_or("", |(_, l)| *l);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("PC FSR upscaler").size(14.0).color(TEXT));
                ui.label(RichText::new("next start · VICTORY_FSR_4K").size(10.0).monospace().color(FAINT));
            })
            .response
            .on_hover_text("AMD's PC upscaler in place of the game's, 3840×2160 out. The profile sets the game's render size when it loads: it applies at the next start. -Fsr3 / -Fsr4K (VICTORY_FSR_4K, VICTORY_FSR_VERSION) at launch take precedence.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("fsr version").selected_text(label(&FSR_VERSIONS, &picked.1)).width(150.0).show_ui(ui, |ui| {
                    for (k, l) in FSR_VERSIONS {
                        ui.selectable_value(&mut picked.1, k.to_owned(), l);
                    }
                });
                egui::ComboBox::from_id_salt("fsr profile").selected_text(label(&FSR_PROFILES, &picked.0)).width(170.0).show_ui(ui, |ui| {
                    for (k, l) in FSR_PROFILES {
                        ui.selectable_value(&mut picked.0, k.to_owned(), l);
                    }
                });
            });
        });
        if picked != (profile, version) {
            super::save("fsr_profile", &picked.0);
            super::save("fsr_version", &picked.1);
            tracing::info!("menu: FSR for the next start = {} (version {})", picked.0, picked.1);
            state.fsr_next = Some(picked);
        }
        ui.label(
            RichText::new(format!(
                "This run: {}. The choice above applies on restart, unless the launch names a profile.",
                super::upscaler().unwrap_or_else(|| "the game's own upscaling".to_owned())
            ))
            .size(11.0)
            .color(FAINT),
        );
    });
}

fn title_tab(ui: &mut egui::Ui, state: &mut MenuState) {
    upscaling_card(ui, state);
    let settings = super::feed::title_settings();
    card(ui, "Quality levels", |ui| {
        let Some(settings) = settings.as_ref() else {
            ui.label(RichText::new("Not read yet: the game publishes them once its settings are loaded.").size(12.0).color(FAINT));
            return;
        };
        let editable = settings.edit.is_ok();
        if let Err(why) = &settings.edit {
            note(ui, why, AMBER);
        } else {
            ui.label(RichText::new("The game's own levels, applied by the game itself (its settings request); it remakes what depends on them, a short hitch. Changed values are pink.").size(11.5).color(FAINT));
        }
        ui.add_space(2.0);
        for k in &settings.knobs {
            let chosen = state.title_edits.iter().find(|(n, _)| *n == k.name).map_or(k.value, |e| e.1);
            ui.horizontal(|ui| {
                let names = ui
                    .vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let label = knob_label(k.name);
                        ui.label(RichText::new(if label.is_empty() { k.name } else { label }).size(14.0).color(TEXT));
                        ui.label(RichText::new(k.name).size(10.0).monospace().color(FAINT));
                    })
                    .response;
                names.on_hover_text(format!("At launch: {}", knob_value(k.name, k.start)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let edited = chosen != k.value;
                    let text = RichText::new(knob_value(k.name, chosen)).size(13.0).color(if edited { PINK } else { TEXT });
                    let mut pick = chosen;
                    ui.add_enabled_ui(editable, |ui| {
                        egui::ComboBox::from_id_salt(("title knob", k.name)).selected_text(text).width(170.0).show_ui(ui, |ui| {
                            for v in knob_choices(k) {
                                let mut label = knob_value(k.name, v);
                                if v == k.start {
                                    label.push_str("  · launch");
                                }
                                ui.selectable_value(&mut pick, v, label);
                            }
                        });
                    });
                    if pick != chosen {
                        state.title_edits.retain(|(n, _)| *n != k.name);
                        if pick != k.value {
                            state.title_edits.push((k.name, pick));
                        }
                    }
                });
            });
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let n = state.title_edits.len();
            if primary_button(ui, &format!("Apply{}", if n > 0 { format!(" ({n})") } else { String::new() }), editable && n > 0).clicked() {
                super::feed::request_title_settings(std::mem::take(&mut state.title_edits));
            }
            if ui.add_enabled(n > 0, egui::Button::new(RichText::new("Revert").size(13.5)).corner_radius(8.0).min_size(vec2(0.0, 28.0))).clicked() {
                state.title_edits.clear();
            }
            // A change the game's settings update has not taken (in the
            // game it runs while loading only): made at the next frame.
            let waiting = matches!(settings.done, Some((super::feed::Outcome::Waiting, _, _)));
            if editable
                && waiting
                && !super::feed::title_settings_forced()
                && ui.add(egui::Button::new(RichText::new("Force apply").size(13.5)).corner_radius(8.0).min_size(vec2(0.0, 28.0))).clicked()
            {
                super::feed::force_title_settings();
            }
            let changed: Vec<_> = settings.knobs.iter().filter(|k| k.value != k.start).collect();
            if editable && !changed.is_empty() && ui.add(egui::Button::new(RichText::new("Launch values").size(13.5)).corner_radius(8.0).min_size(vec2(0.0, 28.0))).clicked() {
                super::feed::request_title_settings(changed.iter().map(|k| (k.name, k.start)).collect());
            }
        });
        // What came of the last change: kept while it waits or was refused,
        // a while once applied.
        if let Some((outcome, what, at)) = &settings.done {
            use super::feed::Outcome;
            let age = at.elapsed().as_secs_f32();
            match outcome {
                Outcome::Waiting => note(ui, &format!("{what} ({age:.0} s)"), AMBER),
                Outcome::Refused => note(ui, what, BAD),
                Outcome::Applied if age < 20.0 => note(ui, what, TEAL),
                Outcome::Applied => {}
            }
        }
        let update = match settings.update {
            (0, _) | (_, None) => "The game's settings update has not run since the start: changes wait for it.".to_owned(),
            (n, Some(ago)) if ago < 2.0 => format!("The game's settings update runs ({n} times so far)."),
            (n, Some(ago)) => format!("The game's settings update ran {n} times, the last {ago:.0} s ago."),
        };
        ui.label(RichText::new(update).size(10.5).color(FAINT));
        ui.label(RichText::new(format!("read {:.0} s ago", settings.at.elapsed().as_secs_f32())).size(10.5).color(FAINT));
    });
    for (name, age, rows) in super::feed::sections() {
        card(ui, name, |ui| {
            for (k, v) in &rows {
                kv(ui, k, v.clone(), TEXT);
            }
            ui.label(RichText::new(format!("{age:.0} s ago")).size(10.5).color(FAINT));
        });
    }
}

/// What each cheat does, shown under its name.
fn cheat_description(cheat: super::feed::Cheat) -> &'static str {
    use super::feed::Cheat;
    match cheat {
        Cheat::Heal => "Health back to full, by the game's own refill (what its regeneration and respawn call).",
        Cheat::ClearWanted => "No stars: the game's set-wanted-level with 0, which runs its own clear.",
        Cheat::WantedUp => "One star more, by the game's own raise.",
        Cheat::WantedDown => "One star less, by the game's own lower.",
        Cheat::RepairVehicle => "The vehicle you are in (or the game's current one) repaired, as the game's dormant cheat does.",
        Cheat::NextWeather => "The next weather type, by the game's own weather step.",
        Cheat::SetHour(_) => "The clock moved on to that hour, as the game skips time (the next day if the hour has passed).",
        Cheat::SpawnVehicle(_) => {
            "One of the game's own dormant cheat vehicles, 10 m in front of you, by its own spawner (numbered as the game's cheats; their names are not in the game's code)."
        }
        Cheat::AddCash => {
            "About $100,000 into your inventory through the game's own reward transaction (a cash-only reward of the game's, given as many times as it takes, at most 20), so the HUD and the save agree."
        }
        Cheat::GodMode(_) => {
            "While on, your health is refilled by the game's own refill several times a second. Not true invincibility: a single hit that kills at once still kills."
        }
    }
}

/// The hours the time-of-day buttons offer.
const CHEAT_HOURS: [(u8, &str); 4] = [(6, "06:00"), (12, "12:00"), (19, "19:00"), (0, "00:00")];

/// The Cheats tab (`VICTORY_CHEATS`): a button for each cheat and what the
/// game did, read back.
fn cheats_tab(ui: &mut egui::Ui) {
    use super::feed::{Cheat, Outcome};
    let cheats = super::feed::cheats();
    card(ui, "Cheats", |ui| {
        ui.label(
            RichText::new(
                "Story mode only. A click asks the game to do it with its own functions, on its own update (never from this menu's thread); nothing runs unless you click. What the game did is read back below each.",
            )
            .size(11.5)
            .color(FAINT),
        );
        let Some(each) = cheats.each.as_ref() else {
            note(ui, "Checking the game's code (once it is loaded): each cheat is offered only if the functions it calls are the ones expected.", AMBER);
            return;
        };
        ui.add_space(2.0);
        for cheat in Cheat::ALL {
            let allowed = each.iter().find(|e| e.0 == cheat).map_or(Err("Not checked.".to_owned()), |e| e.1.clone());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(cheat.label()).size(14.0).color(TEXT));
                    ui.label(RichText::new(cheat_description(cheat)).size(10.5).color(FAINT));
                });
                match cheat {
                    Cheat::SetHour(_) | Cheat::SpawnVehicle(_) => {}
                    Cheat::GodMode(_) => {
                        let on = super::feed::god_mode();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, if on { "Turn off" } else { "Turn on" }, allowed.is_ok()).clicked() {
                                super::feed::request_cheat(Cheat::GodMode(!on));
                            }
                        });
                    }
                    _ => {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, "Do it", allowed.is_ok()).clicked() {
                                super::feed::request_cheat(cheat);
                            }
                        });
                    }
                }
            });
            if cheat == Cheat::SetHour(0) {
                ui.horizontal(|ui| {
                    for (hour, text) in CHEAT_HOURS {
                        if primary_button(ui, text, allowed.is_ok()).clicked() {
                            super::feed::request_cheat(Cheat::SetHour(hour));
                        }
                    }
                });
            }
            if cheat == Cheat::SpawnVehicle(0) {
                ui.horizontal_wrapped(|ui| {
                    for (i, (_, text)) in super::feed::CHEAT_VEHICLES.iter().enumerate() {
                        if primary_button(ui, text, allowed.is_ok()).clicked() {
                            super::feed::request_cheat(Cheat::SpawnVehicle(i as u8));
                        }
                    }
                });
            }
            if let Err(why) = &allowed {
                note(ui, why, BAD);
            }
            if let Some((_, outcome, what, at)) = cheats.done.iter().find(|d| d.0.kind() == cheat) {
                let age = at.elapsed().as_secs_f32();
                match outcome {
                    Outcome::Waiting => note(ui, &format!("{what} ({age:.0} s)"), AMBER),
                    Outcome::Refused if age < 60.0 => note(ui, what, BAD),
                    Outcome::Applied if age < 60.0 => note(ui, what, TEAL),
                    _ => {}
                }
            }
            ui.add_space(2.0);
        }
    });
    card(ui, "Not offered", |ui| {
        for (what, why) in [
            ("Armour", "Not found yet in the game's code; Heal refills health only."),
            ("Infinite ammo", "Not found yet; nothing is offered that was not traced to the game's own function."),
            ("Vehicles by name, other vehicles", "The game's code names models by 64-bit hashes only; the spawner offers the game's own cheat vehicles, not arbitrary models."),
        ] {
            ui.label(RichText::new(what).size(12.5).color(DIM));
            ui.label(RichText::new(why).size(10.5).color(FAINT));
        }
        ui.label(RichText::new("Hide this tab: Switches → Overlay → Cheats tab.").size(10.5).color(FAINT));
    });
}

/// The segmented bar of the tabs.
fn tabs(ui: &mut egui::Ui, current: &mut Tab) {
    let height = 32.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect_filled(rect, 9.0, gray_alpha(255, 9));
    let shown: Vec<_> = shown_tabs().collect();
    if !shown.iter().any(|(t, _)| t == current) {
        *current = Tab::Stats;
    }
    let segment = rect.width() / shown.len() as f32;
    for (i, (tab, name)) in shown.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * segment, rect.top()), vec2(segment, height));
        let response = ui.interact(r, ui.id().with(("tab", i)), Sense::click());
        if response.clicked() {
            *current = *tab;
        }
        let selected = *current == *tab;
        let inner = r.shrink(3.0);
        let p = ui.painter();
        if selected {
            p.rect_filled(inner, 7.0, gray_alpha(255, 18));
            let line = Rect::from_min_max(pos2(inner.left() + 14.0, inner.bottom() - 2.5), pos2(inner.right() - 14.0, inner.bottom() - 0.5));
            gradient(p, line, PINK, ORANGE);
        } else if response.hovered() {
            p.rect_filled(inner, 7.0, gray_alpha(255, 8));
        }
        p.text(r.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, *name, FontId::proportional(13.5), if selected { TEXT } else { DIM });
    }
}

/// The menu's width in points.
pub(crate) const MENU_WIDTH: f32 = 540.0;

/// The menu; what it asks the presenter to do goes to `actions`. False once
/// closed by its button.
pub(crate) fn menu(ctx: &egui::Context, stats: &Stats, state: &mut MenuState, ambient_on: bool, actions: &mut Vec<Action>) -> bool {
    let mut open = true;
    let screen = ctx.content_rect();
    let margin = 24.0;
    let height = (screen.height() - 2.0 * margin).clamp(240.0, 660.0);
    let width = MENU_WIDTH.min(screen.width() - 2.0 * margin);
    egui::Window::new("ReVIctory")
        .id(egui::Id::new("victory menu"))
        .title_bar(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::RIGHT_TOP, vec2(-margin, margin))
        .min_width(width)
        .max_width(width)
        .max_height(height)
        .frame(egui::Frame::window(&ctx.style()).inner_margin(Margin::same(16)))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(RichText::new("ReVIctory").size(21.0).color(TEXT));
                ui.label(RichText::new("on-screen menu").size(12.0).color(FAINT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close = ui.add(egui::Button::new(RichText::new("×").size(18.0).color(DIM)).frame(false));
                    if close.on_hover_text("Close (F1 or Esc)").clicked() {
                        open = false;
                    }
                    ui.label(RichText::new("F1 / Esc").size(11.0).color(FAINT));
                });
            });
            sunset_line(ui, 2.0);
            ui.add_space(4.0);
            tabs(ui, &mut state.tab);
            ui.add_space(4.0);
            // As high as the tab needed the frame before, up to the
            // screen's margin.
            let header = ui.min_rect().height() + ui.spacing().item_spacing.y;
            let room = (state.content_height.max(80.0)).min(height - header);
            let scrolled = egui::ScrollArea::vertical().auto_shrink([false, false]).min_scrolled_height(room).max_height(room).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                match state.tab {
                    Tab::Stats => stats_tab(ui, stats),
                    Tab::Lighting => lighting_tab(ui, ambient_on),
                    Tab::Switches => switches_tab(ui),
                    Tab::Diagnostics => diagnostics_tab(ui, actions, state, stats.now),
                    Tab::Title => title_tab(ui, state),
                    Tab::Cheats => cheats_tab(ui),
                }
                ui.add_space(4.0);
            });
            state.content_height = scrolled.content_size.y;
        });
    open
}

/// What the startup card says: from the first present until the title
/// draws its world (`host/panel.rs` decides when).
#[derive(Clone, Default, Debug)]
pub(crate) struct Startup {
    /// Seconds since the process began.
    pub(crate) elapsed: f32,
    /// Shaders found in the cache and translated, and how many a second
    /// became ready lately.
    pub(crate) shaders: (u64, u64),
    pub(crate) shaders_per_s: f64,
    /// Title pipelines started early, and how many the early list names.
    pub(crate) early: (u64, u64),
    /// Host pipelines made or loaded, those still being made, and those
    /// compiled afresh (not from a cache).
    pub(crate) pipelines_ready: u64,
    pub(crate) making: u64,
    pub(crate) compiled: u64,
    /// Bytes the title's DirectStorage reads delivered, and lately a second.
    pub(crate) data: u64,
    pub(crate) data_per_s: f64,
    /// Draws in the title's frames lately.
    pub(crate) draws: u64,
    /// 1 shown; down to 0 as it goes.
    pub(crate) opacity: f32,
}

/// The step the start is at, and its progress (0..1) where a total is known.
pub(crate) fn startup_step(s: &Startup) -> (String, Option<f32>) {
    let mb = |b: f64| b / 1e6;
    let pipelines_total = s.pipelines_ready + s.making;
    if s.making > 16 || (s.making > 0 && s.compiled > 0) {
        let progress = (pipelines_total > 0).then(|| s.pipelines_ready as f32 / pipelines_total as f32);
        return (format!("Compiling pipelines: {} left", s.making), progress);
    }
    if s.shaders_per_s > 20.0 {
        let (hits, translated) = s.shaders;
        let progress = (s.early.1 > 0).then(|| (s.pipelines_ready as f32 / s.early.1 as f32).min(1.0));
        let text = if s.early.1 > 0 {
            format!("Preparing shaders: {} ready ({translated} translated) · pipelines {} of {}", hits + translated, s.pipelines_ready.min(s.early.1), s.early.1)
        } else {
            format!("Preparing shaders: {} ready ({translated} translated)", hits + translated)
        };
        return (text, progress);
    }
    if s.data_per_s > 1e6 {
        return (format!("The game is loading its data: {:.0} MB read, {:.0} MB/s", mb(s.data as f64), mb(s.data_per_s)), None);
    }
    if s.elapsed < 1.5 && s.draws == 0 && s.shaders == (0, 0) {
        return ("Starting the GPU".to_owned(), None);
    }
    if s.shaders == (0, 0) && s.pipelines_ready == 0 {
        return ("Loading the pipeline cache".to_owned(), None);
    }
    ("The game is starting".to_owned(), None)
}

/// A line on the caches: warm, or a first start that takes long.
pub(crate) fn startup_caches(s: &Startup) -> (&'static str, Color32) {
    if s.shaders.1 > 64 || s.compiled > 32 {
        ("First start or a new translator: shaders and pipelines are being made, this can take a few minutes.", AMBER)
    } else if s.shaders.0 > 0 || s.pipelines_ready > 0 {
        ("Caches warm: shaders and pipelines from earlier runs.", TEAL)
    } else {
        ("Reading the caches.", DIM)
    }
}

/// The startup card, small, in the top right corner.
pub(crate) fn startup_card(ctx: &egui::Context, s: &Startup) {
    let time = ctx.input(|i| i.time) as f32;
    egui::Area::new(egui::Id::new("victory startup"))
        .anchor(Align2::RIGHT_TOP, vec2(-20.0, 20.0))
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.multiply_opacity(s.opacity.clamp(0.0, 1.0));
            egui::Frame::new()
                .fill(Color32::from_rgba_premultiplied(8, 9, 18, 215))
                .stroke(Stroke::new(1.0f32, gray_alpha(255, 18)))
                .corner_radius(10.0)
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        let (mark, _) = ui.allocate_exact_size(vec2(3.0, 13.0), Sense::hover());
                        vertical_gradient(ui.painter(), mark, PINK, ORANGE);
                        ui.label(RichText::new("Starting ReVIctory").size(13.0).color(TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let t = s.elapsed.max(0.0) as u32;
                            ui.label(RichText::new(format!("{}:{:02}", t / 60, t % 60)).size(12.0).color(DIM));
                        });
                    });
                    let (text, progress) = startup_step(s);
                    ui.label(RichText::new(text).size(11.5).color(TEXT));
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, 2.5, gray_alpha(255, 16));
                    match progress {
                        Some(done) => {
                            let fill = Rect::from_min_size(rect.min, vec2(rect.width() * done.clamp(0.0, 1.0), rect.height()));
                            if fill.width() >= 1.0 {
                                gradient(p, fill, PINK, ORANGE);
                            }
                        }
                        None => {
                            // A band that runs along the bar.
                            let width = rect.width() * 0.3;
                            let x = rect.left() - width + (time * 0.45).fract() * (rect.width() + width);
                            let band = Rect::from_min_max(pos2(x.max(rect.left()), rect.top()), pos2((x + width).min(rect.right()), rect.bottom()));
                            if band.width() >= 1.0 {
                                gradient(p, band, PINK.gamma_multiply(0.3), ORANGE);
                            }
                        }
                    }
                    let (hits, translated) = s.shaders;
                    ui.label(
                        RichText::new(format!(
                            "shaders {} · pipelines {} ready · data {:.1} GB read",
                            hits + translated,
                            s.pipelines_ready,
                            s.data as f64 / 1e9
                        ))
                        .size(10.0)
                        .color(FAINT),
                    );
                    let (caches, color) = startup_caches(s);
                    ui.label(RichText::new(caches).size(10.0).color(color));
                });
        });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A plausible frame's numbers for pictures of the overlay.
    pub(crate) fn sample_stats() -> Stats {
        let mut s = Stats {
            fps: 31.4,
            frame_ms: 31.8,
            p90_ms: 38.0,
            low1_fps: 17.0,
            max_ms: 81.0,
            card_busy: 88.0,
            card_ms: 28.0,
            submit_ms: 19.6,
            copies_ms: 1.4,
            textures_ms: 3.1,
            draws: 8903,
            size: (1920, 1080),
            gpu_name: "AMD Radeon RX 9070 XT".into(),
            cpu_name: "AMD Ryzen 7 9800X3D".into(),
            cpu_pct: 41.0,
            cores_pct: (0..16).map(|i| [62.0, 35.0, 91.0, 20.0, 48.0, 12.0, 70.0, 30.0][i % 8]).collect(),
            vram_local: Some((11_800 << 20, 13_400 << 20)),
            vram_dedicated: Some(16 << 30),
            vram_shared: Some(900 << 20),
            vram_parts: [2_900 << 20, 4_100 << 20, 1_300 << 20, 800 << 20],
            vram_other: Some(2_700 << 20),
            commit: 33 << 30,
            ram_used: 41 << 30,
            ram_total: 64 << 30,
            commit_used: 52 << 30,
            commit_total: 80 << 30,
            translators: Some(Translators { calls: 61_000.0, ms: 14.2, lists: 23.0, abandoned: 0.1, late_lists: 0.4, late_ms: 1.3, latest_ms: 2.8 }),
            texture_queue: [4096, 12, 0, 3, 2],
            texture_uploads: (182_000, 31 << 30),
            pipelines_making: 2,
            pipelines: [412, 6_900, 1_200],
            pipeline_paths: [[6_900, 6_900 * 2_000, 15_000], [0, 0, 0], [380, 380 * 9_000, 140_000], [32, 32 * 700_000, 1_900_000]],
            shader_cache: (7_350, 12),
            interval_ms: Some(33.333),
            title_interval_ms: Some(33.333),
            now: 12.0,
            ..Default::default()
        };
        s.history.extend((0..360).map(|i| {
            let t = 2.0 + i as f32 * (10.0 / 360.0);
            let wobble = ((i as f32) * 0.37).sin() * 3.0 + ((i as f32) * 0.11).cos() * 2.0;
            let spike = if i % 97 == 40 { 45.0 } else if i % 53 == 7 { 18.0 } else { 0.0 };
            (t, 31.5 + wobble + spike)
        }));
        s
    }

    #[test]
    fn video_memory_keeps_budget_capacity_and_usage_distinct() {
        let lines = video_memory_lines(Some((17 << 30, 16 << 30)), Some(24 << 30), Some(1 << 29));
        assert_eq!(lines, ["17.0 of 16.0 GiB budget", "capacity 24.0 GiB · shared 0.5 GiB"]);
        assert_eq!(video_memory_lines(None, None, Some(0))[0], "N/A of N/A GiB budget");
    }

    #[test]
    fn the_start_says_its_step() {
        let mut s = Startup { elapsed: 0.5, ..Default::default() };
        assert_eq!(startup_step(&s), ("Starting the GPU".to_owned(), None));
        s.elapsed = 3.0;
        assert_eq!(startup_step(&s).0, "Loading the pipeline cache");
        s.shaders = (900, 4);
        s.shaders_per_s = 500.0;
        s.early = (3000, 4000);
        s.pipelines_ready = 1000;
        let (text, progress) = startup_step(&s);
        assert_eq!(text, "Preparing shaders: 904 ready (4 translated) · pipelines 1000 of 4000");
        assert_eq!(progress, Some(0.25));
        s.making = 300;
        s.compiled = 5;
        assert_eq!(startup_step(&s), ("Compiling pipelines: 300 left".to_owned(), Some(1000.0 / 1300.0)));
        s.making = 0;
        s.shaders_per_s = 0.0;
        s.data = 2_000_000_000;
        s.data_per_s = 300e6;
        assert_eq!(startup_step(&s), ("The game is loading its data: 2000 MB read, 300 MB/s".to_owned(), None));
        assert_eq!(startup_caches(&s).1, TEAL);
        s.shaders.1 = 2000;
        assert_eq!(startup_caches(&s).1, AMBER);
    }

    #[test]
    fn levels_are_named() {
        assert_eq!(knob_value("directionalShadowQuality", 3), "4096 px cascades");
        assert_eq!(knob_value("treeQuality", 2), "Level 2");
        assert_eq!(knob_label("imposterQuality"), "Far trees");
        let k = TitleKnob { name: "treeQuality", value: 5, start: 0, max: 7 };
        assert_eq!(knob_choices(&k), 0..=5);
        let k = TitleKnob { name: "treeQuality", value: 0, start: 1, max: 7 };
        assert_eq!(knob_choices(&k), 0..=3);
    }

    /// The HUD and every tab of the menu are built without a panic.
    #[test]
    fn every_tab_builds() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let stats = sample_stats();
        let mut state = MenuState::default();
        for (tab, _) in TABS {
            state.tab = tab;
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 720.0))),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    hud(ctx, &stats);
                    let mut actions = Vec::new();
                    assert!(menu(ctx, &stats, &mut state, false, &mut actions));
                });
                assert!(!out.shapes.is_empty());
            }
        }
        // The Cheats tab (shown only with VICTORY_CHEATS, a switch another
        // test changes: built here directly).
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, cheats_tab);
        });
        assert!(!out.shapes.is_empty());
        // The HUD with frame generation's rates.
        let mut stats = stats;
        stats.generation = Some(Generation { presented_fps: 118.0, real_fps: 60.0, measured: true, share: 1.0, hudless: 1.0 });
        let out = ctx.run(egui::RawInput::default(), |ctx| hud(ctx, &stats));
        assert!(!out.shapes.is_empty());
    }

    /// Generating, the big number is the presented frames and the game's
    /// are said under it; not generating, the game's as before.
    #[test]
    fn the_fps_shown_follows_frame_generation() {
        let mut s = sample_stats();
        assert_eq!(shown_rate(&s), (s.fps, None));
        s.generation = Some(Generation { presented_fps: 118.0, real_fps: 60.0, measured: true, share: 1.0, hudless: 1.0 });
        assert_eq!(shown_rate(&s), (118.0, Some("real 60".to_owned())));
        s.generation = Some(Generation { presented_fps: 90.0, real_fps: 60.0, measured: false, share: 0.5, hudless: 0.0 });
        assert_eq!(shown_rate(&s), (90.0, Some("real 60 · est.".to_owned())));
        // Its swap chain, generation switched off.
        s.generation = Some(Generation { presented_fps: 60.0, real_fps: 60.0, measured: true, share: 0.0, hudless: 0.0 });
        assert_eq!(shown_rate(&s), (s.fps, None));
    }

    #[test]
    fn the_next_starts_fsr_choice_reads_back_with_defaults() {
        assert_eq!(fsr_next(None, None), ("off".to_owned(), "3".to_owned()));
        assert_eq!(fsr_next(Some("balanced"), Some("4")), ("balanced".to_owned(), "4".to_owned()));
        assert_eq!(fsr_next(Some(" performance "), Some("5")), ("performance".to_owned(), "3".to_owned()));
        assert_eq!(fsr_next(Some("ultra"), None), ("off".to_owned(), "3".to_owned()));
    }
}
