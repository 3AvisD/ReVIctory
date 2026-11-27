//! The title's live quality levels as its settings object holds them
//! (`VICTORY_TITLE_SETTINGS_PROBE`, on unless `0`): a line when they are
//! first there and whenever one changes, from a look every second, which
//! the overlay's menu also shows (`victory_gpu::overlay::feed`).
//!
//! With `VICTORY_TITLE_SETTINGS_EDIT` (on unless `0`) the menu can change them: the
//! title's settings update calls [`update_hook`] first
//! (`victory_loader::settings_hook`), which hands a copy of the current
//! settings with the levels chosen to the title's own request function, on
//! the title's thread; the update right after applies it as the title's
//! menu would. Otherwise this reads only.
//!
//! The enum members of the title's settings (`directionalShadowQuality`,
//! `volumetricsQuality`, ...) are not in `settings.xml`, so the log is the
//! only place that says which levels the console build runs at, and so
//! which values of `VICTORY_TITLE_QUALITY` (`victory_loader::title_quality`)
//! are lower. The object is found as the title's `GetCurrentSettings`
//! (+0x504c1c0) finds it: the manager at `[[+0xaad3ce0] + 8]`, whose virtual
//! function +0x48 (+0x5073a10) gives +0x848, and the collection at +0x450 of
//! that. The getter's bytes are compared first; another build of the title,
//! and the probe stays off and says so.

use std::time::Duration;

use victory_gpu::overlay::feed::TitleKnob;
use victory_loader::settings_hook;
use victory_loader::title_quality::{KNOBS, TITLE};

/// The manager's global and the virtual function the getter expects.
const MANAGER: usize = 0xaad_3ce0;
const SETTINGS_OF: usize = 0x507_3a10;
/// `lea rax, [rcx + 848h]`: what that function does.
const SETTINGS_OF_BYTES: [u8; 7] = [0x48, 0x8d, 0x81, 0x48, 0x08, 0x00, 0x00];
const COLLECTION: usize = 0x848 + 0x450;

/// `n` bytes at `address` of our own process, if they can be read.
fn peek(address: usize, n: usize) -> Option<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if n > 8 || address == 0 {
        return None;
    }
    let mut value = [0u8; 8];
    // SAFETY: the kernel copies at most eight bytes into `value`, and fails
    // where there is nothing to read.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, value.as_mut_ptr().cast(), n, std::ptr::null_mut())
    };
    (ok != 0).then(|| u64::from_le_bytes(value))
}

fn same_bytes(at: usize, bytes: &[u8]) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| peek(at + i, 1) == Some(u64::from(b)))
}

/// The live collection, if the title has made its manager.
fn collection(base: usize) -> Option<usize> {
    let manager_holder = peek(base + MANAGER, 8)? as usize;
    let manager = peek(manager_holder + 8, 8)? as usize;
    let vtable = peek(manager, 8)? as usize;
    let settings_of = peek(vtable + 0x48, 8)? as usize;
    (settings_of == base + SETTINGS_OF).then_some(manager + COLLECTION)
}

/// The levels, in the order of [`KNOBS`].
fn levels(collection: usize) -> Option<Vec<u32>> {
    KNOBS.iter().map(|k| peek(collection + k.offset, 4).map(|v| v as u32)).collect()
}

/// `name=value` for each level.
fn describe(levels: &[u32]) -> String {
    KNOBS.iter().zip(levels).map(|(k, v)| format!("{}={v}", k.name)).collect::<Vec<_>>().join(", ")
}

/// Starts the probe for the image at `base`, unless switched off.
pub(crate) fn start(base: usize) {
    if base == 0 || std::env::var_os("VICTORY_TITLE_SETTINGS_PROBE").is_some_and(|v| v == "0") {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("victory-title-settings".into()).spawn(move || run(base));
    });
}

fn run(base: usize) {
    if !same_bytes(base + TITLE.getter_at, TITLE.getter_head) || !same_bytes(base + SETTINGS_OF, &SETTINGS_OF_BYTES) {
        tracing::info!("title settings probe off: the title's getter is not the one expected (another build?)");
        return;
    }
    let mut last: Option<Vec<u32>> = None;
    let mut start: Option<Vec<u32>> = None;
    loop {
        // Once a second, for the overlay's menu.
        std::thread::sleep(Duration::from_secs(1));
        let Some(now) = collection(base).and_then(levels) else { continue };
        // Before the settings are loaded the object is all zeros but for
        // what the constructor set: the first values that are not all zero
        // and hold still over two looks are the run's start.
        if start.is_none() && last.as_ref() == Some(&now) && now.iter().any(|&v| v != 0) {
            start = Some(now.clone());
        }
        let at_start = start.as_deref().unwrap_or(&now);
        let knobs = KNOBS
            .iter()
            .zip(now.iter().zip(at_start))
            .map(|(k, (&value, &start))| TitleKnob { name: k.name, value, start, max: k.max })
            .collect();
        victory_gpu::overlay::feed::publish_title_settings(knobs, editable());
        if last.as_ref() != Some(&now) {
            if last.is_some() || now.iter().any(|&v| v != 0) {
                tracing::info!(levels = %describe(&now), "title settings: the live quality levels (VICTORY_TITLE_QUALITY can set them)");
            }
            last = Some(now);
        }
    }
}

/// Whether the overlay's menu can change the levels, or why not.
fn editable() -> Result<(), String> {
    match settings_hook::hooked() {
        Some(Ok(())) => Ok(()),
        Some(Err(why)) => Err(format!("Read-only: {why}.")),
        None => Err("Read-only: VICTORY_TITLE_SETTINGS_EDIT=0 at launch. Start the game without it to change these here (the game applies them itself).".to_owned()),
    }
}

/// The title's settings update calls this first, on the title's thread,
/// once a frame (`victory_loader::settings_hook`, with
/// `VICTORY_TITLE_SETTINGS_EDIT`, on unless `0`): when the overlay's menu has asked for
/// levels, a copy of the current settings with them goes to the title's
/// own request function, which the update right after applies (and its
/// listeners remake what depends on them).
pub extern "system" fn update_hook(manager: *mut u8) {
    if !victory_gpu::overlay::feed::title_settings_pending() {
        return;
    }
    // (A panic must not unwind into the title's code.)
    let Some(changes) = victory_gpu::overlay::feed::take_title_settings_request() else {
        return;
    };
    let done = std::panic::catch_unwind(|| {
        let base = crate::runtime::main_image().ok_or("no title image")?;
        request(base, manager, &changes)
    })
    .unwrap_or_else(|_| Err("a panic in our code".to_owned()));
    let what = match done {
        Ok(what) => what,
        Err(why) => {
            tracing::warn!(why, "title settings: the menu's levels not asked of the title");
            format!("Not applied: {why}.")
        }
    };
    victory_gpu::overlay::feed::title_settings_done(what);
}

/// The settings wrapper as the title's request takes it.
#[repr(C, align(16))]
struct Wrapper([u8; settings_hook::WRAPPER_LEN.next_multiple_of(16)]);

/// Asks the title of the image at `base` for `changes` through the request
/// of `manager`, on the thread of its settings update.
fn request(base: usize, manager: *mut u8, changes: &[(&'static str, u32)]) -> Result<String, String> {
    // The manager is the one the request belongs to: its vtable's slot holds
    // the request's thunk (compared at load with the request itself).
    let vtable = peek(manager as usize, 8).ok_or("the manager cannot be read")? as usize;
    if vtable != base + settings_hook::VTABLE_AT
        || peek(vtable + settings_hook::REQUEST_SLOT, 8) != Some((base + settings_hook::TITLE.thunk_at) as u64)
    {
        return Err("the settings manager is not the one expected".to_owned());
    }
    let mut wrapper = Box::new(Wrapper([0; settings_hook::WRAPPER_LEN.next_multiple_of(16)]));
    let mut said = Vec::new();
    // SAFETY: the title's current settings wrapper, on the title's thread
    // inside its own settings update (nothing changes it meanwhile); our
    // copy is as long; each level is a 4-byte member inside it.
    unsafe {
        std::ptr::copy_nonoverlapping(manager.add(settings_hook::CURRENT), wrapper.0.as_mut_ptr(), settings_hook::WRAPPER_LEN);
        for (name, value) in changes {
            let Some(knob) = KNOBS.iter().find(|k| k.name == *name) else { continue };
            if *value > knob.max {
                continue;
            }
            let at = settings_hook::COLLECTION + knob.offset;
            let was = wrapper.0.as_ptr().add(at).cast::<u32>().read();
            wrapper.0.as_mut_ptr().add(at).cast::<u32>().write(*value);
            said.push(format!("{name} {was} -> {value}"));
        }
    }
    if said.is_empty() {
        return Ok("Nothing to apply.".to_owned());
    }
    type Request = unsafe extern "system" fn(*mut u8, *const u8) -> u8;
    // SAFETY: the title's request function (its bytes compared at load), as
    // its vtable calls it: the manager and a settings wrapper, on the thread
    // that updates the settings. It copies what it needs (by value).
    let changed = unsafe {
        let request: Request = std::mem::transmute::<usize, Request>(base + settings_hook::TITLE.request_at);
        request(manager, wrapper.0.as_ptr()) & 1 != 0
    };
    let what = said.join(", ");
    tracing::info!(levels = %what, took = changed, "menu: the title's quality levels asked of its settings request (applied by its update now)");
    Ok(if changed { format!("Applied: {what}.") } else { format!("The game saw no change: {what}.") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_described_by_name() {
        let levels: Vec<u32> = (0..KNOBS.len() as u32).collect();
        let line = describe(&levels);
        assert!(line.starts_with("ambientLightingQuality=0, directionalShadowQuality=1"));
        assert_eq!(line.matches('=').count(), KNOBS.len());
    }

    /// The request goes to the title's function with the manager and a copy
    /// of the current settings holding the levels asked for, the current
    /// ones untouched; a manager of another vtable is refused. On a fake
    /// image: a "request" at the request's place that keeps what it got.
    #[test]
    fn the_request_gets_a_changed_copy() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let shadow = KNOBS.iter().find(|k| k.name == "directionalShadowQuality").unwrap().offset;
        let tiles = KNOBS.iter().find(|k| k.name == "localShadowQuality").unwrap().offset;
        let at = |o: usize| (settings_hook::COLLECTION + o) as u32;
        // mov eax, [rdx+shadow] ; mov [rcx+10h], eax ; mov eax, [rdx+tiles] ;
        // mov [rcx+14h], eax ; mov [rcx+18h], rdx ; mov al, 1 ; ret
        let mut code = vec![0x8b, 0x82];
        code.extend(at(shadow).to_le_bytes());
        code.extend([0x89, 0x41, 0x10, 0x8b, 0x82]);
        code.extend(at(tiles).to_le_bytes());
        code.extend([0x89, 0x41, 0x14, 0x48, 0x89, 0x51, 0x18, 0xb0, 0x01, 0xc3]);
        // SAFETY: memory of our own: reserved, the pages used committed,
        // written and run inside it.
        unsafe {
            let size = settings_hook::VTABLE_AT + 0x1000;
            let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_READWRITE) as usize;
            assert_ne!(base, 0);
            let request_page = (base + settings_hook::TITLE.request_at) & !0xfff;
            assert_ne!(VirtualAlloc(request_page as *const _, 0x2000, MEM_COMMIT, PAGE_EXECUTE_READWRITE), std::ptr::null_mut());
            let vtable = base + settings_hook::VTABLE_AT;
            assert_ne!(VirtualAlloc(vtable as *const _, 0x1000, MEM_COMMIT, PAGE_READWRITE), std::ptr::null_mut());
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + settings_hook::TITLE.request_at) as *mut u8, code.len());
            ((vtable + settings_hook::REQUEST_SLOT) as *mut usize).write(base + settings_hook::TITLE.thunk_at);
            let mut manager = vec![0u8; 0x3000];
            let m = manager.as_mut_ptr();
            (m as *mut usize).write(vtable);
            let current = m.add(settings_hook::CURRENT + settings_hook::COLLECTION);
            current.add(shadow).cast::<u32>().write(0);
            current.add(tiles).cast::<u32>().write(2);
            let said = request(base, m, &[("directionalShadowQuality", 3), ("noSuchLevel", 1), ("localShadowQuality", 9)]).unwrap();
            assert_eq!(said, "Applied: directionalShadowQuality 0 -> 3.");
            // The copy had the new level and the old one where the value was
            // refused; the current settings are as they were.
            assert_eq!(m.add(0x10).cast::<u32>().read(), 3);
            assert_eq!(m.add(0x14).cast::<u32>().read(), 2);
            assert_ne!(m.add(0x18).cast::<usize>().read(), m as usize + settings_hook::CURRENT);
            assert_eq!(m.add(0x18).cast::<usize>().read() % 16, 0);
            assert_eq!(current.add(shadow).cast::<u32>().read(), 0);
            // Another object: refused, nothing called.
            m.add(0x10).cast::<u32>().write(0);
            (m as *mut usize).write(vtable + 8);
            assert!(request(base, m, &[("directionalShadowQuality", 3)]).is_err());
            assert_eq!(m.add(0x10).cast::<u32>().read(), 0);
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }
}
