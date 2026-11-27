//! The title's live quality levels as its settings object holds them
//! (`VICTORY_TITLE_SETTINGS_PROBE`, on unless `0`): a line when they are
//! first there and whenever one changes, from a look every 5 s. Reads only;
//! nothing of the title is changed.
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
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let Some(now) = collection(base).and_then(levels) else { continue };
        // The overlay's menu shows them as they are now.
        let rows = KNOBS.iter().zip(&now).map(|(k, v)| (k.name.to_owned(), v.to_string())).collect();
        victory_gpu::overlay::feed::publish("Title quality levels (VICTORY_TITLE_QUALITY can set them)", rows);
        // Before the settings are loaded the object is all zeros but for
        // what the constructor set: wait for the first apply's values to
        // hold still over two looks.
        if last.as_ref() != Some(&now) {
            if last.is_some() || now.iter().any(|&v| v != 0) {
                tracing::info!(levels = %describe(&now), "title settings: the live quality levels (VICTORY_TITLE_QUALITY can set them)");
            }
            last = Some(now);
        }
    }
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
}
