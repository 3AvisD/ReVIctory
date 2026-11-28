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

/// The last change of each page the table showed, by the guards' askings
/// (`crate::watch`'s numbers): what [`writes`] answers with.
static STAMPS: RwLock<Option<std::collections::HashMap<usize, u64>>> = RwLock::new(None);

/// Since the last asking ([`counts`]): pages read and written through the
/// table by us, and faults handled.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// For the runtime's line: pages read through the table, pages written
/// through it, faults the guards' handler passed on to it; since the last
/// call.
pub fn soft_counts() -> [u64; 3] {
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
    if soft {
        changed(at, len);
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
    let now = crate::watch::next_asking();
    let mut stamps = STAMPS.write().unwrap_or_else(|e| e.into_inner());
    let stamps = stamps.get_or_insert_with(Default::default);
    for page in at / PAGE..at.saturating_add(len).div_ceil(PAGE) {
        stamps.insert(page, now);
    }
}

/// As `crate::watch::writes`, for a range all of whose pages the table
/// shows: a fresh asking number and the pages changed since tracking began
/// with the asking that stamped each. `None` if a page is not the table's.
pub(crate) fn writes(start: usize, end: usize) -> Option<(u64, Vec<(usize, u64)>)> {
    if !all(start, end) {
        return None;
    }
    let now = crate::watch::next_asking();
    let stamps = STAMPS.read().unwrap_or_else(|e| e.into_inner());
    let written = (start / PAGE..end.div_ceil(PAGE))
        .filter_map(|page| {
            stamps
                .as_ref()
                .and_then(|s| s.get(&page))
                .map(|&w| (page, w))
        })
        .collect();
    Some((now, written))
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
        // Far from any real memory.
        let base = 0x7e00_0000_0000usize;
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
}
