//! What other crates give the menu, and what the menu asks of them.
//!
//! - Sections of rows: the HLE probes of the title's streaming
//!   (`victory_hle::title_stream`) put their latest look here; the menu's
//!   title tab shows each as rows of a name and a value.
//! - The title's quality levels (`victory_hle::title_settings`): their live
//!   values and whether they can be changed ([`publish_title_settings`]);
//!   the menu's changes wait here ([`request_title_settings`]) until the
//!   title's own settings update takes them on its thread
//!   ([`take_title_settings_request`]), and what came of it is said back
//!   ([`title_settings_outcome`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

struct Section {
    name: &'static str,
    at: Instant,
    rows: Vec<(String, String)>,
}

static SECTIONS: Mutex<Vec<Section>> = Mutex::new(Vec::new());

/// Puts `rows` in place of what section `name` held.
pub fn publish(name: &'static str, rows: Vec<(String, String)>) {
    let mut sections = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    let at = Instant::now();
    match sections.iter_mut().find(|s| s.name == name) {
        Some(s) => (s.at, s.rows) = (at, rows),
        None => sections.push(Section { name, at, rows }),
    }
}

/// Each section's name, seconds since it was given, and rows.
pub(crate) fn sections() -> Vec<(&'static str, f32, Vec<(String, String)>)> {
    let sections = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    sections.iter().map(|s| (s.name, s.at.elapsed().as_secs_f32(), s.rows.clone())).collect()
}

/// A quality level of the title's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleKnob {
    /// Its name in the title's settings (`directionalShadowQuality`).
    pub name: &'static str,
    /// Its value now, and when the run began.
    pub value: u32,
    pub start: u32,
    /// The highest value offered.
    pub max: u32,
}

/// The title's levels as last read, whether they can be changed (or why
/// not), and when they were read.
#[derive(Clone, Debug)]
pub(crate) struct TitleSettings {
    pub(crate) knobs: Vec<TitleKnob>,
    pub(crate) edit: Result<(), String>,
    pub(crate) at: Instant,
    /// What came of the last change asked for, and when.
    pub(crate) done: Option<(Outcome, String, Instant)>,
    /// The game's settings update as our hook saw it: calls, and seconds
    /// since the last one (`None`: not since the start).
    pub(crate) update: (u64, Option<f32>),
}

/// Where a change asked for stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Asked, not taken by the game yet.
    Waiting,
    /// The game took it and applied it, and the levels read back hold it.
    Applied,
    /// Refused or put back, with the reason in the text.
    Refused,
}

/// Bytes the title's DirectStorage reads delivered since the start
/// (`victory_hle::modules::dstorage`), for the startup card.
static DATA_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A DirectStorage request of the title's finished with `bytes`.
#[inline]
pub fn add_data_read(bytes: u64) {
    DATA_READ.fetch_add(bytes, Relaxed);
}

pub(crate) fn data_read() -> u64 {
    DATA_READ.load(Relaxed)
}

static TITLE: Mutex<Option<TitleSettings>> = Mutex::new(None);
static REQUEST: Mutex<Option<Vec<(&'static str, u32)>>> = Mutex::new(None);
static PENDING: AtomicBool = AtomicBool::new(false);
/// When the waiting request was asked for.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// What came of the last request before the levels were first published.
static OUTCOME: Mutex<Option<(Outcome, String, Instant)>> = Mutex::new(None);

/// The title's quality levels as read now; `edit`: whether the menu can
/// change them (`Err`: why not, shown in the menu); `update`: the game's
/// settings update's calls and seconds since its last.
pub fn publish_title_settings(knobs: Vec<TitleKnob>, edit: Result<(), String>, update: (u64, Option<f32>)) {
    let mut title = TITLE.lock().unwrap_or_else(|e| e.into_inner());
    let done = OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).clone();
    *title = Some(TitleSettings { knobs, edit, at: Instant::now(), done, update });
}

/// What came of the change asked for, for the menu (and the log, by the
/// caller).
pub fn title_settings_outcome(outcome: Outcome, text: String) {
    let at = Instant::now();
    *OUTCOME.lock().unwrap_or_else(|e| e.into_inner()) = Some((outcome, text.clone(), at));
    if let Some(title) = TITLE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        title.done = Some((outcome, text, at));
    }
}

/// How long the waiting request has waited.
pub fn title_settings_request_age() -> Option<std::time::Duration> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed())
}

/// A function of the HLE side's that may take a waiting request on the
/// title's thread ([`title_thread_point`]).
static TITLE_THREAD_POINT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Sets what [`title_thread_point`] runs.
pub fn set_title_thread_point(f: fn()) {
    let _ = TITLE_THREAD_POINT.set(f);
}

/// The title called into our layer (its frame wait, its input reading):
/// with a request waiting, the HLE side may take it here, on this thread.
#[inline]
pub fn title_thread_point() {
    if PENDING.load(Relaxed)
        && let Some(f) = TITLE_THREAD_POINT.get()
    {
        f();
    }
}

pub(crate) fn title_settings() -> Option<TitleSettings> {
    TITLE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The menu asks for these levels (name, value); a request not taken yet
/// is replaced.
pub(crate) fn request_title_settings(changes: Vec<(&'static str, u32)>) {
    tracing::info!(?changes, "menu: the title's quality levels asked for (applied by the title's next settings update)");
    *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(changes);
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    PENDING.store(true, Relaxed);
    title_settings_outcome(Outcome::Waiting, "Asked; waiting for the game's settings update to take it.".to_owned());
}

/// Whether a change waits (one load: the title's settings update asks
/// every frame).
#[inline]
pub fn title_settings_pending() -> bool {
    PENDING.load(Relaxed)
}

/// The change asked for, once.
pub fn take_title_settings_request() -> Option<Vec<(&'static str, u32)>> {
    if !PENDING.swap(false, Relaxed) {
        return None;
    }
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_is_replaced() {
        publish("test section", vec![("a".into(), "1".into())]);
        publish("test section", vec![("b".into(), "2".into())]);
        let all = sections();
        let found: Vec<_> = all.iter().filter(|s| s.0 == "test section").collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].2, vec![("b".to_string(), "2".to_string())]);
    }

    #[test]
    fn a_request_is_taken_once() {
        request_title_settings(vec![("localShadowQuality", 2)]);
        request_title_settings(vec![("localShadowQuality", 3)]);
        assert!(title_settings_pending());
        assert_eq!(take_title_settings_request(), Some(vec![("localShadowQuality", 3)]));
        assert_eq!(take_title_settings_request(), None);
    }
}
