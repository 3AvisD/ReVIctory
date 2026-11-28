//! Diagnostics: what the draws of chosen programs read from copies of title
//! memory, against title memory, when their submission goes to the card
//! (`VICTORY_WATCH_DRAW=<text>[,<text>..]`: programs whose container holds
//! one of the texts, e.g. `VS_corona`).
//!
//! The car lights of play-20261127-182610 were bright in one frame and dim
//! in the next, over and over, with and without `-Fast` and with `-Safe`:
//! something the title keeps twice and uses in turns, of which one copy here
//! is not what the title wrote. A watched draw notes every range of a copy
//! it has brought up to date ([`note`], from `Shadow::refresh`); once the
//! submission's refreshes are done ([`submitted`]), each range's copy (its
//! CPU side: what the card reads, or what was sent to the card's side) is
//! compared with title memory, where the title has not changed it since (it
//! waits for the frame's fence before it writes there again). Logged: the
//! first ranges found unlike (address, bytes, first word unlike, title and
//! copy), and every 60 frames the counts by frame parity, with the ranges
//! whose title bytes changed from the frame before (what the title writes
//! every frame) and those that changed from two frames before but not one
//! (kept twice).

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use crate::host::HostList;
use crate::shadow::Shadow;

/// The texts asked for.
fn texts() -> &'static [Vec<u8>] {
    static TEXTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    TEXTS.get_or_init(|| {
        std::env::var("VICTORY_WATCH_DRAW")
            .map(|v| v.split(',').map(str::trim).filter(|t| !t.is_empty()).map(|t| t.as_bytes().to_vec()).collect())
            .unwrap_or_default()
    })
}

/// Whether a shader of this container is watched.
pub(crate) fn watched(container: &[u8]) -> bool {
    texts().iter().any(|t| container.windows(t.len()).any(|w| w == t.as_slice()))
}

thread_local! {
    static WATCHING: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread's refreshes as a watched draw's while it lives.
pub(crate) struct Scope(bool);

pub(crate) fn scope(on: bool) -> Scope {
    let was = WATCHING.with(|w| w.replace(on));
    Scope(was)
}

impl Drop for Scope {
    fn drop(&mut self) {
        WATCHING.with(|w| w.set(self.0));
    }
}

/// Ranges noted, by the list (its address) whose draw noted them.
type Noted = HashMap<usize, (u64, Vec<(Arc<Shadow>, usize, usize)>)>;
static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

/// A watched draw of `list` brings `[address, address + len)` of `shadow` up
/// to date when the list is submitted.
pub(crate) fn note(list: &HostList, shadow: &Arc<Shadow>, address: u64, len: u64) {
    if !WATCHING.with(Cell::get) || len == 0 {
        return;
    }
    let key = std::ptr::from_ref(list) as usize;
    let frame = crate::frame::current();
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(HashMap::new);
    let entry = noted.entry(key).or_insert_with(|| (frame, Vec::new()));
    if entry.0 + 8 < frame {
        // A list reset unsent: what it noted is of no use.
        *entry = (frame, Vec::new());
    }
    let (address, len) = (address as usize, len as usize);
    if entry.1.len() < 4096 && !entry.1.iter().any(|(s, a, n)| Arc::ptr_eq(s, shadow) && *a == address && *n == len) {
        entry.1.push((shadow.clone(), address, len));
    }
}

/// Since the last summary, by frame parity: ranges looked at, of them unlike
/// title memory, bytes unlike; ranges whose title bytes changed from the
/// frame before they were last seen in, and of those the ones that are back
/// to what they were the time before that (A, B, A: kept twice).
static COUNTS: [[AtomicU64; 5]; 2] = [const { [const { AtomicU64::new(0) }; 5] }; 2];
static TOLD: AtomicU64 = AtomicU64::new(0);

/// Since the last summary, the ranges looked at in even and in odd frames.
static BY_PARITY: Mutex<[std::collections::BTreeSet<(usize, usize)>; 2]> =
    Mutex::new([std::collections::BTreeSet::new(), std::collections::BTreeSet::new()]);

/// The title bytes' hash of each range in the last frames it was seen:
/// (frame, hash) twice.
static SEEN: Mutex<Option<HashMap<(usize, usize), [(u64, u64); 2]>>> = Mutex::new(None);

fn hash(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The refreshes of a submission of `lists` are done: their watched ranges
/// are compared with title memory.
pub(crate) fn submitted(lists: &[&HostList]) {
    if texts().is_empty() {
        return;
    }
    // (Each with the frame its list was recorded in.)
    let taken: Vec<(u64, Arc<Shadow>, usize, usize)> = {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        let Some(noted) = noted.as_mut() else { return };
        lists
            .iter()
            .filter_map(|l| noted.remove(&(std::ptr::from_ref(*l) as usize)))
            .flat_map(|(f, v)| v.into_iter().map(move |(s, a, n)| (f, s, a, n)))
            .collect()
    };
    if taken.is_empty() {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    for (frame, shadow, address, len) in taken {
        let parity = (frame & 1) as usize;
        let counts = &COUNTS[parity];
        let Some((data, start, size)) = shadow.watch_view() else { continue };
        let (from, to) = (address.max(start as usize), (address + len).min((start + size) as usize));
        if from >= to || shadow.writes_pending_in(from, to) {
            continue;
        }
        let n = (to - from).min(1 << 20);
        let mut title = vec![0u8; n];
        crate::host::copy_mapped(title.as_mut_ptr(), from as *const u8, n, false);
        // SAFETY: inside the copy's CPU side.
        let copy = unsafe { std::slice::from_raw_parts(data.add(from - start as usize), n) };
        counts[0].fetch_add(1, Relaxed);
        // (The newest frame's hash, and the one of the frame before that.)
        let h = hash(&title);
        {
            let mut by = BY_PARITY.lock().unwrap_or_else(|e| e.into_inner());
            if by[parity].len() < 4096 {
                by[parity].insert((from, n));
            }
        }
        let entry = seen.entry((from, n)).or_insert([(0, 0), (0, 0)]);
        if entry[0].0 == frame {
            entry[0].1 = h;
        } else {
            let [last, older] = *entry;
            if last.0 != 0 && last.1 != h {
                counts[3].fetch_add(1, Relaxed);
                if older.0 != 0 && older.1 == h {
                    counts[4].fetch_add(1, Relaxed);
                }
            }
            *entry = [(frame, h), last];
        }
        if let Some(at) = title.iter().zip(copy).position(|(a, b)| a != b) {
            let unlike = title.iter().zip(copy).filter(|(a, b)| a != b).count();
            counts[1].fetch_add(1, Relaxed);
            counts[2].fetch_add(unlike as u64, Relaxed);
            let told = TOLD.fetch_add(1, Relaxed);
            if told < 60 || told.is_power_of_two() {
                let word = |b: &[u8]| {
                    let w = at & !3;
                    b.get(w..w + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                };
                tracing::warn!(
                    frame,
                    parity,
                    copy = shadow.id(),
                    address = format_args!("{from:#x}"),
                    bytes = n,
                    unlike,
                    first = format_args!("+{at:#x}"),
                    title = format_args!("{:#010x}", word(&title)),
                    held = format_args!("{:#010x}", word(copy)),
                    "watched draw (VICTORY_WATCH_DRAW): a range of a copy it reads is not what title memory holds after the submission's refreshes"
                );
            }
        }
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let frame = crate::frame::current();
    let last = LAST.load(Relaxed);
    if frame >= last + 60 && LAST.compare_exchange(last, frame, Relaxed, Relaxed).is_ok() {
        let line = |p: usize| COUNTS[p].each_ref().map(|c| c.swap(0, Relaxed));
        let (even, odd) = (line(0), line(1));
        seen.retain(|_, v| v[0].0 + 120 > frame);
        let only = {
            let mut by = BY_PARITY.lock().unwrap_or_else(|e| e.into_inner());
            let [e, o] = std::mem::take(&mut *by);
            let list = |a: &std::collections::BTreeSet<(usize, usize)>, b: &std::collections::BTreeSet<(usize, usize)>| {
                a.difference(b).take(12).map(|(at, n)| format!("{at:#x}+{n:#x}")).collect::<Vec<_>>().join(" ")
            };
            format!("even frames only ({}): {}; odd frames only ({}): {}", e.difference(&o).count(), list(&e, &o), o.difference(&e).count(), list(&o, &e))
        };
        tracing::info!("watched draws (VICTORY_WATCH_DRAW), ranges read in one parity of frames alone: {only}");
        tracing::info!(
            "watched draws (VICTORY_WATCH_DRAW), frames {last}-{frame}, [ranges looked at, unlike title memory, bytes unlike, title bytes changed since last seen, of those back to the time before (A, B, A)]: even frames {even:?}, odd frames {odd:?}"
        );
    }
}
