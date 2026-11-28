//! Title memory shown through the runtime's software page table
//! (`victory_hle`'s `xmem`, `VICTORY_SOFT_PAGES`): pages the title has the
//! GPU map with its page-mapping copies (`CopyPageMappingsBatchX`), which on
//! the console change the GPU's page tables and not the CPU's. The runtime
//! notes which physical page each such address shows and maps nothing; a
//! page is mapped in the address space only when a CPU access faults on it
//! ([`fault`]).
//!
//! What reads or writes those pages here goes through the runtime's table
//! instead of the address ([`through`]): the kernel's copies of title memory
//! (`crate::host`'s `read` and `write_mapped`) and the texture refreshes
//! that would read in place. Their writes are known only by the runtime's
//! notices (a mapping changed, DirectStorage wrote the pages), which stamp
//! the pages ([`changed`]); [`writes`] answers from those stamps.
//!
//! A bit per 64 KiB page: set while the page is shown by the table and not
//! mapped (once mapped by a fault it is ordinary view memory again, guarded
//! and asked about as such).

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

/// The page of the runtime's table and of the guards (`crate::watch`).
const PAGE: usize = 64 << 10;

/// What the runtime gives: `read_write(title, host, len, write)` copies
/// between title memory at `title` (within one page) and `host` through the
/// table (false if the page is not shown by it any more); `fault(at,
/// write)` maps the page an access to `at` faulted on, if the table shows
/// it (true: go on).
#[derive(Clone, Copy)]
pub struct SoftHooks {
    pub read_write: fn(usize, *mut u8, usize, bool) -> bool,
    pub fault: fn(usize, bool, usize) -> bool,
}

static HOOKS: OnceLock<SoftHooks> = OnceLock::new();
/// Whether a page was ever shown by the table: the hot paths' way out.
static ANY: AtomicBool = AtomicBool::new(false);

/// The runtime shows streamed pages through its table from now on.
pub fn use_soft_pages(hooks: SoftHooks) {
    let _ = HOOKS.set(hooks);
    // Faults on such pages come to the guards' handler first.
    crate::watch::install();
}

/// Bits per 64 KiB page, in pieces of 4 GiB made when first needed and
/// never let go.
struct Bits([AtomicPtr<Piece>; PIECES]);
type Piece = [AtomicU64; WORDS];
const WORDS: usize = 1 << 10;
/// 128 TiB of address space.
const PIECES: usize = 1 << 15;

impl Bits {
    const fn new() -> Bits {
        Bits([const { AtomicPtr::new(std::ptr::null_mut()) }; PIECES])
    }

    fn piece(&self, word: usize, make: bool) -> Option<&Piece> {
        let place = self.0.get(word / WORDS)?;
        if place.load(Ordering::Acquire).is_null() {
            if !make {
                return None;
            }
            let piece = Box::into_raw(Box::new([const { AtomicU64::new(0) }; WORDS]));
            if place
                .compare_exchange(
                    std::ptr::null_mut(),
                    piece,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                // SAFETY: made just now; another thread's is there.
                drop(unsafe { Box::from_raw(piece) });
            }
        }
        // SAFETY: a piece made above or by another thread, never freed.
        unsafe { place.load(Ordering::Acquire).as_ref() }
    }

    fn set(&self, page: usize, on: bool) {
        let word = page / 64;
        if let Some(piece) = self.piece(word, on) {
            let bit = 1u64 << (page % 64);
            if on {
                piece[word % WORDS].fetch_or(bit, Ordering::SeqCst);
            } else {
                piece[word % WORDS].fetch_and(!bit, Ordering::SeqCst);
            }
        }
    }

    fn get(&self, page: usize) -> bool {
        let word = page / 64;
        self.piece(word, false)
            .is_some_and(|p| p[word % WORDS].load(Ordering::Acquire) >> (page % 64) & 1 != 0)
    }
}

static SOFT: Bits = Bits::new();

/// The last change of each page the table shows, by the guards' askings
/// (`crate::watch`'s numbers): what [`writes`] answers with. A page has one
/// while the table shows it (unmapped or mapped by a fault, the guards and
/// the runtime's notes of a mapping answer for it). A leaf lock: nothing
/// else is taken with it held.
static STAMPS: RwLock<std::collections::BTreeMap<usize, u64>> =
    RwLock::new(std::collections::BTreeMap::new());

/// The longest notice of a write looked at for other addresses of its
/// pages ([`written`]): the title's `fread` lengths are saturated products.
const NOTICE_MOST: usize = 4 << 30;

/// Since the last asking ([`soft_counts`]): pages read and written through
/// the table by us, faults handled, the table's pages stamped by a write
/// told at another address of their physical pages ([`written_elsewhere`]),
/// and by a write through another view that faulted on a guard set on their
/// behalf ([`changed_by_alias`]), and pages put in the table that lie in
/// memory only the GPU uses (`crate::watch::gpu_only`).
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// For the runtime's line: pages read through the table, pages written
/// through it, faults the guards' handler passed on to it, pages stamped by
/// a write told elsewhere, pages stamped by a write through another view,
/// pages put in the table in memory only the GPU uses; since the last call.
pub fn soft_counts() -> [u64; 6] {
    std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed))
}

/// The runtime's table shows `[at, at + len)` (whole pages) from now on
/// (`soft`), with new contents, or no longer (unmapped, or mapped by a
/// fault: ordinary memory again).
pub fn title_memory_soft(at: usize, len: usize, soft: bool) {
    if len == 0 {
        return;
    }
    if soft {
        ANY.store(true, Ordering::Release);
    }
    for page in at / PAGE..at.saturating_add(len).div_ceil(PAGE) {
        SOFT.set(page, soft);
    }
    if soft && crate::watch::gpu_only(at, at.saturating_add(len)) {
        COUNTS[5].fetch_add(len.div_ceil(PAGE) as u64, Ordering::Relaxed);
    }
    if soft {
        changed(at, len);
    } else {
        unstamp(at, len);
    }
}

/// The pages of `[at, at + len)` are not the table's any more: their stamps
/// go.
fn unstamp(at: usize, len: usize) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let mut stamps = STAMPS.write().unwrap_or_else(|e| e.into_inner());
    let pages: Vec<usize> = stamps
        .range(at / PAGE..at.saturating_add(len).div_ceil(PAGE))
        .map(|(&page, _)| page)
        .collect();
    for &page in &pages {
        stamps.remove(&page);
    }
    drop(stamps);
    let mut frames = STAMP_FRAMES.write().unwrap_or_else(|e| e.into_inner());
    for page in pages {
        frames.remove(&page);
    }
}

/// A fault had the runtime map `[at, at + len)` (whole pages), a view of
/// the physical bytes `[offset, offset + len)` of `section`: ordinary view
/// memory from now on, and writable, so the same bytes guarded at another
/// view are looked at again (as for any view mapped,
/// `crate::watch::views_mapped`). Called from the fault's handling: takes
/// only the guards' lock.
pub fn title_memory_soft_mapped(at: usize, len: usize, section: usize, offset: u64) {
    for page in at / PAGE..at.saturating_add(len).div_ceil(PAGE) {
        SOFT.set(page, false);
    }
    crate::watch::views_mapped(section, offset, len);
    // A view now, writable and not guarded: what the guards noted of the
    // address while nothing was mapped there (absent, a known hole) no
    // longer holds, and the table's other addresses of the same pages see
    // whatever is written here (told now; guarded again at their next
    // asking, [`writes`]).
    crate::watch::soft_page_mapped(at, len);
    unstamp(at, len);
    written_elsewhere(at, len);
}

/// Whether a page of `[start, end)` is shown by the table.
pub(crate) fn any(start: usize, end: usize) -> bool {
    ANY.load(Ordering::Acquire) && (start / PAGE..end.div_ceil(PAGE)).any(|page| SOFT.get(page))
}

/// Whether every page of `[start, end)` is shown by the table.
pub(crate) fn all(start: usize, end: usize) -> bool {
    ANY.load(Ordering::Acquire)
        && end > start
        && (start / PAGE..end.div_ceil(PAGE)).all(|page| SOFT.get(page))
}

/// The pages of `[at, at + len)` the table shows have new contents: a
/// change of mapping, or a write to their physical pages the guards do not
/// see (DirectStorage's).
pub(crate) fn changed(at: usize, len: usize) {
    if !any(at, at.saturating_add(len)) {
        return;
    }
    let pages: Vec<usize> = (at / PAGE..at.saturating_add(len).div_ceil(PAGE))
        .filter(|&page| SOFT.get(page))
        .collect();
    stamp(&pages);
}

/// Stamps `pages` (page numbers, in order) changed now, and tells the
/// texture pass of them ([`tell_textures`]): whatever changed them (a change
/// of mapping, a write told at their address or at another of their
/// physical pages, one through another view), textures there are looked at
/// again.
fn stamp(pages: &[usize]) {
    stamp_quietly(pages);
    tell_textures(pages);
}

/// [`stamp`] without telling the texture pass: for pages whose other view
/// cannot be guarded while it rests, stamped at every asking until it can be
/// (each copy of them takes them each time); the pass is told once, when the
/// view is guarded again ([`guard_elsewhere`]), not made to upload the
/// textures there at every frame meanwhile.
fn stamp_quietly(pages: &[usize]) {
    if pages.is_empty() {
        return;
    }
    let now = crate::watch::next_asking();
    {
        let mut stamps = STAMPS.write().unwrap_or_else(|e| e.into_inner());
        for &page in pages {
            stamps.insert(page, now);
        }
    }
    {
        let frame = crate::frame::current();
        let mut frames = STAMP_FRAMES.write().unwrap_or_else(|e| e.into_inner());
        for &page in pages {
            frames.insert(page, frame);
        }
    }
}

/// The frame of each table page's last stamp (diagnostics: the texture
/// pass's warning of a texture changed after its upload says it, `crate::draw`).
static STAMP_FRAMES: RwLock<std::collections::BTreeMap<usize, u64>> =
    RwLock::new(std::collections::BTreeMap::new());

/// Of title memory `[at, at + len)` (a texture's): how many of its 64 KiB
/// pages the table shows, and the frame of the newest stamp among them.
pub(crate) fn texture_pages(at: usize, len: usize) -> (usize, Option<u64>) {
    if !ANY.load(Ordering::Acquire) || len == 0 {
        return (0, None);
    }
    let (first, last) = (at / PAGE, at.saturating_add(len).div_ceil(PAGE));
    let shown = (first..last).filter(|&page| SOFT.get(page)).count();
    let newest = STAMP_FRAMES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .range(first..last)
        .map(|(_, &frame)| frame)
        .max();
    (shown, newest)
}

/// A write of title memory `[at, at + len)` is told (the kernel's, ours,
/// DirectStorage's): the table's pages there have new contents, and so do
/// the table's pages at other addresses that show the same physical pages.
/// The title's page pool is a view of them: a read into the pool, or the
/// title writing it, changes what its tiled heap shows through the table,
/// and nothing faults there.
pub(crate) fn written(at: usize, len: usize) {
    if !ANY.load(Ordering::Acquire) || len == 0 {
        return;
    }
    let len = len.min(NOTICE_MOST);
    changed(at, len);
    written_elsewhere(at, len);
}

/// Stamps the table's pages at other addresses than `[at, at + len)` that
/// show its physical pages (the runtime's census, `crate::inplace`).
pub(crate) fn written_elsewhere(at: usize, len: usize) {
    if !ANY.load(Ordering::Acquire) || len == 0 {
        return;
    }
    let end = at.saturating_add(len.min(NOTICE_MOST));
    let mut pages: Vec<usize> = crate::inplace::shown_elsewhere_up_to(at, end, usize::MAX)
        .into_iter()
        .flat_map(|(_, others)| others)
        .map(|other| other / PAGE)
        .filter(|&page| SOFT.get(page))
        .collect();
    pages.sort_unstable();
    pages.dedup();
    COUNTS[3].fetch_add(pages.len() as u64, Ordering::Relaxed);
    stamp(&pages);
}

/// The table's `pages` (page numbers, in order) changed ([`stamp`]): textures
/// placed there that shaders pick by index are due again from the next frame
/// (`crate::descriptor::host::remapped`, as for a mapping or a write the
/// runtime tells at the address; its `page_written` makes nothing due unless
/// `VICTORY_PAGE_WRITES` asks, so 833c63c5 and 7677ff6c told the pass in vain:
/// play-20261127-235743). The texture pass learns of changes only by notices,
/// and those of the guards and of writes told elsewhere reach the address
/// written, never the table's: it found them only in its few looks after an
/// upload ("changed after its upload with nothing to tell of it"), and a
/// texture filled after its page was copied stayed as first uploaded, black.
fn tell_textures(pages: &[usize]) {
    let mut run: Option<(usize, usize)> = None;
    for &page in pages {
        match run {
            Some((first, last)) if last == page => run = Some((first, page + 1)),
            _ => {
                if let Some((first, last)) = run {
                    crate::descriptor::host::remapped(first * PAGE, (last - first) * PAGE);
                }
                run = Some((page, page + 1));
            }
        }
    }
    if let Some((first, last)) = run {
        crate::descriptor::host::remapped(first * PAGE, (last - first) * PAGE);
    }
}

/// A write through another view of the physical page the table shows at
/// `[at, at + len)` faulted on a guard set on the table page's behalf
/// (`crate::watch::guard_soft_aliases`), or was done beside it: as
/// [`changed`], counted.
pub(crate) fn changed_by_alias(at: usize, len: usize) {
    if !any(at, at.saturating_add(len)) {
        return;
    }
    let pages: Vec<usize> = (at / PAGE..at.saturating_add(len).div_ceil(PAGE))
        .filter(|&page| SOFT.get(page))
        .collect();
    COUNTS[4].fetch_add(pages.len() as u64, Ordering::Relaxed);
    stamp(&pages);
}

/// Whether the table shows a page of `[start, end)` (it has a stamp): the
/// guards' quick answers ("nothing new" from their bits and notes) do not
/// know of its changes, which only [`writes`] and [`merge`] answer with.
pub(crate) fn involved(start: usize, end: usize) -> bool {
    ANY.load(Ordering::Acquire)
        && end > start
        && STAMPS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .range(start / PAGE..end.div_ceil(PAGE))
            .next()
            .is_some()
}

/// The stamp of `page` (a page number), if the table shows it.
pub(crate) fn stamp_of(page: usize) -> Option<u64> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    STAMPS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&page)
        .copied()
}

/// Before an answer about `[start, end)`: the other views of the physical
/// pages the table shows there (the title's page pool) are guarded, so that
/// a write through them faults and stamps the table's page
/// (`crate::watch::guard_soft_aliases`). A page one of whose views was open
/// until now (written since without a fault) is stamped now, and one whose
/// view cannot be guarded at every asking until it can be (as the guards
/// do with a block they make read-only, or cannot cover).
fn guard_elsewhere(start: usize, end: usize) {
    if every_time() {
        let pages: Vec<usize> = (start / PAGE..end.div_ceil(PAGE))
            .filter(|&page| SOFT.get(page))
            .collect();
        stamp(&pages);
        return;
    }
    let (mut told, mut quiet) = (Vec::new(), Vec::new());
    for (page, opened) in crate::watch::guard_soft_aliases(start, end) {
        if opened { &mut told } else { &mut quiet }.push(page / PAGE);
    }
    stamp(&told);
    stamp_quietly(&quiet);
}

/// Diagnostic (`VICTORY_SOFT_EVERY_TIME=1`; off by default): every page the
/// table shows is taken as changed at every asking about it, so that the
/// GPU side's copies of it are taken again each time they are refreshed.
/// If what is missing comes back with it, a change of such a page is not
/// told somewhere; if not, what is missing is not a stale copy of it.
fn every_time() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_SOFT_EVERY_TIME").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                "the table's pages are taken as changed at every asking (VICTORY_SOFT_EVERY_TIME=1, a diagnostic)"
            );
        }
        on
    })
}

/// As `crate::watch::writes`, for a range all of whose pages the table
/// shows: a fresh asking number and the pages changed since tracking began
/// with the asking that stamped each. `None` if a page is not the table's.
pub(crate) fn writes(start: usize, end: usize) -> Option<(u64, Vec<(usize, u64)>)> {
    if !all(start, end) {
        return None;
    }
    guard_elsewhere(start, end);
    let now = crate::watch::next_asking();
    let stamps = STAMPS.read().unwrap_or_else(|e| e.into_inner());
    let written = stamps
        .range(start / PAGE..end.div_ceil(PAGE))
        .map(|(&page, &w)| (page, w))
        .collect();
    Some((now, written))
}

/// Before the guards are asked about `[start, end)`, part of which the
/// table shows ([`merge`]): its other views are guarded ([`guard_elsewhere`]).
pub(crate) fn before_merge(start: usize, end: usize) {
    if any(start, end) {
        guard_elsewhere(start, end);
    }
}

/// The guards' answer about `[start, end)`, part of which is shown
/// by the table ([`involved`]), with the table's stamps put in. A page the
/// table shows is not guarded: the guards note it absent (nothing mapped
/// there), tell it written once and never again, so its changes are the
/// stamps. `answer`: a fresh asking number, and pages with the asking that
/// last found each written, in page order.
pub(crate) fn merge(
    start: usize,
    end: usize,
    answer: (u64, Vec<(usize, u64)>),
) -> (u64, Vec<(usize, u64)>) {
    let (now, pages) = answer;
    let stamps = STAMPS.read().unwrap_or_else(|e| e.into_inner());
    let mut stamped = stamps.range(start / PAGE..end.div_ceil(PAGE)).peekable();
    if stamped.peek().is_none() {
        return (now, pages);
    }
    let mut all: std::collections::BTreeMap<usize, u64> = pages.into_iter().collect();
    for (&page, &w) in stamped {
        let at = all.entry(page).or_insert(0);
        *at = (*at).max(w);
    }
    (now, all.into_iter().collect())
}

/// Copies between title memory `[at, at + len)` and host memory at `host`
/// (`write`: into title memory): the pages the table shows through it, the
/// others with `plain(at, host, len)`. Whether every byte was copied; `None`
/// if no page of the range is the table's (the caller copies as before).
pub(crate) fn through(
    at: usize,
    host: *mut u8,
    len: usize,
    write: bool,
    mut plain: impl FnMut(usize, *mut u8, usize) -> bool,
) -> Option<bool> {
    let end = at.checked_add(len)?;
    if len == 0 || !any(at, end) {
        return None;
    }
    let hooks = HOOKS.get()?;
    let mut ok = true;
    // A run of pages not the table's, copied in one go.
    let mut run: Option<usize> = None;
    let mut piece = at;
    while piece < end {
        let next = ((piece / PAGE + 1) * PAGE).min(end);
        let host_at = host.wrapping_add(piece - at);
        if SOFT.get(piece / PAGE) {
            if let Some(from) = run.take() {
                ok &= plain(from, host.wrapping_add(from - at), piece - from);
            }
            let done = (hooks.read_write)(piece, host_at, next - piece, write);
            if !done {
                // Not the table's any more (unmapped meanwhile): as a page
                // that is not there.
                ok &= plain(piece, host_at, next - piece);
            }
            COUNTS[usize::from(write)].fetch_add(1, Ordering::Relaxed);
        } else if run.is_none() {
            run = Some(piece);
        }
        piece = next;
    }
    if let Some(from) = run {
        ok &= plain(from, host.wrapping_add(from - at), end - from);
    }
    Some(ok)
}

/// An access to `at` faulted (`write`: a write): whether the runtime mapped
/// the page its table shows there, so that the access can be made again.
/// Called first by the guards' handler.
pub(crate) fn fault(at: usize, write: bool, pc: usize) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let Some(hooks) = HOOKS.get() else {
        return false;
    };
    let done = (hooks.fault)(at, write, pc);
    if done {
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_and_stamps_follow_the_table() {
        // Far from any real memory (and from the GPU-only test's, at 0x7e00...).
        let base = 0x7c00_0000_0000usize;
        assert!(!any(base, base + 4 * PAGE));
        title_memory_soft(base + PAGE, 2 * PAGE, true);
        assert!(any(base, base + 2 * PAGE));
        assert!(!all(base, base + 2 * PAGE));
        assert!(all(base + PAGE, base + 3 * PAGE));
        let (first, written) = writes(base + PAGE, base + 3 * PAGE).expect("all the table's");
        assert_eq!(written.len(), 2);
        assert!(written.iter().all(|&(_, w)| w < first));
        // Nothing new: nothing past the asking.
        let (second, again) = writes(base + PAGE, base + 3 * PAGE).unwrap();
        assert!(again.iter().all(|&(_, w)| w <= second));
        changed(base + 2 * PAGE, 1);
        let (_, after) = writes(base + PAGE, base + 3 * PAGE).unwrap();
        assert!(
            after
                .iter()
                .any(|&(page, w)| page == (base + 2 * PAGE) / PAGE && w > second)
        );
        title_memory_soft(base + PAGE, 2 * PAGE, false);
        assert!(!any(base, base + 4 * PAGE));
        assert!(writes(base + PAGE, base + 3 * PAGE).is_none());
    }

    /// A table of our own: the page's bytes by its address.
    static FAKE: std::sync::Mutex<Option<std::collections::HashMap<usize, Vec<u8>>>> =
        std::sync::Mutex::new(None);

    fn fake_read_write(title: usize, host: *mut u8, len: usize, write: bool) -> bool {
        let mut fake = FAKE.lock().unwrap();
        let Some(page) = fake
            .get_or_insert_with(Default::default)
            .get_mut(&(title - title % PAGE))
        else {
            return false;
        };
        let within = title % PAGE;
        // SAFETY: the caller's `len` bytes.
        let host = unsafe { std::slice::from_raw_parts_mut(host, len) };
        if write {
            page[within..within + len].copy_from_slice(host);
        } else {
            host.copy_from_slice(&page[within..within + len]);
        }
        true
    }

    fn fake_fault(_: usize, _: bool, _: usize) -> bool {
        false
    }

    /// A copy of title memory that holds a real hole (nothing mapped, and
    /// not the table's) beside pages the table shows: the bulk read fails on
    /// the hole and the copy goes on region by region (`host::read_sparse`).
    /// The table's pages lie in reserved memory too, and must be read
    /// through it, not taken for holes and filled with zeros (window copies
    /// of the heap held zeros for streamed pages until the next change of
    /// mapping: the ground and the body missing, play-20261127-232330).
    #[test]
    fn a_copy_around_a_hole_reads_the_table_pages_beside_it() {
        use windows_sys::Win32::System::Memory::{
            MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        use_soft_pages(SoftHooks {
            read_write: fake_read_write,
            fault: fake_fault,
        });
        // Four pages reserved: a hole, two the table shows, a hole.
        // SAFETY: a plain reservation of our own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE, PAGE_READWRITE) }
            as usize;
        assert_ne!(base, 0);
        for (k, byte) in [(1, 3u8), (2, 4u8)] {
            FAKE.lock()
                .unwrap()
                .get_or_insert_with(Default::default)
                .insert(base + k * PAGE, vec![byte; PAGE]);
            title_memory_soft(base + k * PAGE, PAGE, true);
        }
        let mut out = vec![0xffu8; 4 * PAGE];
        crate::host::copy_mapped(out.as_mut_ptr(), base as *const u8, 4 * PAGE, false);
        assert!(
            out[..PAGE].iter().all(|&b| b == 0),
            "the hole reads as zeros"
        );
        assert!(
            out[PAGE..2 * PAGE].iter().all(|&b| b == 3),
            "a table page beside a hole is read through the table"
        );
        assert!(out[2 * PAGE..3 * PAGE].iter().all(|&b| b == 4));
        assert!(out[3 * PAGE..].iter().all(|&b| b == 0));
        for k in [1, 2] {
            title_memory_soft(base + k * PAGE, PAGE, false);
        }
        // SAFETY: our reservation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// The kernel's copies of title memory (`crate::host`) read and write
    /// pages the table shows through it, and the others as before, in one
    /// call; the guards' questions about such pages are answered from the
    /// table's stamps.
    #[test]
    fn copies_of_title_memory_go_through_the_table() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        use_soft_pages(SoftHooks {
            read_write: fake_read_write,
            fault: fake_fault,
        });
        // Three pages: the first committed, the next two only reserved (the
        // table shows the middle one).
        // SAFETY: plain reservations of our own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 3 * PAGE, MEM_RESERVE, PAGE_READWRITE) }
            as usize;
        assert_ne!(base, 0);
        // SAFETY: inside the reservation.
        assert!(
            !unsafe { VirtualAlloc(base as *const _, PAGE, MEM_COMMIT, PAGE_READWRITE) }.is_null()
        );
        // SAFETY: committed just now.
        unsafe { (base as *mut u8).write_bytes(1, PAGE) };
        FAKE.lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .insert(base + PAGE, vec![2; PAGE]);
        title_memory_soft(base + PAGE, PAGE, true);
        let mut out = vec![0u8; 2 * PAGE];
        assert!(crate::host::read_into(
            (base + PAGE / 2) as *const u8,
            &mut out[..PAGE]
        ));
        assert!(
            out[..PAGE / 2].iter().all(|&b| b == 1) && out[PAGE / 2..PAGE].iter().all(|&b| b == 2)
        );
        // The third page is not there: not all read.
        assert!(!crate::host::read_into(
            (base + PAGE) as *const u8,
            &mut out
        ));
        // Written through the table, and the committed page in place.
        let bytes = vec![7u8; PAGE];
        crate::host::write_mapped((base + PAGE / 2) as *mut u8, bytes.as_ptr(), PAGE);
        // SAFETY: committed.
        assert_eq!(unsafe { ((base + PAGE - 1) as *const u8).read() }, 7);
        assert_eq!(
            FAKE.lock().unwrap().as_ref().unwrap()[&(base + PAGE)][PAGE / 2 - 1],
            7
        );
        assert_eq!(
            FAKE.lock().unwrap().as_ref().unwrap()[&(base + PAGE)][PAGE / 2],
            2
        );
        // The guards' question: the table's stamps.
        let (asked, _) =
            crate::watch::writes(base + PAGE, base + 2 * PAGE, true).expect("the table's");
        let (_, again) = crate::watch::writes(base + PAGE, base + 2 * PAGE, true).unwrap();
        assert!(again.iter().all(|&(_, w)| w <= asked), "nothing new");
        crate::watch::writing(base + PAGE + 8, 8);
        let (_, after) = crate::watch::writes(base + PAGE, base + 2 * PAGE, true).unwrap();
        assert!(after.iter().any(|&(_, w)| w > asked), "a notice stamps it");
        title_memory_soft(base + PAGE, PAGE, false);
        // SAFETY: our reservation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// The title's page pool is a view of the physical pages its page-mapping
    /// copies put in its tiled heap, which the table shows there. What is
    /// written through the pool (by the title's processor, which faults on a
    /// guard of the pool's page set on the table page's behalf, or told: a
    /// read into the pool) is a change of the table's page at the heap: the
    /// GPU side's copies of the heap take it again, also where the table
    /// shows only part of what they ask about, and the guards' quick answers
    /// ("nothing new") leave such memory to them.
    ///
    /// Before: nothing guarded the pool for a table page (the table page is
    /// never guarded itself, and `cover` starts from guarded blocks), and a
    /// notice of a write at the pool stamped only table pages at the pool:
    /// the heap's copies kept what the page held when they first took it
    /// (streamed vertex data, broken characters and black screens, run
    /// play-20261127-214907).
    #[test]
    fn writes_through_the_pool_are_changes_of_the_table_pages_that_show_its_pages() {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MEM_RELEASE, MEM_RESERVE,
            MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
            VirtualAlloc, VirtualFree,
        };
        use_soft_pages(SoftHooks {
            read_write: fake_read_write,
            fault: fake_fault,
        });
        // Two physical pages; the pool: a view of both; the heap: two pages
        // reserved, the first of which the table shows (the pool's first
        // page), the second nothing.
        // SAFETY: a pagefile-backed section of our own.
        let section = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                (2 * PAGE) as u32,
                std::ptr::null(),
            )
        };
        assert!(!section.is_null());
        // SAFETY: the whole of it.
        let pool = unsafe { MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, 2 * PAGE) }.Value as usize;
        assert_ne!(pool, 0);
        // SAFETY: a plain reservation of our own.
        let heap = unsafe { VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_RESERVE, PAGE_READWRITE) }
            as usize;
        assert_ne!(heap, 0);
        // As the runtime tells it (`xmem`'s `map` and `soft::apply`).
        crate::inplace::title_memory_view(pool, 2 * PAGE, section as usize, 0);
        FAKE.lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .insert(heap, vec![0; PAGE]);
        crate::watch::title_memory_unmapping(heap, PAGE);
        title_memory_soft(heap, PAGE, true);
        crate::watch::title_memory_remapped(heap, PAGE);
        crate::inplace::title_memory_view(heap, PAGE, section as usize, 0);
        let page = heap / PAGE;
        // (What the texture pass's warning says of the texture's pages.)
        let (shown, changed_at) = texture_pages(heap, 2 * PAGE);
        assert_eq!(shown, 1);
        assert!(changed_at.is_some_and(|at| at <= crate::frame::current()));
        let newer = |answer: &(u64, Vec<(usize, u64)>), than: u64| {
            answer.1.iter().any(|&(p, w)| p == page && w > than)
        };

        // A copy of the heap's table page takes it.
        let first = crate::watch::writes(heap, heap + PAGE, true).expect("the table's");
        let again = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        assert!(!newer(&again, first.0), "nothing new");
        // The title's processor writes the pool's page: a fault, the pool's
        // guard opened, the heap's page stamped.
        // SAFETY: the pool is mapped read-write (read-only for the moment by
        // a guard of ours, which the fault opens).
        unsafe { (pool as *mut u64).write_volatile(0x5eed) };
        let after = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        assert!(
            newer(&after, again.0),
            "a write through the pool is a change of the heap's page"
        );
        // A read into the pool, told: the same.
        crate::watch::writing(pool + 64, 8);
        let told = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        assert!(
            newer(&told, after.0),
            "a told write at the pool stamps the heap's page"
        );

        // A copy that holds the table page and a page the table does not
        // show: the guards answer for the other, the table's stamps for it.
        let mixed = crate::watch::writes(heap, heap + 2 * PAGE, true).expect("view memory");
        let quiet = crate::watch::writes(heap, heap + 2 * PAGE, true).unwrap();
        assert!(!newer(&quiet, mixed.0), "nothing new");
        // SAFETY: as above.
        unsafe { (pool as *mut u64).add(1).write_volatile(0xfeed) };
        let changed = crate::watch::writes(heap, heap + 2 * PAGE, true).unwrap();
        assert!(
            newer(&changed, quiet.0),
            "the table's page in a copy of more is taken again"
        );
        // A page taken before and changed since is taken whole.
        assert_eq!(
            crate::watch::parts_written(&[(page, quiet.0)]),
            vec![u16::MAX]
        );
        // The quick answers do not speak for it.
        assert_eq!(
            crate::watch::nothing_new_quick(heap, heap + 2 * PAGE, u64::MAX),
            Some(false)
        );
        assert!(!crate::watch::nothing_new(
            heap,
            heap + 2 * PAGE,
            page,
            &[u64::MAX, u64::MAX],
            u64::MAX
        ));
        assert!(crate::watch::asked(heap, heap + PAGE).is_none());

        // The pool's page open across an asking (here the kernel writes it,
        // and the guards leave it alone; a page that rests after a fault is
        // the same), written meanwhile with nothing faulting, and guarded
        // again at the next asking: the table's page is taken again then.
        // (Before, only the first write's fault stamped it: run
        // play-20261127-225017, VICTORY_REFRESH_CHECK=1, windows of the heap
        // stale three refreshes in a row.)
        let kernel = crate::watch::kernel_writing(pool, 8);
        let open = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        // SAFETY: mapped read-write, and open while the kernel writes it.
        unsafe { (pool as *mut u64).add(2).write_volatile(0xbeef) };
        drop(kernel);
        let guarded = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        assert!(
            newer(&guarded, open.0),
            "what came through a view while it was open is taken when it is guarded again"
        );
        let calm = crate::watch::writes(heap, heap + PAGE, true).unwrap();
        assert!(!newer(&calm, guarded.0), "and nothing new after that");

        // Which of those also tell the textures there (`tell_textures`): a
        // view open until now, guarded again, yes; one that only cannot be
        // guarded for the moment, not at every asking.
        assert!(
            crate::watch::guard_soft_aliases(heap, heap + PAGE).is_empty(),
            "guarded since"
        );
        let kernel = crate::watch::kernel_writing(pool, 8);
        assert_eq!(
            crate::watch::guard_soft_aliases(heap, heap + PAGE),
            vec![(heap, false)]
        );
        drop(kernel);
        assert_eq!(
            crate::watch::guard_soft_aliases(heap, heap + PAGE),
            vec![(heap, true)]
        );
        assert!(crate::watch::guard_soft_aliases(heap, heap + PAGE).is_empty());

        crate::watch::title_memory_unmapping(heap, 2 * PAGE);
        title_memory_soft(heap, PAGE, false);
        crate::watch::title_memory_unmapping(pool, 2 * PAGE);
        // SAFETY: ours, and nothing uses them any more.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: pool as *mut _,
            });
            CloseHandle(section);
            VirtualFree(heap as *mut _, 0, MEM_RELEASE);
        }
    }
}
