//! What the title's speech lip-sync and facial clips do, in the log
//! (`VICTORY_WATCH_VISEMES=1`; off by default): mouths stood still while
//! characters spoke, in cutscenes and conversations alike, with and without
//! `-Safe`, while bodies, blinks and brows moved and the speech was heard.
//! The face network on the card was ruled out (it computes what its controls
//! say, and none of its controls opens the mouth), so the mouth is driven on
//! the CPU. This says how far along that chain the title gets.
//!
//! What the title does (game_scarlett_master.exe 1.0.2.1, image offsets):
//!
//! - **Chunk lookup** (+0x4f13100, `chunk(id, type, &size)`): the data of
//!   one chunk of a wave in a loaded audio bank, by the chunk type's hash
//!   (`id` is the bank slot and the wave index, two 16-bit numbers; the
//!   type's low byte is the container's chunk type). 0 when the wave or the
//!   chunk is not there. The speech entity (+0x2017b0) asks for the viseme
//!   chunk (type 0x938c925c, chunk type 0x5c), the speech sound
//!   (+0x12d7cb0) for the peak-level chunk (0x8b946236, chunk type 0x36).
//! - **Viseme clip** (+0x2a9b9a0, `build(chunk, bank, wave)`): a clip
//!   resource ("Viseme animation data") made from the chunk, which must
//!   start with `RSC8` and the kind `A`; null when it does not, or when the
//!   resource cannot be laid out. Cached by (bank, wave).
//! - **Viseme start** (+0x202200, `start(ped, clip, blend, phase, flags)`):
//!   the clip is started on the ped's facial player at `phase` (0 to 1) of
//!   its length, which +0x50be200 computes from the speech's play time; the
//!   result says whether the facial player took it.
//! - **Play time** (+0x322140, slot +0x58 of the speech sound,
//!   `time(sound, &before, &position)`): the time still to wait before the
//!   wave starts and the wave's play position, in milliseconds; false
//!   (position -1) when it does not play. Visemes follow the position: one
//!   that stands still holds the mouth in one pose.
//! - **Facial clip setup** (+0xbb2c30, `setup(player, description)`): every
//!   facial clip a facial player starts, from speech (+0x202200) and from
//!   the title's other callers (cutscenes and ambient faces among them),
//!   told apart here by the caller's address. It refuses a description
//!   whose times or weights are out of range, and takes the clip's
//!   `FacialFilter` tag as the frame filter at +0x90.
//!
//! The patch: each function's first whole instructions (pushes and a `sub
//! rsp`, which use no addresses of their own) become a jump to a stub that
//! jumps to a function of ours of the same signature; ours calls the
//! title's function (those instructions, then a jump back behind them),
//! notes its arguments and result, and returns that result. Each function's
//! first bytes are compared first; another build is left alone and said so.
//! A line every five seconds sums it up; the first few of each kind are said
//! one by one.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub use crate::title_quality::Patched;

/// The viseme chunk's type hash.
pub const VISEME: u32 = 0x938c_925c;
/// The peak-level chunk's type hash.
pub const PEAK: u32 = 0x8b94_6236;
/// `RSC8`, the resource magic the viseme chunk must start with.
const RSC8: u32 = 0x3843_5352;

/// One function hooked.
pub struct Site {
    /// What it is, for the log.
    pub name: &'static str,
    /// Its offset in the image.
    pub at: usize,
    /// Its first bytes as compared; the first `moved` of them are whole
    /// instructions that use no address of their own.
    pub head: &'static [u8],
    pub moved: usize,
    /// Whether the stub hands ours the caller's address as the argument
    /// after the function's own (in `r8`: only for a function of two).
    pub caller: bool,
}

/// game_scarlett_master.exe 1.0.2.1.
pub const CHUNK: Site = Site {
    name: "audio bank chunk lookup",
    at: 0x4f1_3100,
    // push r14 ; push rsi ; push rdi ; push rbp | push rbx ; sub rsp, 40h ;
    // mov r14, rcx
    head: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x40, 0x49, 0x89, 0xce],
    moved: 5,
    caller: false,
};
pub const VISEME_CLIP: Site = Site {
    name: "viseme clip from a chunk",
    at: 0x2a9_b9a0,
    // push r15 ; push r14 ; push r13 | push r12 ; push rsi ; push rdi ; push
    // rbx ; sub rsp, 0c0h
    head: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xc0, 0x00, 0x00, 0x00],
    moved: 6,
    caller: false,
};
pub const VISEME_START: Site = Site {
    name: "viseme clip start",
    at: 0x20_2200,
    // push r14 ; push rsi ; push rdi ; push rbx | sub rsp, 0d8h
    head: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xd8, 0x00, 0x00, 0x00],
    moved: 5,
    caller: false,
};
pub const PLAY_TIME: Site = Site {
    name: "speech play time",
    at: 0x32_2140,
    // push r14 ; push rsi ; push rdi ; push rbp | push rbx ; sub rsp, 20h ;
    // mov eax, -1
    head: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x20, 0xb8, 0xff, 0xff, 0xff, 0xff],
    moved: 5,
    caller: false,
};
pub const FACIAL_SETUP: Site = Site {
    name: "facial clip setup",
    at: 0xbb_2c30,
    // push r15 ; push r14 ; push r12 | push rsi ; push rdi ; push rbp ; push
    // rbx ; sub rsp, 30h
    head: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x30],
    moved: 6,
    caller: true,
};

/// `rel32` from the end of an instruction at `end` to `to`.
fn rel(end: usize, to: usize) -> Option<[u8; 4]> {
    Some(i32::try_from(to as i64 - end as i64).ok()?.to_le_bytes())
}

/// Where the title's function goes on, in the stub's memory.
const TRAMPOLINE: usize = 32;

/// The stub at `stub` for `site` at `function`: `[mov r8, [rsp]] ; mov rax,
/// ours ; jmp rax`, and at [`TRAMPOLINE`] the moved instructions and a `jmp`
/// back behind them (what ours calls as the title's function).
fn stub(stub: usize, function: usize, site: &Site, ours: usize) -> Option<Vec<u8>> {
    let mut code = Vec::new();
    if site.caller {
        code.extend([0x4c, 0x8b, 0x04, 0x24]); // mov r8, [rsp]
    }
    code.extend([0x48, 0xb8]);
    code.extend((ours as u64).to_le_bytes());
    code.extend([0xff, 0xe0]);
    code.resize(TRAMPOLINE, 0xcc);
    code.extend(&site.head[..site.moved]);
    code.push(0xe9);
    let end = stub + code.len() + 4;
    code.extend(rel(end, function + site.moved)?);
    Some(code)
}

/// Hooks `site` in the image of `size` bytes at `base`: the function jumps
/// to `ours`, and `trampoline` is told where the title's function goes on.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet; `ours` is an
/// `extern "system"` function of the site's signature (with the caller's
/// address after its arguments when `site.caller`) that lives as long as
/// the image, does not unwind, and calls the title's function only through
/// `trampoline` once it is set.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize, site: &Site, ours: usize, trampoline: &AtomicUsize) -> Patched {
    use crate::constant_ring::{matches, write_code};
    if site.moved < 5 || site.moved > site.head.len() {
        return Patched::Failed("the site moves fewer than five bytes or more than it compares");
    }
    // SAFETY: as the caller says.
    match unsafe { matches(base, size, site.at, site.head) } {
        Err(why) => return Patched::Failed(why),
        Ok(false) => return Patched::Differs,
        Ok(true) => {}
    }
    let function = base + site.at;
    let Some(stub_at) = crate::console_insn::near(function) else {
        return Patched::Failed("no room for code near the title's");
    };
    let (Some(code), Some(to_stub)) = (stub(stub_at, function, site, ours), rel(function + 5, stub_at)) else {
        return Patched::Failed("out of reach");
    };
    let mut jump = vec![0xe9];
    jump.extend(to_stub);
    jump.resize(site.moved, 0x90);
    // SAFETY: our own fresh code memory, which nothing runs yet; then the
    // function's whole first instructions (compared above), which the
    // trampoline runs instead.
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), stub_at as *mut u8, code.len());
        trampoline.store(stub_at + TRAMPOLINE, Ordering::Release);
        if let Err(why) = write_code(function, &jump) {
            return Patched::Failed(why);
        }
    }
    Patched::Done
}

/// Whether it is asked for (`VICTORY_WATCH_VISEMES=1`).
pub fn asked() -> bool {
    std::env::var_os("VICTORY_WATCH_VISEMES").is_some_and(|v| v == "1")
}

// Where each title function goes on (its trampoline), once hooked.
static CHUNK_AT: AtomicUsize = AtomicUsize::new(0);
static VISEME_CLIP_AT: AtomicUsize = AtomicUsize::new(0);
static VISEME_START_AT: AtomicUsize = AtomicUsize::new(0);
static PLAY_TIME_AT: AtomicUsize = AtomicUsize::new(0);
static FACIAL_SETUP_AT: AtomicUsize = AtomicUsize::new(0);
/// The image's base, for callers' offsets.
static BASE: AtomicUsize = AtomicUsize::new(0);

type ChunkFn = extern "system" fn(*const u16, u32, *mut u32) -> usize;
type VisemeClipFn = extern "system" fn(*mut i32, i32, i32) -> usize;
type VisemeStartFn = extern "system" fn(usize, usize, f32, f32, u32) -> u32;
type PlayTimeFn = extern "system" fn(usize, *mut i32, *mut i32) -> u8;
type FacialSetupFn = extern "system" fn(usize, *const i32) -> u64;

/// The title's function behind `at` as an `F`.
///
/// # Safety
/// `at` holds a trampoline of a function of signature `F` (a function
/// pointer type), set before the hook was put in place.
unsafe fn original<F: Copy>(at: &AtomicUsize) -> F {
    let address = at.load(Ordering::Acquire);
    debug_assert_eq!(size_of::<F>(), size_of::<usize>());
    // SAFETY: as the caller says; the hook jumps here only once it is set.
    unsafe { std::mem::transmute_copy(&address) }
}

/// How many of each kind are said one by one.
const SAID: u32 = 12;

/// What was seen since the last summary, and in all.
#[derive(Default)]
struct Seen {
    /// [viseme, peak] chunks: [found, not there].
    chunks: [[u64; 2]; 2],
    /// Viseme clips: [built, refused].
    clips: [u64; 2],
    /// Viseme starts: [taken, refused]; the least and greatest phase.
    starts: [u64; 2],
    phases: Option<(f32, f32)>,
    /// Facial clip setups by caller (offset in the image): [taken, refused].
    setups: HashMap<usize, [u64; 2]>,
    /// Play time by speech sound: calls, calls whose position moved on from
    /// the call before, the first and last position.
    sounds: HashMap<usize, Sound>,
    /// Lines said one by one so far, by kind.
    said: [u32; 6],
    since: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Sound {
    calls: u64,
    moved: u64,
    first: i32,
    last: i32,
    before: i32,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// Runs `f` on what was seen, then says the summary if five seconds passed.
fn note(f: impl FnOnce(&mut Seen)) {
    let mut guard = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = guard.get_or_insert_with(Seen::default);
    f(seen);
    let now = Instant::now();
    let since = *seen.since.get_or_insert(now);
    if now.duration_since(since) >= Duration::from_secs(5) {
        summary(seen);
        let said = seen.said;
        *seen = Seen { said, since: Some(now), ..Seen::default() };
    }
}

/// Whether the next line of kind `k` is said one by one.
fn say(seen: &mut Seen, k: usize) -> bool {
    seen.said[k] += 1;
    seen.said[k] <= SAID
}

fn summary(seen: &Seen) {
    let mut setups: Vec<_> = seen.setups.iter().map(|(at, n)| format!("{at:#x}: {} taken {} refused", n[0], n[1])).collect();
    setups.sort();
    let moving = seen.sounds.values().filter(|s| s.moved > 0).count();
    let sounds: Vec<_> = seen
        .sounds
        .values()
        .take(6)
        .map(|s| format!("{} calls, {} moved on, {} to {} ms", s.calls, s.moved, s.first, s.last))
        .collect();
    tracing::info!(
        viseme_chunks_found = seen.chunks[0][0],
        viseme_chunks_missing = seen.chunks[0][1],
        peak_chunks_found = seen.chunks[1][0],
        peak_chunks_missing = seen.chunks[1][1],
        viseme_clips_built = seen.clips[0],
        viseme_clips_refused = seen.clips[1],
        viseme_starts_taken = seen.starts[0],
        viseme_starts_refused = seen.starts[1],
        start_phases = ?seen.phases,
        speech_sounds = seen.sounds.len(),
        speech_sounds_moving = moving,
        "visemes (VICTORY_WATCH_VISEMES), the last 5 s: facial clip setups by caller [{}]; play times [{}]",
        setups.join(", "),
        sounds.join("; ")
    );
}

/// Reads a `T` the title just used at `at`.
///
/// # Safety
/// `at` is null or readable for `T` (title memory the title reads itself
/// around this call).
unsafe fn peek<T: Copy>(at: *const T) -> Option<T> {
    // SAFETY: as the caller says.
    (!at.is_null()).then(|| unsafe { at.read_unaligned() })
}

extern "system" fn chunk(id: *const u16, kind: u32, size: *mut u32) -> usize {
    // SAFETY: hooked with this signature (`hook_all`).
    let found = unsafe { original::<ChunkFn>(&CHUNK_AT) }(id, kind, size);
    let which = match kind {
        VISEME => 0,
        PEAK => 1,
        _ => return found,
    };
    // SAFETY: the title's own arguments, which it reads in the call.
    let (bank, wave, bytes) = unsafe { (peek(id), peek(id.wrapping_add(1)), peek(size.cast_const())) };
    // SAFETY: what the call found: the title reads it right after.
    let head = unsafe { peek(found as *const [u8; 16]) };
    note(|seen| {
        seen.chunks[which][usize::from(found == 0)] += 1;
        if say(seen, which) {
            tracing::info!(
                kind = if which == 0 { "viseme" } else { "peak" },
                bank = bank.map(|b| b as i16),
                wave = wave.map(|w| w as i16),
                found = format_args!("{found:#x}"),
                bytes,
                head = ?head.map(|h| h.iter().map(|b| format!("{b:02x}")).collect::<String>()),
                "visemes (VICTORY_WATCH_VISEMES): a speech wave's chunk asked for"
            );
        }
    });
    found
}

extern "system" fn viseme_clip(data: *mut i32, bank: i32, wave: i32) -> usize {
    // Before the call: it clears two words of the header.
    // SAFETY: the chunk the title found; it reads its header in the call.
    let head = unsafe { peek(data.cast::<[u32; 4]>().cast_const()) };
    // SAFETY: hooked with this signature.
    let clip = unsafe { original::<VisemeClipFn>(&VISEME_CLIP_AT) }(data, bank, wave);
    note(|seen| {
        seen.clips[usize::from(clip == 0)] += 1;
        if say(seen, 2) {
            tracing::info!(
                bank,
                wave = format_args!("{wave:#x}"),
                clip = format_args!("{clip:#x}"),
                rsc8 = head.is_some_and(|h| h[0] == RSC8),
                kind = ?head.map(|h| (h[1] & 0xff) as u8 as char),
                head = ?head.map(|h| h.map(|w| format!("{w:08x}"))),
                "visemes (VICTORY_WATCH_VISEMES): a viseme clip made from the chunk (0: refused)"
            );
        }
    });
    clip
}

extern "system" fn viseme_start(ped: usize, clip: usize, blend: f32, phase: f32, flags: u32) -> u32 {
    // SAFETY: hooked with this signature.
    let taken = unsafe { original::<VisemeStartFn>(&VISEME_START_AT) }(ped, clip, blend, phase, flags);
    note(|seen| {
        seen.starts[usize::from(taken == 0)] += 1;
        seen.phases = Some(seen.phases.map_or((phase, phase), |(lo, hi)| (lo.min(phase), hi.max(phase))));
        if say(seen, 3) {
            tracing::info!(
                ped = format_args!("{ped:#x}"),
                clip = format_args!("{clip:#x}"),
                blend,
                phase,
                flags,
                taken,
                "visemes (VICTORY_WATCH_VISEMES): a viseme clip started on a ped's facial player (taken 0: refused)"
            );
        }
    });
    taken
}

extern "system" fn play_time(sound: usize, before: *mut i32, position: *mut i32) -> u8 {
    // SAFETY: hooked with this signature.
    let plays = unsafe { original::<PlayTimeFn>(&PLAY_TIME_AT) }(sound, before, position);
    // SAFETY: the out parameters the call wrote.
    let (wait, at) = unsafe { (peek(before.cast_const()).unwrap_or(-1), peek(position.cast_const()).unwrap_or(-1)) };
    note(|seen| {
        let first = !seen.sounds.contains_key(&sound);
        if seen.sounds.len() >= 64 && first {
            return;
        }
        let s = seen.sounds.entry(sound).or_insert(Sound { calls: 0, moved: 0, first: at, last: at, before: at });
        s.calls += 1;
        s.moved += u64::from(at > s.before);
        s.before = at;
        s.last = at;
        if first && say(seen, 4) {
            tracing::info!(
                sound = format_args!("{sound:#x}"),
                plays,
                wait_ms = wait,
                position_ms = at,
                "visemes (VICTORY_WATCH_VISEMES): a speech sound's play time first asked for (the summary says whether it moves on)"
            );
        }
    });
    plays
}

extern "system" fn facial_setup(player: usize, description: *const i32, caller: usize) -> u64 {
    // SAFETY: the description the title passes; it reads these words.
    let (names, flags, clip) = unsafe {
        (peek(description.cast::<[i32; 2]>()), peek(description.wrapping_add(4)), peek(description.wrapping_add(2).cast::<usize>()))
    };
    // SAFETY: hooked with this signature (the caller's address is ours).
    let taken = unsafe { original::<FacialSetupFn>(&FACIAL_SETUP_AT) }(player, description);
    // SAFETY: the player the call set up: its clip at +0x48, its filter at +0x90.
    let (now, filter) = unsafe { (peek((player + 0x48) as *const usize), peek((player + 0x90) as *const usize)) };
    let from = caller.wrapping_sub(BASE.load(Ordering::Relaxed));
    note(|seen| {
        seen.setups.entry(from).or_default()[usize::from(taken == 0)] += 1;
        if say(seen, 5) {
            tracing::info!(
                caller = format_args!("title+{from:#x}"),
                player = format_args!("{player:#x}"),
                names = ?names.map(|n| n.map(|h| format!("{h:08x}"))),
                flags = ?flags.map(|f| format!("{f:#x}")),
                clip = ?clip.map(|c| format!("{c:#x}")),
                taken,
                clip_now = ?now.map(|c| format!("{c:#x}")),
                filter = ?filter.map(|f| format!("{f:#x}")),
                "visemes (VICTORY_WATCH_VISEMES): a facial clip set up on a facial player (taken 0: refused)"
            );
        }
    });
    taken
}

/// Hooks every site if asked, saying what was done.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it has
/// run yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    if !asked() {
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    let sites: [(&Site, usize, &AtomicUsize); 5] = [
        (&CHUNK, chunk as ChunkFn as usize, &CHUNK_AT),
        (&VISEME_CLIP, viseme_clip as VisemeClipFn as usize, &VISEME_CLIP_AT),
        (&VISEME_START, viseme_start as VisemeStartFn as usize, &VISEME_START_AT),
        (&PLAY_TIME, play_time as PlayTimeFn as usize, &PLAY_TIME_AT),
        (
            &FACIAL_SETUP,
            facial_setup as extern "system" fn(usize, *const i32, usize) -> u64 as usize,
            &FACIAL_SETUP_AT,
        ),
    ];
    for (site, ours, trampoline) in sites {
        // SAFETY: as the caller says; each of ours has its site's signature
        // and calls through its own trampoline.
        let done = unsafe { apply(base, size, site, ours, trampoline) };
        let at = format_args!("{:#x}", site.at);
        match done {
            Patched::Done => tracing::info!(site = site.name, %at, "visemes (VICTORY_WATCH_VISEMES): hooked"),
            Patched::Differs => {
                tracing::warn!(site = site.name, %at, "visemes (VICTORY_WATCH_VISEMES): not hooked, the title's bytes there are not the ones expected (another build?)")
            }
            Patched::Failed(why) => tracing::warn!(site = site.name, %at, why, "visemes (VICTORY_WATCH_VISEMES): not hooked"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_move_whole_instructions_they_compare() {
        for site in [&CHUNK, &VISEME_CLIP, &VISEME_START, &PLAY_TIME, &FACIAL_SETUP] {
            assert!(site.moved >= 5 && site.moved <= site.head.len(), "{}", site.name);
        }
        // Five pushes of which one has a REX prefix: two bytes, then three.
        assert_eq!(&CHUNK.head[..CHUNK.moved], &[0x41, 0x56, 0x56, 0x57, 0x55]);
        // Three pushes with REX prefixes: six bytes, the third whole.
        assert_eq!(&FACIAL_SETUP.head[..FACIAL_SETUP.moved], &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54]);
    }

    #[test]
    fn the_stub_jumps_to_ours_and_the_trampoline_back() {
        let code = stub(0x1000, 0x5000, &FACIAL_SETUP, 0x1122_3344_5566_7788).unwrap();
        assert_eq!(&code[..6], &[0x4c, 0x8b, 0x04, 0x24, 0x48, 0xb8]);
        assert_eq!(u64::from_le_bytes(code[6..14].try_into().unwrap()), 0x1122_3344_5566_7788);
        assert_eq!(&code[14..16], &[0xff, 0xe0]);
        let t = TRAMPOLINE;
        assert_eq!(&code[t..t + 6], &FACIAL_SETUP.head[..6]);
        assert_eq!(code[t + 6], 0xe9);
        let end = 0x1000 + code.len();
        assert_eq!(end as i64 + i64::from(i32::from_le_bytes(code[t + 7..t + 11].try_into().unwrap())), 0x5006);
        let plain = stub(0x1000, 0x5000, &CHUNK, 7).unwrap();
        assert_eq!(&plain[..2], &[0x48, 0xb8]);
    }

    #[cfg(windows)]
    #[test]
    fn a_hooked_function_runs_ours_around_the_title_s() {
        use std::sync::atomic::AtomicU64;
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        // A fake of the facial setup's head: its pushes and `sub rsp, 30h`,
        // then `lea rax, [rcx+rdx]`, the epilogue and `ret`.
        let mut function = FACIAL_SETUP.head.to_vec();
        function.extend([0x48, 0x8d, 0x04, 0x11, 0x48, 0x83, 0xc4, 0x30]);
        function.extend([0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5e, 0x41, 0x5f, 0xc3]);
        static AT: AtomicUsize = AtomicUsize::new(0);
        static CALLER: AtomicU64 = AtomicU64::new(0);
        extern "system" fn ours(a: usize, b: *const i32, caller: usize) -> u64 {
            CALLER.store(caller as u64, Ordering::SeqCst);
            // SAFETY: set by `apply` to the fake's trampoline.
            let title = unsafe { original::<FacialSetupFn>(&AT) };
            title(a, b) * 10
        }
        // SAFETY: fresh memory of our own, written and run inside it.
        unsafe {
            let image = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!image.is_null());
            let at = 0x100;
            std::ptr::copy_nonoverlapping(function.as_ptr(), image.add(at), function.len());
            let run: extern "system" fn(usize, usize) -> u64 = std::mem::transmute(image.add(at));
            assert_eq!(run(3, 4), 7);
            let site = Site { at, ..FACIAL_SETUP };
            assert_eq!(apply(image as usize, 0x10000, &site, ours as *const () as usize, &AT), Patched::Done);
            assert_eq!(run(5, 0x40), 0x45 * 10, "ours ran around the function, with its arguments");
            assert_ne!(CALLER.load(Ordering::SeqCst), 0, "the caller's address was handed on");
            assert_eq!(apply(image as usize, 0x10000, &site, ours as *const () as usize, &AT), Patched::Differs);
            VirtualFree(image.cast(), 0, MEM_RELEASE);
        }
    }
}
