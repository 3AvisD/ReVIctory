# VIctory on an RX 7900 XTX

A fork of [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer
that runs an Xbox Series title natively on Windows from files the user supplies.

## The goal

**A stable 30 fps or more without ray tracing, then as high a frame rate and as
low frame times as the PC allows**, on an AMD RX 7900 XTX first and on PCs with
32 GB (later 16 GB) of RAM.

The way there is **porting, not emulating**: patching the title's renderer so it
behaves the way a PC renderer does, rather than having the layer watch and copy
the console's shared memory every frame. Shaders are translated ahead of time
into a versioned store that is kept between builds. Ray tracing stays optional
and off by default. The picture comes after the frame rate: texture pop-in and
lighting that is too bright or too dark when walking indoors are next in line.

**This repository contains no game files, code or assets.** You need your own
copy of the game. It is not affiliated with or endorsed by the game's developer
or publisher.

## Where it stands (2026-11-26)

The measurements below come from one Windows 11 PC with an Intel i9-12900K,
64 GB of system RAM and a Radeon RX 7900 XTX (24 GB of dedicated video memory).
Ray tracing was off for these runs.

| | |
|---|---|
| City street, Series S profile, renderer patches 1, 2, 5, 6 and 7 on | about 45 ms a frame (about 22 fps, 44.9 ms in run merge-5) |
| Same, patches 1, 2, 5 and 6 | 45.6 ms, p95 47 ms |
| Same, patches 1, 2 and 5 | 47.3 ms (about 21 fps), p95 49 ms |
| Series X profile, patches 1+2 | about 53 ms (about 19 fps) |
| Same scene before the patches | 57-75 ms (13-17 fps) |
| Shaders the title uses that translate | all of them (25,790 of 25,985; the rest are unused geometry shaders) |
| Memory | about 30 GB of private memory, 10.5 GB of VRAM: **64 GB of RAM recommended** for now |

It started at 280 ms a frame in the same scenes three days earlier. What sets
the frame now is the one thread that submits the title's work to the card
(about 40 ms); the card itself needs about 36 ms and now waits about 7 ms a frame with nothing queued.

### Reports from other GPUs

| GPU and build | What the contributor observed |
|---|---|
| Radeon RX 9060 XT (16 GB), `cd8dfc0` with local changes | In the same Series X interior at 1080p, the game averaged 19.8 fps with ray tracing off and 15.6 fps with it on. Indirect lighting showed white patches and dark smears. [Run settings and results](https://github.com/Belobug/VIctory-Belobug-AMD/issues/313) |
| GeForce RTX 3090 (24 GB), `a-publier@cd8dfc0` | The prison rendered. Two warm Series S runs averaged 545 and 532 ms per frame. The contributor reported 10.0 and 10.2 GB of VRAM in those runs. [Run settings and results](https://github.com/Belobug/VIctory-Belobug-AMD/issues/333) |
| Intel Arc B580 (12 GB), revision unreported | Startup and initial menu navigation worked. Further menu interaction slowed to about 0.7 fps before D3D12 device removal. [Crash report](https://github.com/Belobug/VIctory-Belobug-AMD/issues/98) |

The 10.5 GB of VRAM in the RX 7900 XTX table is the usage reported for that run.
Memory use and frame time depend on the scene and settings. The [ray-tracing notes](docs/fork-ray-tracing.md)
describe which lighting paths run and the remaining rendering issues.

### Renderer patches (off by default while they are tested)

| Switch | What it does |
|---|---|
| `VICTORY_PORT_CONSTANTS=1` | The title's 174 MB constants heap is read by the card where the title writes it: no uploads, no fills |
| `VICTORY_PORT_DESCRIPTORS=1` | The title's descriptor-table stores are patched (byte-checked) to report the slots they write, instead of a scan of ~600,000 slots a frame |
| `VICTORY_PORT_CBV=1` | Translated shaders read constant buffers in place as raw bytes (~22,000 fills a frame to none; -4.7 ms), and draws' tables holding them keep the title's slots instead of being made afresh (`VICTORY_PORT_CBV_TABLES=0`: afresh). It changes every translation: `scripts\play.ps1 -Cbv -Shaders`, then `-Cbv -Warm`, before the first `-Cbv` run |
| `VICTORY_PORT_GUARD=1` | The write guards' lock is shared by faults and refreshes, with a claim per 64 KiB block; the submission's planning runs beside it (title threads' waits 29 ms to ~2 ms a frame; -2 ms) |
| `VICTORY_TITLE_CBV_ALIGN=256` | The title's per-draw constant buffers are allocated on 256 bytes instead of 16 (six byte-checked places; `all` also raises every constant allocation of its ring), so their addresses are valid D3D12 constant buffer views as written. Costs ~120 bytes of the title's 8 MiB ring per buffer |
| `VICTORY_TITLE_RING_PAGES=64` | The title's per-frame constant ring gets that many 256 KiB pages instead of 32 (it sleeps 1 ms at a time when the ring is used up) |
| `VICTORY_PORT_JOURNAL=1` | The heaps' records are asked for at the title's submit, and the journal's notes are split into 64 parts with locks of their own (the submit thread's waits ~5 ms + 1 ms to ~0.3 ms; -1 to -3 ms) |

### Other switches

| Switch | What it does |
|---|---|
| `--console series-s` | The Series S profile: 1080p output, about 5 ms faster, a softer picture |
| `VICTORY_OUTPUT=1920x1080` | The title renders to that output size itself (Series X profile; about 16 ms less card time) |
| `VICTORY_FRAME_INTERVAL_MS=16.667` | Lets the title go above 30 fps (menus and videos reach 60; the game's clock stays right) |
| `VICTORY_AMBIENT_SETTLE` | How fast light settles after walking indoors (on by default, `250,3`; `0` turns it off) |
| `VICTORY_TEXTURE_STORE=1` | Converted textures kept between runs (about 8 ms a frame for now: off) |
| `VICTORY_OVERLAY` | The in-game overlay (on; `0` turns it off): `F3` shows a stats HUD (`VICTORY_PANEL=1`: from the start), `F1` opens a menu with the run's numbers, the lighting stand-in's controls, switches that change while playing (each change is logged as `menu: NAME = VALUE`) and diagnostics buttons. While the menu is open the title gets no keyboard, mouse or pad input and the cursor shows; `F1` or `Esc` closes it. `VICTORY_OVERLAY_SCALE` sizes it. Its "Game settings" tab changes the game's own quality levels, applied by the game's settings request on its thread (`VICTORY_TITLE_SETTINGS_EDIT`, on; `0` leaves them read-only). A Cheats tab (`VICTORY_CHEATS=1`, or Switches, Overlay, "Cheats tab", remembered; off by default) heals, clears or changes the wanted level, repairs the vehicle and steps the weather in story mode with the game's own functions on its update, only when clicked, and says what the game did. From the first frame until the game draws its world, a startup card says what is happening (shaders, pipelines, the game's data being read) with the time and a progress bar (`VICTORY_STARTUP_CARD`, on; `0` hides it) |
| `VICTORY_KBM_GTA=1` | Optional GTA V PC-style keyboard and mouse mapping on the stand-in pad: `F2` or `` ` `` (`~`) toggles mouse-look and auto-hides the cursor while locked (`Esc`/`P`/focus loss unlocks and restores it), LMB/RMB = RT/LT, MMB/`C` = R3, `Shift` = A, `Space` = X, `R` = B, `F` = Y, `Tab` = LB, `Q` = RB, `Ctrl` = L3, `E` = D-pad Right, `V` = View. Tune with `VICTORY_MOUSE_SENS` (default `1.0`) and `VICTORY_MOUSE_INVERT_Y=1` (or pass via `scripts\play.ps1 -More @{VICTORY_KBM_GTA='1'}`) |

What is known to be wrong:

- Trees, signs and far objects flicker in the distance in some places.
- Lighting is too bright or too dark after walking indoors, until the title has
  run for a while; rooms with little direct light are too dark without `-RayTracing`.
- Textures of what just came into view appear late while the title streams.
- The first run of a new build stutters while the driver makes pipelines
  (`victory warm` makes them ahead).
- Recording a frame in the world makes the title's own watchdog end it.

## How to run it

You need Windows 10/11 x64, a CPU with AVX2, a Direct3D 12 GPU with shader
model 6.6 and mesh shaders, Rust (the toolchain is pinned), the MSVC build
tools, and your own dump of the title.

```powershell
git clone https://github.com/avatarmanz/VIctory-7900XTX
cd VIctory-7900XTX
copy victory.example.toml victory.toml      # then set your paths, outside this folder
cargo build --locked --profile diag -p victory --features diagnostics
scripts\play.ps1 -Exe <path of your copy's executable>
```

The launcher requests light device removal diagnostics (DRED) by default with
`-Build diag`. DRED requires `--features diagnostics`. For a release binary
built with that feature, request DRED with
`-Build release -More @{VICTORY_D3D12_DRED='light'}`.

`scripts\play.ps1 -Safe` leaves out the newest, faster ways; try it first when
something is wrong. `-RayTracing` turns the title's ray-traced indirect light on.

Streaming has two paths, chosen at start (docs/streaming-paths.md). By default
the page copier, the title's page maps, DirectStorage and the textures copied
back work as in the build of 2026-11-27 11:55, which streamed well (fast
texture loading, no freezes), and `-Fast`/`-Stream` set that build's switches.
`-SoftPages` (`VICTORY_SOFT_PAGES=1`; portable: `victory-play.cmd softpages`)
takes the software page table and the copier rework it builds on instead, and
with `-Fast` adds the switches played with it (`VICTORY_INDIRECT_BATCH_WIDE=1`,
`VICTORY_CLAMP_SCAN=1`, `VICTORY_JOIN_SEND=1`). `-More` still overrides any of
them.

For AMD's PC FidelityFX upscaler in place of the title's console one, set
`[paths].fidelityfx_dir` in `victory.toml` or `VICTORY_FIDELITYFX_DIR` to the
folder containing AMD's signed `amd_fidelityfx_upscaler_dx12.dll` (e.g.
`fidelityfx_dir = 'C:\victory-data\fidelityfx-2.4.0'`). Use the DirectX 12
upscaler in `Kits/FidelityFX/signedbin`. [AMD FSR SDK 2.4.0](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/v2.4.0/Kits/FidelityFX/signedbin)
Its DLL holds several upscaler versions (2.4.0 on an RX 9070 XT: FSR 3.1.6
and FSR 4.1.2 among them).

`scripts\play.ps1 -Exe <path> -Fsr3 quality` selects 2560×1440 input for
the retail 1.0.2.1 Series X 4K SDR profile. `balanced` selects 2258×1270
and `performance` selects 1920×1080. All three output 3840×2160, the
title's own output size. It uses the newest FSR 3.1 the DLL offers, even on
a card that has FSR 4 (`VICTORY_FSR_VERSION=3`, the default). `-Fsr4K
<profile> -FsrVersion 4` (`VICTORY_FSR_VERSION=4`) uses FSR 4.1.2 where
AMD's SDK offers it for the card, and the newest FSR 3.1 otherwise (the log
says so; its picture differs from FSR 4's). With `victory run` directly,
set `VICTORY_FSR_4K` to the preset name and `VICTORY_FSR_VERSION` to `3` or
`4`. Where the version asked for is not offered (3.1, or for 4 neither 4.1.2
nor 3.1), the run stops before the title starts and names the versions that
were offered; set no `-Fsr3`/`-Fsr4K` to play with the title's own
upscaling. The title's own requests for frame generation are refused (see
below for ours). The log lists the versions offered and the one selected ("selected
PC upscaler"), the provider at context creation and the actual input and
output sizes at the first successful temporal dispatch; the menu's Stats tab
(F1) shows the same under Upscaler. The portable files take the same as
`victory-play.cmd fsr3 [balanced|performance]` (`fsr4` for FSR 4), with the
DLL's folder named in `victory-settings.cmd`. The menu's Game settings tab
picks a profile and version for the next start (the profile sets the
title's render size when it loads, so it cannot change while it runs); a
profile named at launch takes precedence.

**Frame generation.** `-FrameGen` with `-Fsr3`/`-Fsr4K` (`VICTORY_FSR_FRAMEGEN=1`; portable:
`victory-play.cmd fsr3 framegen`) adds AMD's FSR frame generation: a frame
made between each two of the title's, from the depth, motion vectors,
jitter and camera values of the PC upscaler's dispatch. It is off by
default and needs `amd_fidelityfx_framegeneration_dx12.dll` from the same
SDK release next to the upscaler's DLL: from AMD FSR SDK 2.4.0, the file
`Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll`. Without
it the log says which file to copy and the run upscales only. With it the
swap chain is FFX's frame-interpolation one, made at the start, and the
menu's Game settings tab turns generation on and off from one frame to the
next; started without it, the switch applies on restart. The choice made in
the menu is remembered for runs that do not name it (`VICTORY_FSR_FRAMEGEN=0`
or `1` at launch takes precedence).

- The newest FSR 3.1 frame generation the DLL offers is used: FSR 4's wants
  the camera's position and axes, which the title's upscaling does not pass.
- Frames are generated only for presents whose frame went through the
  upscaler; the title's menus and loading screens are shown as they are.
- The title draws its HUD into a target of its own and lays it over the
  finished picture with one draw (`sga_dr_vs_pos_color_tex` +
  `default_ps_tex`, capture-1 `337:14`). Right before that draw the picture
  is copied on the title's list and given to FFX as the HUD-less picture,
  which keeps the UI's pixels out of interpolation
  (`VICTORY_FRAMEGEN_HUDLESS`, on; `0`: without it, the HUD smears over
  moving backgrounds as before). A frame without that draw goes without it;
  the log says when the first copy is taken and first given, and the Stats
  tab the share of generated frames that had it. Our overlay (HUD, menu) is
  laid over every presented frame by FFX, not interpolated.
- Pacing is FFX's swap chain's own, on its own thread. The title's frame
  clock (`VICTORY_FRAME_INTERVAL_MS`, the menu's frame rate cap) paces the
  title's frames; presented frames are about twice that. For an even
  picture cap the title at half the display's refresh (16.667 ms for 120 Hz).
  The swap chain is made without tearing, so presents keep to the display's
  refresh through the desktop compositor (variable refresh as the compositor
  allows).
- Latency grows by about one of the title's frames (a real frame waits for
  the generated one before it). Anti-Lag is not used.
- The overlay's FPS shows presented frames and, under it, the title's
  ("real"); the Stats tab shows both and the share of frames generated for.
  The window caption and the log's frame-rate line count the title's frames.

The title renders and presents 16:9 (3840×2160 on a Series X). On a wider
screen (5120×2160) its window keeps 16:9 inside the work area (3754×2112
with a taskbar), the picture scaled to it. `-Borderless`
(`VICTORY_BORDERLESS=1`; portable: `borderless`) makes the window cover the
primary screen without a frame and shows the picture at its own size in the
middle, black on both sides (640 columns each on 5120×2160); on a screen
smaller than the picture it is scaled to the screen instead. Rendering for
the full ultrawide width is not done. The title profile
and PC FidelityFX bridge were ported from [DexNom/VIctory](https://github.com/DexNom/VIctory/commit/ab34a8b21477c94da2a6cf07249138e8bc84602e).

On a hybrid-graphics PC, the runtime and offline pipeline checks prefer a
high-performance adapter with Shader Model 6.6. The runtime logs its adapter
name, PCI vendor and device IDs, and dedicated VRAM. Set
`VICTORY_D3D12_ADAPTER` to a zero-based DXGI index or part of the adapter's
name to select it explicitly. With the launcher, pass
`-More @{VICTORY_D3D12_ADAPTER='NVIDIA'}`.

Before the first run, ahead of time (both can be stopped and go on later):

```powershell
target\diag\victory.exe shaders <the shader archives>   # every shader translated, minutes
target\diag\victory.exe warm --used                     # pipelines earlier runs drew with, for a new driver or build
```

Commands, debugging switches and upstream's own description:
[docs/README-fxceless.md](docs/README-fxceless.md). Every `VICTORY_...` switch is
described in a comment where it is read.

## What is different here

In short; the reasons and the measurements are in [docs/findings.md](docs/findings.md).

- **List calls are written down, not carried out, on the title's threads**
  (`VICTORY_THIN`): eight threads of ours translate them.
- **Submissions are prepared by a thread of ours and joined**
  (`VICTORY_ASYNC_SUBMIT`, `VICTORY_JOIN_PARTS`), with what can be spread over
  threads spread: refreshes, compares (AVX2), descriptor records, landings.
- **What shaders wrote comes back beside the write guards**, by the dwords that
  changed, on a thread of its own (`VICTORY_RELAY`, `VICTORY_LAND`).
- **Buffer fills that need bytes still on the card are done on the card**
  (`VICTORY_CARD_STEPS`) instead of waiting for it.
- **The title's writes are caught more cheaply**: one view opened at a fault,
  blocks that rest, places in the title's code that look before they write.
- **Textures go up on a copy queue of their own** and a slot shows one only after
  its upload ran, which also ended a device loss that came every 15 minutes or so.
- **Boats float**: textures that shaders write and the title's CPU reads go back
  to title memory (from fxceless and Geckomacabre, on by default here).
- **Frame record and replay** with per-pass times and shader variants compared
  turn by turn ([docs/replay.md](docs/replay.md)).

## Credits

This is a tree of other people's work with more on top. The history is kept, and
commits taken from elsewhere name the commit and its author.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the loader, the runtime services, the Direct3D 12 back end and
  the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**: the fork
  this one started from, and the people whose pull requests it carries.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**: ray tracing fixes,
  cube gradients, sparse textures.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**:
  the ambient light idea, pipeline workers, and work by romainhedouin.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**.
- **[myokex/victory-amd](https://github.com/myokex/victory-amd)**: the guard over
  every view of a page (with Spexivus, joroyt and tightfall), and Joshua Odom's
  reads into title memory.
- **Geckomacabre** and **cxy0072019-sketch**: the texture read-back.
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read for how the same
  title behaves under another layer; no code of it is here.
- This fork's changes were made with [Claude Code](https://claude.com/claude-code).

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE); the one file that is not
covered is named in [docs/asset-policy.md](docs/asset-policy.md).
