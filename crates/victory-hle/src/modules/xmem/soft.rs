//! A software page table for streamed memory (`VICTORY_SOFT_PAGES`).
//!
//! The title streams its textures by mapping physical pages into a pool
//! (`XMemMapPhysicalPagesScatter`) and having the GPU copy those mappings
//! into its tiled heap (`CopyPageMappingsBatchX`, about 6,000 pages a second
//! while driving). Each page was a view of its own (`MapViewOfFile3`) and an
//! unmapping (`UnmapViewOfFile2`), system calls that wait for the process's
//! one address-space lock: 0.15-2 ms a page while the world streams in, the
//! copier's backlog held DirectStorage's status entries, and the title froze
//! for seconds.
//!
//! On the console a page-mapping copy changes the GPU's page tables only:
//! "CPU page tables are unmodified by this API" (the GDK's
//! `CopyPageMappingsX` remarks). The title's processor never reads or writes
//! a copy's destination; what does here is ours: texture refreshes, the
//! kernel's copies of title memory, what shaders wrote put back. So with
//! the switch a copy's destination pages are only noted here, page by page
//! (the physical page each shows), in the call, with no system call:
//! - our GPU side reads and writes them through this table
//!   (`victory_gpu::use_soft_pages`, [`read_write`]: into the section's own
//!   view, never the address), and is told of each change as of a mapping
//!   (`title_memory_unmapping`, `_remapped`, `_view`, `_soft`);
//! - a processor access to such a page (anyone's: a title thread's, or ours
//!   in place) faults, and the page is mapped then ([`fault`], one
//!   `MapViewOfFile3`); a later change of a page so mapped unmaps it;
//! - status entries wait for nothing: no copy is left to do.
//!
//! `VICTORY_SOFT_PAGES=2` also takes the title's own maps into its page
//! pool (the reservations copies take their pages from) this way: they are
//! mapped when the title's processor first touches them. Unset or `0`: off.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};

use super::{PAGE, Physical, Slice};

/// `VICTORY_SOFT_PAGES`: 0 off, 1 page-mapping copies, 2 also the title's
/// maps into its page pool.
pub(super) fn level() -> u8 {
    const UNSET: u8 = u8::MAX;
    static LEVEL: AtomicU8 = AtomicU8::new(UNSET);
    match LEVEL.load(Ordering::Relaxed) {
        UNSET => {
            // (Read by the GPU side, which takes the same path:
            // docs/streaming-paths.md.)
            let level = victory_gpu::soft_pages_level();
            LEVEL.store(level, Ordering::Relaxed);
            if level > 0 {
                tracing::info!(
                    level,
                    "page-mapping copies (and with 2 the title's maps into its page pool) go into a table of ours, pages mapped when touched (VICTORY_SOFT_PAGES)"
                );
            } else {
                tracing::info!(
                    "streaming as at 2026-11-27 11:55: the page copier, the title's maps, DirectStorage and textures copied back of that build \
                     (VICTORY_SOFT_PAGES off; =1 for the table of streamed pages; docs/streaming-paths.md)"
                );
            }
            level
        }
        level => level,
    }
}

/// A page the table shows: its physical page, whether a view of it is
/// mapped at the address (a fault asked for it), and whether the
/// placeholder there is the page's own (no cut needed to map it).
struct Entry {
    slice: Slice,
    mapped: bool,
    own: bool,
}

/// The pages the table shows, by address. Taken after [`super::PHYSICAL`]
/// and the GPU side's change of mapping where those are taken; the GPU side
/// is never told anything with it held (it may hold its own locks and ask
/// to read through the table).
static TABLE: LazyLock<RwLock<BTreeMap<usize, Entry>>> = LazyLock::new(Default::default);
/// Whether the table ever showed a page: the hot paths' way out.
static ANY: AtomicBool = AtomicBool::new(false);

fn table() -> std::sync::RwLockReadGuard<'static, BTreeMap<usize, Entry>> {
    TABLE.read().unwrap_or_else(|e| e.into_inner())
}

fn table_mut() -> std::sync::RwLockWriteGuard<'static, BTreeMap<usize, Entry>> {
    TABLE.write().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// This thread holds [`TABLE`] for a change: a fault now is not one to
    /// take here (it would wait for itself).
    static CHANGING: Cell<bool> = const { Cell::new(false) };
}

/// Since the copier's last line, by index: 0 pages changed in the table,
/// 1 of them left as they were (the same page), 2 page-mapping copies done
/// in the table, 3 the title's maps done in it (level 2), 4 faults that
/// mapped a page, 5 nanoseconds in them, 6 pages unmapped because the table
/// changed them after a fault, 7 views of before taken away for the table,
/// 8 pages handed back to ordinary mapping (the title mapped them itself),
/// 9 pages mapped before a kernel write into them, 10 faults on pages the
/// table showed and could not map, 11 faults of the title's own code (its
/// image), 12 reads through the table answered with zeros because the page
/// was never committed anywhere, 13 reads through it that found only zeros.
static COUNTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];

fn count(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Ordering::Relaxed);
}

/// The title's reservations that can take physical pages (placeholders):
/// base and bytes; and those page-mapping copies took pages from (its page
/// pool; level 2).
static RESERVED: Mutex<BTreeMap<usize, (usize, bool)>> = Mutex::new(BTreeMap::new());

/// `XMemVirtualAlloc` made the placeholder reservation `[at, at + len)`.
pub(super) fn reserved(at: usize, len: usize) {
    RESERVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(at, (len, false));
}

/// The reservation holding `at`: base, bytes, a pool.
fn reservation(at: usize) -> Option<(usize, usize, bool)> {
    let reserved = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
    reserved
        .range(..=at)
        .next_back()
        .filter(|(base, r)| at < *base + r.0)
        .map(|(&base, &(len, pool))| (base, len, pool))
}

/// Copies take pages from `at`: its reservation is a page pool.
fn pool_seen(at: usize) {
    let mut reserved = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((base, r)) = reserved.range_mut(..=at).next_back()
        && at < *base + r.0
        && !r.1
    {
        r.1 = true;
        tracing::info!(
            at = format_args!("{base:#x}"),
            mb = r.0 >> 20,
            "the title's page pool (copies take their pages from it)"
        );
    }
}

/// Whether the title's maps of `pages` (addresses) go into the table: level
/// 2, and all of them in a page pool.
pub(super) fn takes_title_maps(pages: impl IntoIterator<Item = usize>) -> bool {
    level() >= 2
        && pages
            .into_iter()
            .all(|at| at % PAGE == 0 && reservation(at).is_some_and(|r| r.2))
}

/// What the table shows at `at` (page-aligned or not).
pub(super) fn slice_at(at: usize) -> Option<Slice> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    table().get(&(at - at % PAGE)).map(|e| e.slice.clone())
}

/// Whether the table shows a page of `[base, base + len)`.
fn shows(base: usize, len: usize) -> bool {
    ANY.load(Ordering::Acquire)
        && len > 0
        && table()
            .range(base - base % PAGE..base.saturating_add(len))
            .next()
            .is_some()
}

/// What is shown at `at` now: the table's page, or a view's.
fn shown(physical: &Physical, at: usize) -> Option<Slice> {
    slice_at(at).or_else(|| physical.slice_at(at))
}

fn hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        victory_gpu::use_soft_pages(victory_gpu::SoftHooks { read_write, fault });
    });
}

/// The page-mapping copies `ranges` (destination, source or 0, bytes) in
/// the table, in order, in the call; `None` if a range is not on whole
/// pages (done as before then).
pub(super) fn copies(ranges: &[(u64, u64, u64)]) -> Option<bool> {
    let pages: Vec<(usize, Option<usize>)> = ranges
        .iter()
        .flat_map(|&(to, from, len)| {
            (0..len as usize)
                .step_by(PAGE)
                .map(move |k| (to as usize + k, (from != 0).then_some(from as usize + k)))
        })
        .collect();
    if pages
        .iter()
        .any(|p| p.0 % PAGE != 0 || p.1.is_some_and(|from| from % PAGE != 0))
    {
        return None;
    }
    for &(to, _, len) in ranges {
        victory_gpu::title_memory_streamed(to as usize, len as usize);
    }
    if let Some(&(_, Some(from))) = pages.iter().find(|p| p.1.is_some()) {
        pool_seen(from);
    }
    count(2, 1);
    let _costed = super::Costed::begin(None);
    let _busy = super::Busy::begin();
    let mut physical = super::physical();
    let changing = victory_gpu::title_memory_remapping();
    let mut ok = true;
    // Each page's source as the copies before it in the call left it.
    let mut now: std::collections::HashMap<usize, Option<Slice>> = std::collections::HashMap::new();
    let mut wanted: Vec<(usize, Option<Slice>)> = Vec::with_capacity(pages.len());
    for (to, from) in pages {
        let slice = from.map(|from| {
            now.get(&from)
                .cloned()
                .unwrap_or_else(|| shown(&physical, from))
        });
        ok &= !matches!(slice, Some(None));
        let slice = slice.flatten();
        now.insert(to, slice.clone());
        wanted.push((to, slice));
    }
    apply(&mut physical, wanted);
    drop(changing);
    drop(physical);
    super::title_waits_line();
    Some(ok)
}

/// The title's maps of `wanted` (address, page number or 0) in the table
/// (level 2, [`takes_title_maps`]); false if a page is not the title's.
pub(super) fn title_maps(wanted: &[(usize, usize)]) -> bool {
    count(3, 1);
    let mut ok = true;
    let slices: Vec<(usize, Option<Slice>)> = {
        let table = super::page_table();
        wanted
            .iter()
            .map(|&(at, page)| {
                let slice = (page != 0)
                    .then(|| table.pages.get(&page).cloned())
                    .flatten();
                if page != 0 && slice.is_none() {
                    tracing::warn!(page, "a map of the title's: unknown page");
                    ok = false;
                }
                (at, slice)
            })
            .collect()
    };
    for &(at, _) in wanted {
        victory_gpu::title_memory_streamed(at, PAGE);
    }
    let _costed = super::Costed::begin(Some(wanted.len()));
    let _busy = super::Busy::begin();
    let mut physical = super::physical();
    let changing = victory_gpu::title_memory_remapping();
    apply(&mut physical, slices);
    drop(changing);
    drop(physical);
    ok
}

/// Puts `wanted` (page address, what it is to show) into the table, in
/// order (the last of an address counts). With [`super::PHYSICAL`] and the
/// GPU side's change of mapping held.
fn apply(physical: &mut Physical, wanted: Vec<(usize, Option<Slice>)>) {
    hooks();
    // The last asked of each page, in the order first asked.
    let mut last: BTreeMap<usize, Option<Slice>> = BTreeMap::new();
    let mut order: Vec<usize> = Vec::with_capacity(wanted.len());
    for (at, slice) in wanted {
        if last.insert(at, slice).is_none() {
            order.push(at);
        }
    }
    // Views of before there go (one cut at a time: a view of many pages is
    // mapped again around them, as the title's own unmapping does).
    for &at in &order {
        let viewed = physical
            .views
            .range(..=at)
            .next_back()
            .is_some_and(|(base, (size, _))| at < base + size);
        if viewed {
            super::unmap(physical, at, PAGE);
            count(7, 1);
        }
    }
    let same = |e: &Entry, s: &Slice| {
        std::sync::Arc::ptr_eq(&e.slice.section, &s.section) && e.slice.index == s.index
    };
    // What changes, with what was shown before (for the notes).
    let mut changed: Vec<(usize, Option<Slice>, Option<Slice>)> = Vec::with_capacity(order.len());
    {
        let mut table = table_mut();
        CHANGING.set(true);
        for &at in &order {
            let want = last.remove(&at).flatten();
            let before = table.get(&at);
            if let (Some(e), Some(s)) = (before, &want)
                && same(e, s)
            {
                count(1, 1);
                continue;
            }
            // Nothing there before, nothing after (a view of before, if any,
            // went above).
            if before.is_none() && want.is_none() {
                continue;
            }
            // A page mapped by a fault: unmapped first, its placeholder its own.
            let mut own = physical.holes.remove(&at) == Some(PAGE);
            if let Some(e) = before {
                own |= e.own;
                if e.mapped {
                    victory_gpu::title_memory_soft(at, PAGE, false);
                    own = unmap_view(at);
                    count(6, 1);
                }
            }
            let old = match &want {
                Some(slice) => table
                    .insert(
                        at,
                        Entry {
                            slice: slice.clone(),
                            mapped: false,
                            own,
                        },
                    )
                    .map(|e| e.slice),
                None => {
                    if own {
                        physical.holes.insert(at, PAGE);
                    }
                    table.remove(&at).map(|e| e.slice)
                }
            };
            // (Only atomic bits on the GPU side: nothing it locks.)
            victory_gpu::title_memory_soft(at, PAGE, want.is_some());
            changed.push((at, old, want));
        }
        if !table.is_empty() {
            ANY.store(true, Ordering::Release);
        }
        CHANGING.set(false);
    }
    count(0, changed.len() as u64);
    // The notes, as for a mapping (`super::prepare`, `super::tell`).
    for (at, old, new) in changed {
        {
            let mut shown = super::shown_mut();
            if let Some(old) = &old {
                shown.forget(at, PAGE, old);
            }
            if let Some(new) = &new {
                shown.note(at, PAGE, new);
            }
        }
        victory_gpu::title_memory_unmapping(at, PAGE);
        if let Some(new) = &new {
            victory_gpu::title_memory_remapped(at, PAGE);
            victory_gpu::title_memory_view(
                at,
                PAGE,
                new.section.handle as usize,
                (new.index * PAGE) as u64,
            );
        }
    }
}

/// Unmaps the view a fault mapped at `at`, leaving its placeholder: whether
/// that is the page's own now.
fn unmap_view(at: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_PRESERVE_PLACEHOLDER, MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile2,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: a view a fault mapped; it becomes a placeholder again.
    super::counted(super::Call::Unmap, || unsafe {
        UnmapViewOfFile2(
            GetCurrentProcess(),
            MEMORY_MAPPED_VIEW_ADDRESS {
                Value: at as *mut _,
            },
            MEM_PRESERVE_PLACEHOLDER,
        )
    }) != 0
}

/// Before `[base, base + len)` is mapped, unmapped or freed some other way
/// (the title's own maps, the copies done as before): the table no longer
/// shows its pages, and pages a fault mapped are unmapped. With
/// [`super::PHYSICAL`] (and the change of mapping, unless freed) held.
pub(super) fn take(physical: &mut Physical, base: usize, len: usize) {
    if !shows(base, len) {
        return;
    }
    let first = base - base % PAGE;
    let taken: Vec<(usize, Entry)> = {
        let mut table = table_mut();
        CHANGING.set(true);
        let at: Vec<usize> = table.range(first..base + len).map(|(&at, _)| at).collect();
        let taken = at
            .into_iter()
            .filter_map(|at| {
                table.remove(&at).map(|mut e| {
                    if e.mapped {
                        victory_gpu::title_memory_soft(at, PAGE, false);
                        e.own = unmap_view(at);
                        count(6, 1);
                    }
                    victory_gpu::title_memory_soft(at, PAGE, false);
                    (at, e)
                })
            })
            .collect();
        CHANGING.set(false);
        taken
    };
    count(8, taken.len() as u64);
    for (at, e) in taken {
        if e.own {
            physical.holes.insert(at, PAGE);
        }
        super::shown_mut().forget(at, PAGE, &e.slice);
        victory_gpu::title_memory_unmapping(at, PAGE);
    }
}

/// `[base, base + len)` is freed (`len` 0: the whole reservation at
/// `base`): the table forgets it, unmapping what faults mapped.
pub(super) fn freed(base: usize, len: usize) {
    let len = if len == 0 {
        match reservation(base) {
            Some((at, bytes, _)) if at == base => {
                RESERVED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&base);
                bytes
            }
            _ => return,
        }
    } else {
        len
    };
    if !shows(base, len) {
        return;
    }
    let mut physical = super::physical();
    let _changing = victory_gpu::title_memory_remapping();
    take(&mut physical, base, len);
}

/// The kernel is about to write title memory `[at, at + len)` (a file read):
/// it does not fault, so the pages of it the table shows are mapped first.
pub(crate) fn before_kernel_write(at: usize, len: usize) {
    if !shows(at, len) {
        return;
    }
    let pages: Vec<usize> = table()
        .range(at - at % PAGE..at.saturating_add(len))
        .filter(|e| !e.1.mapped)
        .map(|e| *e.0)
        .collect();
    for page in pages {
        if map_now(page) {
            count(9, 1);
        }
    }
}

/// Maps the page at `page` as the table shows it, unless it is mapped:
/// whether it is now.
fn map_now(page: usize) -> bool {
    let mut table = table_mut();
    let Some(e) = table.get_mut(&page) else {
        return false;
    };
    if e.mapped {
        return true;
    }
    // A cut and a map, retried once: another thread may be cutting the same
    // placeholder.
    CHANGING.set(true);
    let done = super::show(page, PAGE, &e.slice, e.own) || super::show(page, PAGE, &e.slice, false);
    CHANGING.set(false);
    if done {
        e.mapped = true;
        e.own = true;
        let (section, offset) = (
            e.slice.section.handle as usize,
            (e.slice.index * PAGE) as u64,
        );
        drop(table);
        // Ordinary view memory from now on (guarded and asked as such), and
        // writable: the same bytes guarded at other views are looked at
        // again.
        victory_gpu::title_memory_soft_mapped(page, PAGE, section, offset);
    }
    done
}

/// A processor access to `at` faulted: maps the page the table shows there,
/// if it does and nothing is mapped there yet. Called first by the GPU
/// side's exception handler.
fn fault(at: usize, write: bool, pc: usize) -> bool {
    if CHANGING.get() || !ANY.load(Ordering::Acquire) {
        return false;
    }
    let page = at - at % PAGE;
    // Mapped already (another thread was first, or a guard of the GPU side
    // made it read-only): not ours.
    if table().get(&page).is_none_or(|e| e.mapped) {
        return false;
    }
    let started = std::time::Instant::now();
    let done = map_now(page);
    if done {
        count(4, 1);
        count(5, started.elapsed().as_nanos() as u64);
        let title = title_offset(pc);
        if title.is_some() {
            count(11, 1);
        }
        // The first ones said, by who touched the page: the title's code
        // (its image) or ours.
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
            let by = match title {
                Some(offset) => format!("title+{offset:#x}"),
                None => format!("{pc:#x} (not the title's code)"),
            };
            tracing::info!(
                at = format_args!("{at:#x}"),
                write,
                by,
                "a page shown by the table of streamed pages was touched and mapped (VICTORY_SOFT_PAGES)"
            );
        }
    } else {
        count(10, 1);
    }
    done
}

/// `pc`'s offset in the title's main image, if it lies in it.
fn title_offset(pc: usize) -> Option<usize> {
    static IMAGE: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    let &(base, size) = IMAGE
        .get_or_init(|| {
            let base = crate::runtime::main_image()?;
            // SAFETY: a mapped PE image: its DOS header's offset of the NT
            // headers, and the optional header's `SizeOfImage` (0x50 into them).
            let size = unsafe {
                let nt =
                    base + (base as *const u8).add(0x3c).cast::<u32>().read_unaligned() as usize;
                (nt as *const u8).add(0x50).cast::<u32>().read_unaligned() as usize
            };
            Some((base, size))
        })
        .as_ref()?;
    (base..base + size).contains(&pc).then(|| pc - base)
}

/// Copies between title memory at `title` (inside one page) and host
/// memory at `host` (`write`: into title memory), through the section's own
/// view of the page the table shows there. False if it shows none.
fn read_write(title: usize, host: *mut u8, len: usize, write: bool) -> bool {
    let page = title - title % PAGE;
    let within = title - page;
    if within + len > PAGE {
        return false;
    }
    let Some(slice) = table().get(&page).map(|e| e.slice.clone()) else {
        return false;
    };
    let committed = super::on_wine()
        || slice.section.committed[slice.index / 64].load(Ordering::Acquire) >> (slice.index % 64)
            & 1
            != 0;
    if !write && !committed {
        // Never written anywhere: zeros.
        count(12, 1);
        // SAFETY: the caller's `len` writable bytes.
        unsafe { host.write_bytes(0, len) };
        return true;
    }
    let copy = |at: *mut u8| {
        // SAFETY: committed bytes of the section's own view (or of a view of
        // ours), `len` of them from `within` on, and the caller's bytes.
        unsafe {
            if write {
                std::ptr::copy_nonoverlapping(host, at.add(within), len);
            } else {
                std::ptr::copy_nonoverlapping(at.add(within), host, len);
            }
        }
    };
    match slice.section.window(slice.index, 1) {
        Some(at) => copy(at as *mut u8),
        None => match super::View::map(&slice, 1) {
            Some(mut view) => copy(view.bytes().as_mut_ptr()),
            None => return false,
        },
    }
    // (For the line: what our GPU side reads there is all zeros.)
    // SAFETY: the caller's `len` bytes, filled just now.
    if !write && unsafe { std::slice::from_raw_parts(host.cast_const(), len) }.iter().all(|&b| b == 0) {
        count(13, 1);
    }
    true
}

/// For the copier's line: what the table did since the last one.
pub(super) fn line(secs: f64) -> Option<String> {
    if level() == 0 && !ANY.load(Ordering::Acquire) {
        return None;
    }
    let n: [u64; 14] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    let [read, written, passed, told_elsewhere, through_other, gpu_only] = victory_gpu::soft_counts();
    let (pages, mapped) = {
        let table = table();
        (table.len(), table.values().filter(|e| e.mapped).count())
    };
    let per = |n: u64| n as f64 / secs;
    Some(format!(
        "streamed pages in our table (VICTORY_SOFT_PAGES={}) per second: {:.0} pages changed ({:.0} of them the same page again) by {:.1} page-mapping copies and {:.1} maps of the title's; \
         {:.1} pages touched and mapped ({:.1} by the title's code, the rest by ours; {:.2} ms in those faults; the GPU side's handler passed {:.1}; {:.1} could not be mapped), {:.1} so mapped unmapped again, \
         {:.1} views of before taken away, {:.1} handed back to the title's own maps, {:.1} mapped for a kernel write; our GPU side read {:.0} and wrote {:.0} pages through it \
         (reads that found only zeros {:.0}, {:.0} of them of pages never committed); pages in it changed by writes told or done at an address of theirs {:.1}, whose other view (its page pool) was opened for writing {:.1}; {:.1} pages put in it in memory only the GPU uses; now {} pages in it, {} of them mapped",
        level(),
        per(n[0]),
        per(n[1]),
        per(n[2]),
        per(n[3]),
        per(n[4]),
        per(n[11]),
        n[5] as f64 / 1e6 / secs,
        per(passed),
        per(n[10]),
        per(n[6]),
        per(n[7]),
        per(n[8]),
        per(n[9]),
        per(read),
        per(written),
        per(n[12] + n[13]),
        per(n[12]),
        per(told_elsewhere),
        per(through_other),
        per(gpu_only),
        pages,
        mapped
    ))
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE,
        VirtualQuery,
    };

    use super::super::{
        PAGES_64K, XMemAllocatePhysicalPages, XMemFreePhysicalPages, XMemMapPhysicalPages,
        XMemMapPhysicalPagesScatter, XMemVirtualAlloc, physical, shown_at, title_virtual_free,
        write_physical,
    };
    use super::*;

    /// Whether the table shows `at`, and whether a fault mapped it.
    fn mapped_at(at: usize) -> Option<bool> {
        table().get(&(at - at % PAGE)).map(|e| e.mapped)
    }

    /// One at a time: they count on the table and the views of before.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn allocate(n: usize) -> Vec<usize> {
        let (mut pages, mut given) = (vec![0; n], n);
        assert_eq!(
            XMemAllocatePhysicalPages(0, &mut given, pages.as_mut_ptr()),
            1
        );
        pages
    }

    fn reserve(n: usize) -> usize {
        let at = XMemVirtualAlloc(
            std::ptr::null_mut(),
            n * PAGE,
            MEM_RESERVE | PAGES_64K,
            0,
            PAGE_READWRITE,
        );
        assert!(!at.is_null());
        at as usize
    }

    fn state(at: usize) -> u32 {
        // SAFETY: plain data filled in by the query.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        assert_ne!(
            unsafe { VirtualQuery(at as *const c_void, &mut info, size_of_val(&info)) },
            0
        );
        info.State
    }

    /// The first word of the page at `at`, read through the table as our GPU
    /// side reads it.
    fn through_table(at: usize) -> Option<u64> {
        let mut word = [0u8; 8];
        read_write(at, word.as_mut_ptr(), 8, false).then(|| u64::from_le_bytes(word))
    }

    fn word(at: usize) -> *mut u64 {
        at as *mut u64
    }

    /// Copies go into the table and map nothing; what they show is read
    /// through it, and a processor's read faults the page in, showing the
    /// same; a later copy over a page so mapped unmaps it, and the next read
    /// faults in the new page; a copy from a page the table shows takes its
    /// page; DirectStorage's writes are seen there; unmapped pages read as
    /// nothing.
    #[test]
    fn copies_go_into_the_table_and_pages_are_mapped_when_touched() {
        let _alone = alone();
        const N: usize = 4;
        let pages = allocate(N);
        let (pool, heap) = (reserve(N), reserve(3 * N));
        let at = |base: usize, k: usize| base + k * PAGE;
        // The pool shows the pages, each marked.
        let to: Vec<*mut c_void> = (0..N).map(|k| at(pool, k) as *mut c_void).collect();
        assert_eq!(
            XMemMapPhysicalPagesScatter(to.as_ptr(), N, pages.as_ptr()),
            1
        );
        for k in 0..N {
            // SAFETY: mapped read-write.
            unsafe { word(at(pool, k)).write(100 + k as u64) };
        }
        assert_eq!(
            copies(&[(heap as u64, pool as u64, (N * PAGE) as u64)]),
            Some(true)
        );
        for k in 0..N {
            assert_eq!(state(at(heap, k)), MEM_RESERVE, "not mapped");
            assert_eq!(mapped_at(at(heap, k)), Some(false));
            assert_eq!(through_table(at(heap, k)), Some(100 + k as u64));
        }
        assert!(
            physical()
                .views
                .range(heap..heap + 3 * N * PAGE)
                .next()
                .is_none()
        );
        // A read in place faults the page in.
        // SAFETY: the table shows the page; the fault maps it.
        assert_eq!(unsafe { word(at(heap, 1)).read_volatile() }, 101);
        assert_eq!(mapped_at(at(heap, 1)), Some(true));
        assert_eq!(state(at(heap, 1)), MEM_COMMIT);
        assert_eq!(state(at(heap, 2)), MEM_RESERVE, "only the page touched");
        // A write through it lands in the physical page, seen at the pool.
        // SAFETY: mapped now.
        unsafe { word(at(heap, 1)).write_volatile(7) };
        // SAFETY: mapped read-write.
        assert_eq!(unsafe { word(at(pool, 1)).read() }, 7);
        // Another page copied over the page mapped: it goes; the next read
        // faults in the new one.
        assert_eq!(
            copies(&[(at(heap, 1) as u64, at(pool, 3) as u64, PAGE as u64)]),
            Some(true)
        );
        assert_eq!(mapped_at(at(heap, 1)), Some(false));
        assert_eq!(state(at(heap, 1)), MEM_RESERVE);
        // SAFETY: as above.
        assert_eq!(unsafe { word(at(heap, 1)).read_volatile() }, 103);
        // From a page the table shows (heap 0 shows pool 0) to another
        // address, and from what the same call just copied.
        assert_eq!(
            copies(&[
                (at(heap, N) as u64, heap as u64, PAGE as u64),
                (at(heap, N + 1) as u64, at(heap, N) as u64, PAGE as u64)
            ]),
            Some(true)
        );
        assert_eq!(through_table(at(heap, N)), Some(100));
        assert_eq!(through_table(at(heap, N + 1)), Some(100));
        // DirectStorage writes into the physical page: seen through the
        // table at each address showing it, which are said to it.
        assert!(write_physical(&pages[..1], 0, &55u64.to_le_bytes()));
        for k in [0, N, N + 1] {
            assert_eq!(through_table(at(heap, k)), Some(55));
        }
        let mut shown: Vec<usize> = shown_at(&pages[..1], 0, 8)
            .into_iter()
            .map(|r| r.0)
            .collect();
        shown.sort_unstable();
        let mut want = vec![pool, heap, at(heap, N), at(heap, N + 1)];
        want.sort_unstable();
        assert_eq!(shown, want);
        // Unmapped (null pages): nothing there any more.
        assert_eq!(
            copies(&[(heap as u64, 0, (3 * N * PAGE) as u64)]),
            Some(true)
        );
        assert!(
            (0..3 * N)
                .all(|k| mapped_at(at(heap, k)).is_none() && state(at(heap, k)) == MEM_RESERVE)
        );
        assert_eq!(through_table(heap), None);
        assert_eq!(shown_at(&pages[..1], 0, 8), vec![(pool, 8)]);
        // Not on whole pages: done as before.
        assert_eq!(copies(&[(heap as u64 + 8, pool as u64, PAGE as u64)]), None);
        assert_eq!(
            XMemMapPhysicalPagesScatter(to.as_ptr(), N, std::ptr::null()),
            1
        );
        assert_eq!(XMemFreePhysicalPages(N, pages.as_ptr()), 1);
    }

    /// One physical page at two addresses through the table: a write at one,
    /// faulted in, reads at the other; the title's own map of an address
    /// takes it out of the table; a freed reservation leaves it.
    #[test]
    fn one_page_at_two_addresses_and_the_title_taking_one_back() {
        // The title's maps and frees look at the table only with it on: off,
        // they take the path of 11:55 (`super::legacy`). `VICTORY_SOFT_PAGES=1`
        // runs this.
        if level() == 0 {
            eprintln!("skipped: the table of streamed pages is off (VICTORY_SOFT_PAGES=1 runs it)");
            return;
        }
        let _alone = alone();
        let pages = allocate(2);
        let (pool, heap) = (reserve(2), reserve(4));
        assert_eq!(
            XMemMapPhysicalPages(pool as *mut c_void, 2, pages.as_ptr()),
            pool as *mut c_void
        );
        assert_eq!(
            copies(&[
                (heap as u64, pool as u64, PAGE as u64),
                ((heap + 2 * PAGE) as u64, pool as u64, PAGE as u64)
            ]),
            Some(true)
        );
        // SAFETY: the table shows both; each fault maps one.
        unsafe {
            word(heap).write_volatile(0xabc);
            assert_eq!(word(heap + 2 * PAGE).read_volatile(), 0xabc);
        }
        // The title maps the second page itself where the table showed one.
        let second = (heap + 2 * PAGE) as *mut c_void;
        assert_eq!(XMemMapPhysicalPages(second, 1, pages[1..].as_ptr()), second);
        assert_eq!(mapped_at(heap + 2 * PAGE), None, "the title's own now");
        assert!(physical().views.contains_key(&(heap + 2 * PAGE)));
        // SAFETY: mapped by the title.
        assert_eq!(unsafe { word(heap + 2 * PAGE).read() }, 0);
        assert_eq!(XMemMapPhysicalPages(second, 1, std::ptr::null()), second);
        // The title frees its reservation: the table forgets what it showed
        // there, mapped by a fault or not.
        assert_eq!(
            copies(&[((heap + PAGE) as u64, pool as u64, PAGE as u64)]),
            Some(true)
        );
        assert_eq!(mapped_at(heap), Some(true));
        title_virtual_free(heap as *mut c_void, 0, MEM_RELEASE);
        assert!(table().range(heap..heap + 4 * PAGE).next().is_none());
        assert_eq!(
            XMemMapPhysicalPages(pool as *mut c_void, 2, std::ptr::null()),
            pool as *mut c_void
        );
        assert_eq!(XMemFreePhysicalPages(2, pages.as_ptr()), 1);
    }

    /// What a page costs in the table: copies of 2,048 pages over each other,
    /// against the same done with views (`super::super::map_aliases`).
    /// `cargo test --release -p victory-hle --lib soft_bench -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark"]
    fn soft_bench() {
        let _alone = alone();
        const N: usize = 2048;
        let pages = allocate(N);
        let (pool, heap) = (reserve(N), reserve(N));
        let to: Vec<*mut c_void> = (0..N).map(|k| (pool + k * PAGE) as *mut c_void).collect();
        assert_eq!(
            XMemMapPhysicalPagesScatter(to.as_ptr(), N, pages.as_ptr()),
            1
        );
        for soft in [true, false] {
            let started = std::time::Instant::now();
            for round in 0..10 {
                // Every page shows another one each round.
                let shift = (round * 7 % N) * PAGE;
                let ranges = [
                    (
                        heap as u64,
                        (pool + shift) as u64,
                        (N * PAGE - shift) as u64,
                    ),
                    ((heap + N * PAGE - shift) as u64, pool as u64, shift as u64),
                ];
                let ranges: Vec<(u64, u64, u64)> = ranges.into_iter().filter(|r| r.2 > 0).collect();
                if soft {
                    assert_eq!(copies(&ranges), Some(true));
                } else {
                    assert!(super::super::map_aliases(&ranges));
                }
            }
            println!(
                "{}: {:.2} us a page",
                if soft { "table" } else { "views" },
                started.elapsed().as_secs_f64() * 1e6 / (10 * N) as f64
            );
            if soft {
                assert_eq!(copies(&[(heap as u64, 0, (N * PAGE) as u64)]), Some(true));
            } else {
                assert!(super::super::map_aliases(&[(
                    heap as u64,
                    0,
                    (N * PAGE) as u64
                )]));
            }
        }
        assert_eq!(
            XMemMapPhysicalPagesScatter(to.as_ptr(), N, std::ptr::null()),
            1
        );
        assert_eq!(XMemFreePhysicalPages(N, pages.as_ptr()), 1);
    }

    /// The title's own maps into its page pool (level 2): in the table, the
    /// page mapped when the title's processor touches it, or before a kernel
    /// write; a copy takes its page from there; an unmap of a page so mapped
    /// unmaps it, and the physical page keeps what was written.
    #[test]
    fn the_titles_maps_into_its_pool_are_mapped_when_touched() {
        let _alone = alone();
        let pages = allocate(2);
        let (pool, heap) = (reserve(2), reserve(2));
        assert!(write_physical(&pages, 0, &[1u8; 8]));
        assert!(title_maps(&[(pool, pages[0]), (pool + PAGE, pages[1])]));
        assert_eq!(state(pool), MEM_RESERVE);
        assert_eq!(
            copies(&[(heap as u64, (pool + PAGE) as u64, PAGE as u64)]),
            Some(true)
        );
        assert_eq!(through_table(heap), Some(0));
        assert_eq!(through_table(pool), Some(u64::from_le_bytes([1; 8])));
        // SAFETY: the table shows it; the fault maps it.
        unsafe { word(pool).write_volatile(9) };
        assert_eq!(mapped_at(pool), Some(true));
        // A kernel write into a page the table shows: mapped first.
        before_kernel_write(pool + PAGE + 16, 8);
        assert_eq!(mapped_at(pool + PAGE), Some(true));
        assert_eq!(state(pool + PAGE), MEM_COMMIT);
        assert!(title_maps(&[(pool, 0), (pool + PAGE, 0)]));
        assert_eq!(state(pool), MEM_RESERVE);
        assert_eq!(mapped_at(pool), None);
        assert_eq!(copies(&[(heap as u64, 0, PAGE as u64)]), Some(true));
        // The physical page kept the write.
        assert!(title_maps(&[(pool, pages[0])]));
        assert_eq!(through_table(pool), Some(9));
        assert!(title_maps(&[(pool, 0)]));
        assert_eq!(XMemFreePhysicalPages(2, pages.as_ptr()), 1);
    }
}
