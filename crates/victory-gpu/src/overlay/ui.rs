//! What the overlay shows: the compact HUD in the upper left corner and the
//! menu (tabs: stats, lighting, switches, diagnostics, title), built with
//! egui from a [`Stats`] snapshot the presenter's panel takes
//! (`host/panel.rs`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use egui::{Align2, Color32, RichText, Stroke, pos2, vec2};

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
}

/// The menu's own state between frames.
#[derive(Default)]
pub(crate) struct MenuState {
    pub(crate) tab: Tab,
    pub(crate) note: Option<(String, f32)>,
}

const GREEN: Color32 = Color32::from_rgb(138, 236, 72);
const YELLOW: Color32 = Color32::from_rgb(245, 208, 66);
const ORANGE: Color32 = Color32::from_rgb(246, 134, 54);
const RED: Color32 = Color32::from_rgb(242, 76, 66);
const MUTED: Color32 = Color32::from_rgb(170, 178, 192);
const LABEL: Color32 = Color32::from_rgb(108, 178, 252);

fn fps_color(fps: f64) -> Color32 {
    if fps >= 25.0 {
        GREEN
    } else if fps >= 14.0 {
        YELLOW
    } else {
        ORANGE
    }
}

fn frame_color(ms: f32) -> Color32 {
    if ms <= 38.0 {
        GREEN
    } else if ms <= 72.0 {
        YELLOW
    } else if ms <= 115.0 {
        ORANGE
    } else {
        RED
    }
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
        format!("local {} / budget {} GiB", gib_or(local.map(|s| s.0)), gib_or(local.map(|s| s.1))),
        format!("capacity {} GiB, shared {} GiB", gib_or(dedicated), gib_or(shared)),
    ]
}

/// The frame times of the last [`GRAPH_SECONDS`], newest on the right.
fn graph(ui: &mut egui::Ui, stats: &Stats, height: f32) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(8, 10, 14, 200));
    let peak = stats.history.iter().map(|h| h.1).fold(50.0f32, f32::max).min(250.0);
    let top = if peak > 140.0 { 200.0 } else if peak > 90.0 { 133.0 } else if peak > 50.0 { 100.0 } else { 50.0 };
    let y = |ms: f32| rect.bottom() - 2.0 - (ms / top).clamp(0.0, 1.0) * (rect.height() - 4.0);
    for (ms, text) in [(16.7f32, "60"), (33.3, "30"), (66.7, "15")] {
        if ms < top {
            let at = y(ms);
            painter.line_segment([pos2(rect.left(), at), pos2(rect.right(), at)], Stroke::new(1.0f32, Color32::from_gray(50)));
            painter.text(pos2(rect.left() + 3.0, at - 1.0), Align2::LEFT_BOTTOM, text, egui::FontId::proportional(9.0), MUTED);
        }
    }
    let x = |t: f32| rect.right() - (stats.now - t) / GRAPH_SECONDS * rect.width();
    let points: Vec<egui::Pos2> = stats
        .history
        .iter()
        .filter(|(t, _)| stats.now - t <= GRAPH_SECONDS)
        .map(|&(t, ms)| pos2(x(t), y(ms)))
        .collect();
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points, Stroke::new(1.25f32, Color32::from_rgb(120, 200, 255))));
    }
    for &(t, ms) in stats.history.iter().filter(|(t, ms)| stats.now - t <= GRAPH_SECONDS && *ms > 72.0) {
        painter.circle_filled(pos2(x(t), y(ms)), 1.8, frame_color(ms));
    }
}

fn hud_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(14, 16, 21, 215))
        .stroke(Stroke::new(1.0f32, Color32::from_rgb(56, 62, 74)))
        .corner_radius(6.0)
        .inner_margin(8.0)
}

/// The compact HUD in the upper left corner.
pub(crate) fn hud(ctx: &egui::Context, stats: &Stats) {
    egui::Area::new(egui::Id::new("victory hud"))
        .anchor(Align2::LEFT_TOP, vec2(8.0, 8.0))
        .interactable(false)
        .order(egui::Order::Background)
        .show(ctx, |ui| {
            hud_frame().show(ui, |ui| {
                ui.set_width(300.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:.0} FPS", stats.fps)).size(26.0).strong().color(fps_color(stats.fps)));
                    ui.label(
                        RichText::new(format!("{:.1} ms\np90 {:.1}  max {:.0}", stats.frame_ms, stats.p90_ms, stats.max_ms))
                            .size(11.0)
                            .color(MUTED),
                    );
                });
                graph(ui, stats, 46.0);
                let small = |ui: &mut egui::Ui, label: &str, text: String| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).size(11.0).color(LABEL));
                        ui.label(RichText::new(text).size(11.0));
                    });
                };
                small(ui, "CARD", format!("busy {:.0}% ({:.1} ms)  submit {:.1} ms", stats.card_busy, stats.card_ms, stats.submit_ms));
                if let Some(t) = stats.translators {
                    small(ui, "THIN", format!("{:.1} ms, late {:.1} lists, latest {:.1} ms", t.ms, t.late_lists, t.latest_ms));
                }
                let near = stats.vram_local.is_some_and(|(used, budget)| budget != 0 && used as f64 >= budget as f64 * 0.92);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("VRAM").size(11.0).color(LABEL));
                    let text = format!(
                        "{} / {} GiB",
                        gib_or(stats.vram_local.map(|s| s.0)),
                        gib_or(stats.vram_local.map(|s| s.1))
                    );
                    ui.label(RichText::new(text).size(11.0).color(if near { ORANGE } else { Color32::WHITE }));
                    ui.label(RichText::new("RAM").size(11.0).color(LABEL));
                    ui.label(RichText::new(format!("{:.1} GiB", gib(stats.commit))).size(11.0));
                });
                small(
                    ui,
                    "TEX",
                    format!(
                        "{} due, {} waiting, {} pipelines making",
                        stats.texture_queue[1], stats.texture_queue[2], stats.pipelines_making
                    ),
                );
                ui.label(RichText::new("F1 menu  F3 HUD").size(9.0).color(MUTED));
            });
        });
}

fn grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id).num_columns(2).striped(true).spacing(vec2(16.0, 3.0)).show(ui, |ui| {
        for (name, value) in rows {
            ui.label(RichText::new(*name).color(LABEL));
            ui.label(value);
            ui.end_row();
        }
    });
}

fn stats_tab(ui: &mut egui::Ui, s: &Stats) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{:.1} FPS", s.fps)).size(22.0).strong().color(fps_color(s.fps)));
        ui.label(
            RichText::new(format!(
                "{:.1} ms a frame, p90 {:.1} ms, 1% low {:.0} FPS, worst {:.0} ms",
                s.frame_ms, s.p90_ms, s.low1_fps, s.max_ms
            ))
            .color(MUTED),
        );
    });
    ui.label(RichText::new(format!("Frame times, last {GRAPH_SECONDS:.0} s")).size(11.0).color(MUTED));
    graph(ui, s, 90.0);
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Frame").default_open(true).show(ui, |ui| {
        let mut rows = vec![
            ("Picture", format!("{} x {}, {} draws, {} dropped a frame", s.size.0, s.size.1, s.draws, s.dropped)),
            ("Card", format!("busy {:.0}% of the time, {:.1} ms a frame", s.card_busy, s.card_ms)),
            ("Submit thread", format!("{:.1} ms a frame", s.submit_ms)),
            ("Copies, textures", format!("{:.1} ms, {:.1} ms a frame", s.copies_ms, s.textures_ms)),
        ];
        if let Some(ms) = s.record_ms {
            rows.push(("Recording lists", format!("{ms:.1} ms a frame (all threads)")));
        }
        rows.push((
            "Frame clock",
            match (s.interval_ms, s.title_interval_ms) {
                (Some(now), Some(title)) => format!("{now:.3} ms (the title's {title:.3} ms)"),
                (Some(now), None) => format!("{now:.3} ms"),
                _ => "not started".to_owned(),
            },
        ));
        grid(ui, "frame", &rows);
    });
    egui::CollapsingHeader::new("Translators (VICTORY_THIN)").default_open(true).show(ui, |ui| match s.translators {
        Some(t) => grid(
            ui,
            "translators",
            &[
                ("Calls", format!("{:.0} a frame in {:.1} ms (all threads)", t.calls, t.ms)),
                ("Lists", format!("{:.1} a frame, {:.2} left in the middle", t.lists, t.abandoned)),
                ("Late", format!("{:.1} lists submitted before translated, {:.1} ms in all", t.late_lists, t.late_ms)),
                ("Latest", format!("{:.1} ms", t.latest_ms)),
            ],
        ),
        None => {
            ui.label(RichText::new("Off (or no second has been counted yet).").color(MUTED));
        }
    });
    egui::CollapsingHeader::new("Memory").default_open(true).show(ui, |ui| {
        let [local, capacity] = video_memory_lines(s.vram_local, s.vram_dedicated, s.vram_shared);
        let [rt, tex, buf, bvh] = s.vram_parts;
        grid(
            ui,
            "memory",
            &[
                ("Video memory", local),
                ("", capacity),
                (
                    "Of it",
                    format!(
                        "targets {:.1}, textures {:.1}, buffers {:.1}, BVH {:.1}, other {} GiB",
                        gib(rt),
                        gib(tex),
                        gib(buf),
                        gib(bvh),
                        gib_or(s.vram_other)
                    ),
                ),
                ("Our commit", format!("{:.1} GiB", gib(s.commit))),
                ("RAM", format!("{:.1} of {:.1} GiB in use", gib(s.ram_used), gib(s.ram_total))),
                ("System commit", format!("{:.1} of {:.1} GiB", gib(s.commit_used), gib(s.commit_total))),
            ],
        );
    });
    egui::CollapsingHeader::new("Textures").default_open(true).show(ui, |ui| {
        let q = s.texture_queue;
        grid(
            ui,
            "textures",
            &[
                ("Queue", format!("{} slots, {} due, {} waiting for memory, {} partly uploaded", q[0], q[1], q[2], q[3])),
                ("Oldest due", format!("{} frames", q[4])),
                ("Uploaded", format!("{} ({:.1} GiB) since the start", s.texture_uploads.0, gib(s.texture_uploads.1))),
            ],
        );
    });
    egui::CollapsingHeader::new("Pipelines").default_open(true).show(ui, |ui| {
        let [made, loaded, early] = s.pipelines;
        let names = ["from the library", "library, recompiled", "driver's cache", "compiled"];
        let mut rows = vec![
            ("Being made", s.pipelines_making.to_string()),
            ("Since the start", format!("{made} made, {loaded} loaded, {early} started early")),
            ("Shader cache", format!("{} hits, {} misses", s.shader_cache.0, s.shader_cache.1)),
        ];
        for (name, [n, us, most]) in names.iter().zip(s.pipeline_paths) {
            if n > 0 {
                rows.push((
                    name,
                    format!("{n}, {:.1} ms each, longest {:.0} ms", us as f64 / n as f64 / 1e3, most as f64 / 1e3),
                ));
            }
        }
        grid(ui, "pipelines", &rows);
    });
    egui::CollapsingHeader::new("Processor").default_open(false).show(ui, |ui| {
        ui.label(format!("{} at {:.0}%; the GPU: {}", s.cpu_name, s.cpu_pct, s.gpu_name));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(100.0), 28.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let n = s.cores_pct.len().max(1);
        let w = rect.width() / n as f32;
        for (i, pct) in s.cores_pct.iter().enumerate() {
            let x = rect.left() + i as f32 * w;
            let bar = egui::Rect::from_min_max(pos2(x + 1.0, rect.top()), pos2(x + w - 1.0, rect.bottom()));
            painter.rect_filled(bar, 1.0, Color32::from_gray(40));
            let fill = egui::Rect::from_min_max(pos2(bar.left(), bar.bottom() - bar.height() * pct / 100.0), bar.max);
            painter.rect_filled(fill, 1.0, if *pct >= 85.0 { Color32::from_rgb(116, 178, 252) } else { Color32::from_rgb(88, 212, 232) });
        }
    });
}

/// The control of a live switch; true if it changed.
fn entry(ui: &mut egui::Ui, e: &Entry, enabled: bool) -> bool {
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            match e.kind {
                Kind::Bool(b) => {
                    let mut on = b.get();
                    if ui.checkbox(&mut on, RichText::new(e.name()).monospace()).on_hover_text(e.description).changed() {
                        b.set(on);
                        changed = true;
                    }
                }
                Kind::Number { value, min, max, decimals } => {
                    ui.label(RichText::new(e.name()).monospace()).on_hover_text(e.description);
                    let mut v = value.get();
                    let response = ui.add(egui::Slider::new(&mut v, min..=max).fixed_decimals(decimals).clamping(egui::SliderClamping::Never));
                    if response.changed() {
                        value.store(v);
                        changed = true;
                    }
                    // (A drag changes it every frame: said once let go.)
                    if response.drag_stopped() || (response.changed() && !response.dragged()) {
                        tracing::info!("menu: {} = {}", value.name, value.get());
                    }
                }
            }
            if e.changed() && ui.small_button("reset").on_hover_text("Back to what the run started with").clicked() {
                e.reset();
                changed = false;
            }
        });
        ui.label(RichText::new(e.description).size(10.5).color(MUTED));
    });
    if changed && let Some(apply) = e.apply {
        apply();
    }
    changed
}

fn lighting_tab(ui: &mut egui::Ui, ambient_on: bool) {
    if !ambient_on {
        ui.label(
            RichText::new(
                "The indirect light's stand-in is off: VICTORY_AMBIENT was not set at the start (or the title's rays are traced). These change nothing until then.",
            )
            .color(ORANGE),
        );
    }
    for e in crate::live::entries().iter().filter(|e| e.group == "Lighting") {
        entry(ui, e, true);
        ui.add_space(2.0);
    }
    ui.separator();
    if ui.button("Reset to start").on_hover_text("Every lighting value back to what the run started with (F9)").clicked() {
        crate::ambient::reset();
        tracing::info!("menu: lighting back to what the run started with");
    }
}

fn switches_tab(ui: &mut egui::Ui) {
    let mut group = "";
    for e in crate::live::entries().iter().filter(|e| e.group != "Lighting") {
        if e.group != group {
            group = e.group;
            ui.add_space(4.0);
            ui.label(RichText::new(group).strong().color(LABEL));
        }
        entry(ui, e, true);
    }
    ui.add_space(6.0);
    egui::CollapsingHeader::new("Read once at the start (change them for the next run)").default_open(false).show(ui, |ui| {
        let env = crate::live::environment();
        if env.is_empty() {
            ui.label(RichText::new("No VICTORY_* variable is set.").color(MUTED));
        }
        let live: Vec<&str> = crate::live::entries().iter().map(Entry::name).collect();
        egui::Grid::new("environment").num_columns(2).striped(true).show(ui, |ui| {
            for (name, value) in env {
                let is_live = live.iter().any(|l| l.split(' ').next() == Some(name.as_str()));
                ui.label(RichText::new(name).monospace().color(if is_live { LABEL } else { MUTED }));
                ui.label(RichText::new(value).monospace());
                ui.end_row();
            }
        });
    });
}

fn diagnostics_tab(ui: &mut egui::Ui, actions: &mut Vec<Action>, state: &mut MenuState, now: f32) {
    let mut button = |ui: &mut egui::Ui, text: &str, hover: &str, action: Action| {
        if ui.button(text).on_hover_text(hover).clicked() {
            actions.push(action);
            state.note = Some((format!("{text}: done (see the log)"), now));
        }
    };
    button(ui, "Counters to the log now", "One line with everything the stats tab shows", Action::DumpCounters);
    button(ui, "Video memory to the log now", "The video memory line, as when the swap chain is made", Action::LogVideoMemory);
    button(ui, "Save the pipeline library now", "As at the end of the run", Action::SavePipelines);
    if cfg!(feature = "diagnostics") {
        let record = std::env::var_os("VICTORY_RECORD").filter(|v| !v.is_empty());
        ui.add_enabled_ui(record.is_some(), |ui| {
            button(
                ui,
                "Record a frame",
                "Writes the trigger file `go` in VICTORY_RECORD's folder: the recorder takes the next frames (once a run)",
                Action::Record,
            );
        });
        if record.is_none() {
            ui.label(RichText::new("Recording needs VICTORY_RECORD=<folder> at the start.").size(10.5).color(MUTED));
        }
    }
    if let Some((note, at)) = &state.note
        && now - at < 4.0
    {
        ui.label(RichText::new(note).color(GREEN));
    }
}

fn title_tab(ui: &mut egui::Ui) {
    let sections = super::feed::sections();
    if sections.is_empty() {
        ui.label(RichText::new("The title's probes have said nothing yet (streaming, quality levels).").color(MUTED));
    }
    for (name, age, rows) in sections {
        egui::CollapsingHeader::new(format!("{name} ({age:.0} s ago)")).default_open(true).show(ui, |ui| {
            egui::Grid::new(name).num_columns(2).striped(true).show(ui, |ui| {
                for (k, v) in &rows {
                    ui.label(RichText::new(k).color(LABEL));
                    ui.label(v);
                    ui.end_row();
                }
            });
        });
    }
}

/// The menu; what it asks the presenter to do goes to `actions`. False once
/// closed by its button.
pub(crate) fn menu(
    ctx: &egui::Context,
    stats: &Stats,
    state: &mut MenuState,
    ambient_on: bool,
    actions: &mut Vec<Action>,
) -> bool {
    let mut open = true;
    let screen = ctx.content_rect();
    egui::Window::new(RichText::new("VIctory").strong())
        .id(egui::Id::new("victory menu"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(560.0, (screen.height() * 0.7).min(640.0)))
        .default_pos(pos2(screen.center().x - 280.0, screen.top() + 60.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (tab, name) in [
                    (Tab::Stats, "Stats"),
                    (Tab::Lighting, "Lighting"),
                    (Tab::Switches, "Switches"),
                    (Tab::Diagnostics, "Diagnostics"),
                    (Tab::Title, "Title"),
                ] {
                    ui.selectable_value(&mut state.tab, tab, name);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match state.tab {
                Tab::Stats => stats_tab(ui, stats),
                Tab::Lighting => lighting_tab(ui, ambient_on),
                Tab::Switches => switches_tab(ui),
                Tab::Diagnostics => diagnostics_tab(ui, actions, state, stats.now),
                Tab::Title => title_tab(ui),
            });
            ui.separator();
            ui.label(RichText::new("F1 or Esc closes; the title gets no keyboard or mouse while this is open.").size(10.0).color(MUTED));
        });
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_memory_keeps_budget_capacity_and_usage_distinct() {
        let lines = video_memory_lines(Some((17 << 30, 16 << 30)), Some(24 << 30), Some(1 << 29));
        assert_eq!(lines, ["local 17.0 / budget 16.0 GiB", "capacity 24.0 GiB, shared 0.5 GiB"]);
        assert_eq!(video_memory_lines(None, None, Some(0))[0], "local N/A / budget N/A GiB");
    }

    /// The HUD and every tab of the menu are built without a panic.
    #[test]
    fn every_tab_builds() {
        let ctx = egui::Context::default();
        let mut stats = Stats { fps: 31.0, frame_ms: 32.0, now: 12.0, ..Default::default() };
        stats.history.extend((0..300).map(|i| (i as f32 * 0.04, 30.0 + (i % 7) as f32 * 10.0)));
        stats.translators = Some(Translators { calls: 1000.0, ms: 4.0, ..Default::default() });
        stats.cores_pct = vec![10.0, 90.0];
        let mut state = MenuState::default();
        for tab in [Tab::Stats, Tab::Lighting, Tab::Switches, Tab::Diagnostics, Tab::Title] {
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
    }
}
