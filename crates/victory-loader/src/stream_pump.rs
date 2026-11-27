//! The title's texture level streaming retires what is done before it issues
//! more (`VICTORY_TITLE_PUMP_RETIRE=1`; off without it).
//!
//! What the title does (game_scarlett_master.exe 1.0.2.1, image offsets): at
//! the end of each frame the render thread runs the texture level pump
//! (+0x4fd22d0, from +0x11fd60). It goes through the waiting job lists in
//! order (+0x9c3d808), and before it issues one it asks of each of the
//! list's textures whether pages it covers are being written by a batch not
//! yet seen done (+0x4fd26e0: the busy marks of +0x71bfab0, set when a batch
//! is submitted, +0xe88f0, cleared only when a poll finds it done, +0xe8960
//! / +0x4f65820); the first list that touches such a page stops the issuing
//! for the frame. Only after that loop does it retire (+0x121f20: polls the
//! batch ring, retires the lists whose batch is done, which also makes their
//! raised levels visible).
//!
//! A list issued at the end of frame N is submitted microseconds before that
//! retire, so its batch is never done by then; under the console's hardware
//! decompression it is nearly done, under ours (the batch's reads on our
//! workers, a few milliseconds) it is not either. At the end of frame N + 1
//! the next list, if it touches the same pages (successive levels of a
//! texture, small textures that share a 64 KiB page), finds them still busy
//! — the batch is done but nobody has looked — and waits for frame N + 2:
//! two frames a list, at 10 to 30 frames a second here, instead of one.
//!
//! The patch: the pump's first read of the waiting lists (`mov rax,
//! [waiting]` at +0x4fd22fa, right after it takes its lock) becomes a call
//! of code of ours that runs that same retire (+0x121f20, which the pump
//! runs under the same lock further on; it takes the ring's lock only if
//! free and does nothing otherwise) and then does the read. Volatile
//! registers are dead there (a call just returned). The retire at the end of
//! the pump stays.
//!
//! The site's bytes and the retire's first bytes are compared before
//! anything is written; another build of the title is left alone and said
//! so.

/// Where the pieces are: the window compared around the site, the site's
/// offset in it (a 7-byte `mov rax, [rip + d]` of the waiting lists), the
/// retire and its first bytes, the waiting lists' global.
pub struct Layout {
    pub window_at: usize,
    pub window: &'static [u8],
    pub site: usize,
    pub retire_at: usize,
    pub retire_head: &'static [u8],
    pub waiting: usize,
}

/// game_scarlett_master.exe 1.0.2.1.
pub const TITLE: Layout = Layout {
    // lea rcx, [lock] ; mov r14, 1ffffffffffffff8h ; call +0x4b40 (lock) ;
    // mov rax, [waiting] ; test rax, rax ; jz.
    window_at: 0x4fd_22e4,
    window: &[
        0x48, 0x8d, 0x0d, 0x55, 0xbd, 0xc6, 0x04, 0x49, 0xbe, 0xf8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x1f, 0xe8, 0x46, 0x28,
        0x03, 0xfb, 0x48, 0x8b, 0x05, 0x07, 0xb5, 0xc6, 0x04, 0x48, 0x85, 0xc0, 0x0f, 0x84, 0x00, 0x01, 0x00, 0x00,
    ],
    site: 0x16,
    // push r15 .. rbx ; sub rsp, 38h ; cmp qword [issued], 0 ; jz.
    retire_at: 0x12_1f20,
    retire_head: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38, 0x48, 0x83, 0x3d, 0xe0,
        0xb8, 0xb1, 0x09, 0x00,
    ],
    waiting: 0x9c3_d808,
};

/// The bytes the site has: `mov rax, [rip + d]`, `d` to `waiting`.
fn site_reads_waiting(layout: &Layout) -> bool {
    let s = &layout.window[layout.site..];
    if s.len() < 7 || s[..3] != [0x48, 0x8b, 0x05] {
        return false;
    }
    let d = i32::from_le_bytes([s[3], s[4], s[5], s[6]]);
    (layout.window_at + layout.site + 7) as i64 + i64::from(d) == layout.waiting as i64
}

/// `rel32` from the end of an instruction at `end` to `to`.
fn rel(end: usize, to: usize) -> Option<[u8; 4]> {
    Some(i32::try_from(to as i64 - end as i64).ok()?.to_le_bytes())
}

/// Our code at `stub`: `sub rsp, 28h ; call retire ; add rsp, 28h ; mov rax,
/// [waiting] ; ret` (the stack as the call found it: aligned after the
/// `sub`, with the callee's shadow space).
fn stub_code(stub: usize, retire: usize, waiting: usize) -> Option<Vec<u8>> {
    let mut code = vec![0x48, 0x83, 0xec, 0x28, 0xe8];
    code.extend(rel(stub + 9, retire)?);
    code.extend([0x48, 0x83, 0xc4, 0x28, 0x48, 0x8b, 0x05]);
    code.extend(rel(stub + 20, waiting)?);
    code.push(0xc3);
    Some(code)
}

/// What became of the patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    Done,
    /// The bytes are not the ones expected: left alone.
    Differs,
    Failed(&'static str),
}

/// Applies the patch to the image of `size` bytes at `base`.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize, layout: &Layout) -> Patched {
    use crate::constant_ring::{matches, write_code};
    if !site_reads_waiting(layout) {
        return Patched::Failed("the layout's site is not a read of the waiting lists");
    }
    // SAFETY: as the caller says.
    match unsafe { (matches(base, size, layout.window_at, layout.window), matches(base, size, layout.retire_at, layout.retire_head)) } {
        (Err(why), _) | (_, Err(why)) => return Patched::Failed(why),
        (Ok(true), Ok(true)) => {}
        _ => return Patched::Differs,
    }
    let at = base + layout.window_at + layout.site;
    let Some(stub) = crate::console_insn::near(at) else {
        return Patched::Failed("no room for code near the title's");
    };
    let Some(code) = stub_code(stub, base + layout.retire_at, base + layout.waiting) else {
        return Patched::Failed("out of reach");
    };
    let Some(to_stub) = rel(at + 5, stub) else {
        return Patched::Failed("out of reach");
    };
    let mut call = vec![0xe8];
    call.extend(to_stub);
    call.extend([0x66, 0x90]); // a 2-byte nop: the 7 bytes of the read
    // SAFETY: our own fresh code memory, which nothing runs yet; then the
    // site's 7 bytes (one whole instruction, compared above).
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, code.len());
        if let Err(why) = write_code(at, &call) {
            return Patched::Failed(why);
        }
    }
    Patched::Done
}

/// Reads the switch and applies the patch if asked, saying what was done.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    if !std::env::var_os("VICTORY_TITLE_PUMP_RETIRE").is_some_and(|v| v != "0") {
        return;
    }
    // SAFETY: as the caller says.
    let done = unsafe { apply(base, size, &TITLE) };
    let site = format_args!("{:#x}", TITLE.window_at + TITLE.site);
    match done {
        Patched::Done => {
            println!("texture streaming: the title's level pump retires finished batches before it issues more");
            tracing::info!(%site, "texture streaming: the title's level pump at title+site patched to retire what is done first (VICTORY_TITLE_PUMP_RETIRE)");
        }
        Patched::Differs => {
            println!("texture streaming: level pump not patched (another build of the title?)");
            tracing::warn!(%site, "texture streaming: level pump not patched, the title's bytes there are not the ones expected (another build?)");
        }
        Patched::Failed(why) => tracing::warn!(%site, why, "texture streaming: level pump not patched"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_layout_is_consistent() {
        assert!(site_reads_waiting(&TITLE));
        // The call before the site is the pump's lock (+0x4b40).
        let w = TITLE.window;
        let d = i32::from_le_bytes([w[0x12], w[0x13], w[0x14], w[0x15]]);
        assert_eq!(w[0x11], 0xe8);
        assert_eq!((TITLE.window_at + 0x16) as i64 + i64::from(d), 0x4b40);
        // The retire's first test is of the issued lists (+0x9c3d818).
        let h = TITLE.retire_head;
        let d = i32::from_le_bytes([h[19], h[20], h[21], h[22]]);
        assert_eq!((TITLE.retire_at + 24) as i64 + i64::from(d), 0x9c3_d818);
    }

    #[test]
    fn the_stub_calls_then_reads() {
        let code = stub_code(0x1000, 0x2000, 0x3000).unwrap();
        assert_eq!(code.len(), 21);
        assert_eq!(&code[..5], &[0x48, 0x83, 0xec, 0x28, 0xe8]);
        assert_eq!(0x1000 + 9 + i64::from(i32::from_le_bytes(code[5..9].try_into().unwrap())), 0x2000);
        assert_eq!(0x1000 + 20 + i64::from(i32::from_le_bytes(code[16..20].try_into().unwrap())), 0x3000);
        assert_eq!(code[20], 0xc3);
        assert!(stub_code(0, 1 << 40, 0).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn the_patched_read_retires_first() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        // A fake image: at 0x100 `mov rax, [0x800] ; ret`; at 0x200 the
        // retire, `inc dword [0x900] ; ret`.
        static READ: [u8; 8] = [0x48, 0x8b, 0x05, 0xf9, 0x06, 0x00, 0x00, 0xc3];
        static RETIRE: [u8; 7] = [0xff, 0x05, 0xfa, 0x06, 0x00, 0x00, 0xc3];
        let layout = Layout { window_at: 0x100, window: &READ, site: 0, retire_at: 0x200, retire_head: &RETIRE, waiting: 0x800 };
        assert!(site_reads_waiting(&layout));
        // SAFETY: fresh memory of our own, written and run inside it.
        unsafe {
            let image = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!image.is_null());
            std::ptr::copy_nonoverlapping(READ.as_ptr(), image.add(0x100), READ.len());
            std::ptr::copy_nonoverlapping(RETIRE.as_ptr(), image.add(0x200), RETIRE.len());
            image.add(0x800).cast::<u64>().write(0x1234);
            let read: extern "system" fn() -> u64 = std::mem::transmute(image.add(0x100));
            assert_eq!(read(), 0x1234);
            assert_eq!(image.add(0x900).cast::<u32>().read(), 0);
            assert_eq!(apply(image as usize, 0x10000, &layout), Patched::Done);
            assert_eq!(read(), 0x1234);
            assert_eq!(read(), 0x1234);
            assert_eq!(image.add(0x900).cast::<u32>().read(), 2, "the retire ran before each read");
            // Bytes no longer the expected ones: left alone.
            assert_eq!(apply(image as usize, 0x10000, &layout), Patched::Differs);
            VirtualFree(image.cast(), 0, MEM_RELEASE);
        }
    }
}
