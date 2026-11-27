# Title menus, developer flags and command-line arguments (game_scarlett_master.exe 1.0.2.1)

Question: does the title have menus that can be unlocked: a graphics settings page that the
console build hides, or developer/debug menus (RAG widget banks, cheat or dev menus, a graphics
debug page), and can settings be changed while the game runs? Offsets are image offsets (base
0x140000000); Ghidra bookmarks for the main places are in category `menus`. Static analysis only
(the game was not run for this). Companion to `docs/title-patch-candidates.md` (second pass, C:
the settings object and its hidden enums).

## Short answer

- **No developer menus are left in the build.** RAGE's widget/bank system (`bkBank`, `bkWidget`,
  RAG), debug-menu text and console commands are compiled out: none of their strings exist, and
  the argument parser has only six named parameters left (below). Nothing to unlock.
- **A hidden PC-style graphics page cannot be shown from the executable alone.** The menus are
  data: Flash-style movies and UI metadata (`platform:/data/ui/loose/uiConditionStore.zmt`, label
  hashes) inside the RPF9 archives, which are compressed/encrypted (nothing readable in
  `common.rpf`). The executable only knows the settings menu by hashes. It does have a
  **"Graphics" settings category** next to Display, Audio, Camera, Controls, Inputs, UI,
  Gameplay, General and Account, but whether the console menu fills it, or with what, is in the
  data. The console's `settings.xml` already holds PC-only fields (`adapterIndex`,
  `outputIndex`, `tripleBuffered`, `vSync`, `graphicsQualityPreset`), so the settings system is
  shared with the PC code; that does not mean a PC menu page was shipped.
- **Settings can change while the game runs**, through the title's own "request settings" path
  (applied on the next update, render targets that depend on them rebuilt by listeners). This
  is the route an in-game switch would take; nothing was built on it (see "Not done").
- One named parameter is graphics-related: **`-profileSettingsPreset=<name>`** loads a named
  system-settings preset at startup. The layer already passes title arguments (after `--`), so
  it needs no patch, but the preset names are in data and not known yet.

## 1. Command-line arguments the title reads

The layer gives the title its arguments after `--` (`victory run <exe> --execute -- <args>`;
`victory-hle` `kernel.rs` `TitleArgv`, `__p___argc` / `__p___argv`). `scripts/play.ps1` passes
none today. `GetCommandLineA` is not ours: it returns the host's whole command line, which
contains the title's arguments too.

How the title reads them:

| Where | What |
|---|---|
| +0x5a91bd0 | C runtime start: `__p___argv` / `__p___argc` -> `+0x1d109b0` (argc/argv unused there) |
| +0x2216220 | stores argc/argv (`+0x71b6358` / `+0x71b6360`); `argv[1]` starting with `-skipToIIS` sets `+0x74fc238` |
| +0x540ea60 | sysParam lookup: for `-name` returns the next argument (or `""`), for `-name=value` the value; scans argv from the end |
| +0x1cf44b0 | PARAM registration into the list at `+0x71b6350` (name, value at +0x10, next at +0x18) |
| +0x22107b0 | raw search of `GetCommandLineA()` for a substring followed by NUL, space or `=` |

**Named parameters (all six that are registered):**

| Parameter | Registered at | Read at | Use |
|---|---|---|---|
| `-profileSettingsPreset=<name>` | +0x222dd0b (object `+0x7453d90`) | +0x2246194 in `+0x2245220` | loads preset `<name>` (joaat) from the settings manager's preset map (+0x2470/+0x2478) into the settings it then requests (section 3) |
| `-backBufferCount` | +0x5e130f2 (`+0x9ab39b0`) | not traced | swap chain buffers (our layer owns the swap chain) |
| `-disableHangInSafeZone` | +0x220fd7a (`+0x71b62e0`) | +0x2215a60 | by its name, a hang detector |
| `-dontRestartOnSignout` | +0x5a599b6 (`+0x7127428`) | +0x21b7020 | by its name, Xbox sign-out handling |
| `-updateTimersInOldLocation` | +0x5c0b5d9 (`+0x7446248`) | +0x2226130 | by its name, timer update order |
| `-packedTexCoordScaleFactor` | +0x43c5465 (`+0x9c4e1e8`) | not traced | mesh data |

**Raw command-line flags** (substring of the whole command line, `+0x22107b0`):
`+disableSharedPools` and `+enableSharedPools` (+0x2241137 / +0x2241150 in `+0x2240da0`: shared
memory pools are on for Series S (`IsSeriesS` +0x75140) or with `+enableSharedPools`, off with
`+disableSharedPools`), `+randomDebugMemoryFilling` (+0x220ff25, heap debug fill).

**`-skipToIIS`** (only as the first argument) sets `+0x74fc238`, read twice in `+0x2348ed0`, which
then calls `+0x198bb60(handle, 100.0f)`. A developer start shortcut by the look of it; not
tried, not menu related.

**`-forcepack` / `.forcepack`** (+0x45c9e5c in `+0x45c9d90`): a content change set is applied even
when its conditions fail if the string passed with it (its name or path) contains this. Only
shipped packs exist under `pack\`.

None of these opens a menu or exposes graphics settings. Risk of passing them: low for
`-profileSettingsPreset` with an unknown name (the lookup misses and nothing is loaded); the
others change memory/timing behaviour of a console build and are not useful here.

## 2. Content and UI conditions

Data files can carry conditions (`+0x17fcb70`: a list of `(tag hash, bool)` and an expression
string evaluated by `+0x27490f0` with `+0x2748f20` for each term):

- `%name` / `%name=value`: a command-line parameter (registered PARAMs first, then argv via
  `+0x540ea60`). So data could be gated on an argument, but only content change sets
  (`+0x2756f00`, DLC/pack loading) and `+0x1e19350` use this evaluator; the UI uses its own
  condition store.
- `$name=value`: a condition registered in code (`+0x5baf750`, table `+0x77e6f20/+0x77e6f28`).
  Names recovered by joaat: `$build` (`+0x274b910`), `$mp` (`+0x274b990`, constant false: single
  player), `$hd` (`+0x274b970`, the output size against 1920x1080), `$level` (`+0x274b940`), `$script`
  (`+0x274b9e0`); one compares with the constant `"final"` (`+0x274b8e0`, name not recovered),
  one is always false (`+0x4810`, hash 0xc5dc5ebc), one constant false like `$mp` (0xcc62cf9d),
  one calls `+0x5844fd0` (0x2f64eb8b).

The UI's conditions are objects loaded from `platform:/data/ui/loose/uiConditionStore.zmt`
(`+0x5844340`; `+0x5844450` registers each by hash when its vtable +0x28 says so). A hidden
menu entry would most likely be gated there. Their classes are parser-polymorphic
and their names hashed; no platform-name constant (`pc`, `xbsx`, `scarlett`, `ps5`, ... joaat)
appears as an immediate anywhere in the executable, so there is no single "is PC" compare to
flip. Enabling a hidden entry would mean finding its condition class at run time (logging which
condition objects the settings screen evaluates) and forcing it; risky, since a PC page would
drive PC code paths (adapters, resolution lists) that the console build may not have.

## 3. Changing settings while the game runs

The settings manager (reached as the object whose interface `*(*[+0xaad3ce0]+8)` returns the
live settings through vfunc +0x48; vtable `+0x6194c50`) keeps several copies of the settings
wrapper (0x6f8 bytes each, the `rage__fwSystemSettingsCollection` at +0x450 in each):

| mgr+ | |
|---|---|
| 0x848 | current (collection at +0xc98: what `GetCurrentSettings` returns) |
| 0xf40 | requested, applied on the next update |
| 0x1638 | requested, deferred apply |
| 0x1d30 | another copy, written after the startup request (`+0x2245220`) and by `+0x5b56420` |
| 0x2450 | listeners told (old, new) on every apply |
| 0x2470/0x2478 | preset map: joaat(name) -> preset (read by `+0x1d704f0`; who fills it not traced) |
| 0x2488 / 0x2489 / 0x248b | flags: apply 0xf40 / `+0x22437a0` (probably saves settings.xml) / deferred apply pending |

- **Request** (`+0x2244bf0`, thunk `+0x22427f0`, vtable slot +0xb0): if the new settings differ
  from the current ones (`+0x5925ae0`), `+0x22429a0` (slot +0x110, `+0x22448c0`) decides whether
  the change needs a deferred apply. If not: copy to +0xf40, set +0x2488. If so: copy to +0x1638,
  set +0x248b and call `[+0x75de450]` vfunc +0x98.
- **Per-update** (`+0xcab420`, slot +0x88): +0x2488 -> `+0x2246720` applies +0xf40 through
  `SetSystemSettingsAndApply` (+0x1d70c40) unless a deferred apply is pending; +0x2489 ->
  `+0x22437a0`.
- **Deferred** (`+0x22429d0`, slot +0x118): +0x248b -> apply +0x1638, clear flags.
- `SetSystemSettingsAndApply` copies the settings, tells the listeners at +0x2450 (old, new), and
  calls the apply function `+0x22434a0`. Listeners rebuild what depends on the settings (~50,
  registered by `+0x21b7a40`: render size, sun shadow map, GI...; `docs/title-patch-candidates.md`,
  second pass, D).

So a live switch is: copy the current wrapper, change members, call the request function with
it (or write +0xf40 and set +0x2488 from the game's own thread). The game's own menu most
likely goes this way for HDR and gamma (graphics members of the same object; the menu side was
not traced). Writing the live
collection (+0xc98) directly, as a memory poke, would not rebuild render targets and the next
apply would overwrite it.

## 4. Other things looked at

- **Cheats**: `+0x3011b60` shows the `CHEAT<n>` / `CHEAT<n>_<m>` feed text when a cheat is
  activated, so a cheat system exists (entered through gameplay/script); no graphics effect.
- **Settings categories**: `+0x3248bb0` maps a settings item's hashes to a category name
  (`+0x324a170`, `+0x324a230`, `+0x324a400`, `+0x324a580`; six item hashes map to "Graphics":
  0x8e5e1907, 0x9a6f7660, 0x66dc3753, 0xea88dc46, 0x274c585e, 0x299f3ebe, plus 0x9a4ecdb1;
  names not recovered). `+0x5a44800` registers the eight menu categories (Audio, Camera, Controls,
  Display, Graphics, Inputs, UI, Gameplay) at +0xcc..+0xe8 of a UI object. Looks like settings
  telemetry/notification bookkeeping, not a menu definition.
- **"Profile Settings"** (+0x28bbbb0) is the save-file display name fallback.
- `common.rpf`, `data.rpf`: RPF9 (`9FPR`), entries not readable without the game's own
  decryption/decompression; the layer does not parse them (the title reads them itself).

## Not done, and why

- No load-time patch: nothing in the executable cleanly enables a menu (no menu flag byte, no
  platform compare, no argument that opens one).
- No hotkey to switch settings live: the user asked not to lower settings for frame rate now.
  If it is wanted later, section 3 is the mechanism (call `+0x2244bf0` on the title's thread with
  a modified copy; byte-verify the function's entry before using it).
- Next step if a hidden graphics page is pursued: log, at run time, the UI condition objects
  the settings screen evaluates (vtable +0x28 calls from the store at `+0x5844450`'s owner) and
  their results, to see whether a Graphics page exists in the data and what gates it.
