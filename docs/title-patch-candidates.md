# Title patch candidates (game_scarlett_master.exe 1.0.2.1)

Places in the title's code that could be patched at load so it behaves more like a PC game on
this PC (RX 9070 XT 16 GB, Ryzen 9950X3D 16C/32T). Offsets are image offsets (image base
0x140000000). Function names are the `vic_*` names given in the Ghidra project.

What sets the frame today (README, `docs/findings.md`): our submit thread (~40 ms) and the card
(~36 ms). The title's own CPU work is not the wall, so patches that add title threads or title
work do not make frames faster; patches that remove stalls on the title's render thread, or that
make streaming keep up, do. Evidence below marked "run 10:38" comes from the user's log
`play-20261127-103811-fast.log` (`-Fast`, Series X profile): the title's own streaming probe
(`VICTORY_TITLE_STREAM_PROBE`) and our DirectStorage lines, every 5 s.

## Ranked

| # | Candidate | Where | State |
|---|---|---|---|
| 1 | Streaming batch ring 16 -> 32 | +0x28cb7d0 | **Implemented**, `VICTORY_TITLE_STREAM_RING` |
| 2 | Texture job list caps x2 | +0x3bdd9b0 | **Implemented**, `VICTORY_TITLE_TEX_JOB_CAPS` |
| 3 | Texture job list pool 64 -> more | +0x3bddca0 | Candidate (try if lists still run out after 1 and 2) |
| 4 | Batch wait / ring lock `Sleep(1)` polls | +0xe8960, +0x54df0 | Candidate, low value once 1 is on |
| 5 | Texture level pool limit 6,236 MB | +0x2479690 | Not binding (run 10:38): leave |
| 6 | Ring in-flight budget 512 MB | +0x4f2a440 | Not binding (run 10:38): leave |
| 7 | Job system worker counts (8 + 5 + 1 + 1) | +0x6188d28 | **Unsafe**: fixed per-worker arrays |
| 8 | Model streamer "2 frames old" gate | +0x2a8bf10 | Not a gate: it is 2 **ms** (renamed) |
| 9 | Render-phase handshakes with `Sleep(1)` | +0x11fb10, +0x126820 | Suspend/resume only: leave |

## 1. Streaming batch ring: 16 batches -> 32 (implemented)

**What the title does.** `vic_InitStreamBatchRing16` (+0x28cb7d0) allocates an array of 16
batch pointers (`mov ecx, 80h` at +0x28cb7e7) and creates one batch per slot
(`call [device+210h]`, CreateBatch(0x1000, 1, 2, 0)) while the count byte +0x9c3e0bf is below 16
(`cmp cl, 10h` at +0x28cb865). A batch that cannot be created ends the loop (at least two are
required). Every user wraps indexes at that count byte, not at a constant:
`vic_StreamRingGetCurrentBatch` (+0x4f8eca0), `vic_StreamRingWaitOldestBatch` (+0x28c8c90),
`vic_StreamRingRetireCompleted` (+0x65c0), the free-slot count in +0x4f2a4d0 (+0x9c3e0c1).
The two other per-slot arrays (+0x9c3e098, +0x9c3e070) are allocated from the count. The pages'
busy marks (+0x71bfab0) are per page, not per slot. When every slot is in flight,
`vic_StreamRingGetCurrentBatch` calls `vic_StreamRingWaitOldestBatch`, which waits through the
batch's vtable +0x248 (`vic_DsWaitBatchSleepPoll`, +0xe8960: `Sleep(1)` until done). It is
reached from `vic_TextureMipCommitPagesAndRead` (+0x43c4850) through `vic_StreamRingEnqueueRead`
/ `vic_StreamRingEnqueuePageOp`, that is from the texture pump on the render thread, and from the
model streamer.

**Evidence (run 10:38).** While moving: 76-127 batches begun a second, "at most 16 in flight" in
most 5 s windows, the 64 job lists used up ("at least 0 free of 64", up to 63 waiting, i.e.
requests ~3 s late at 22 fps). Our DirectStorage wrote statuses 6-22 ms after enqueue with 2-3.5
of 32 workers busy and no staging waits; the title found them done 5-30 ms later. The ring is
full because the title notices completions late, not because reads are slow.

**Patch.** `VICTORY_TITLE_STREAM_RING=<n>` (16-64): the array allocation becomes `n * 8` and the
loop bound `n`. The 154-byte prefix of the function is compared first.

**Expected effect.** The render thread (and the model streamer) no longer sleep in 1 ms steps for
the oldest batch while streaming; job lists drain faster, so textures of what comes into view
appear sooner. No effect when not streaming.

**Risk.** Low. More DirectStorage queues (ours are dynamic) and n-16 more batch objects from the
title's allocator; if it cannot make them, the title's own loop stops at what it made.

**Verify.** Log: "texture streaming: the title's batch ring holds 32 batches". The probe line:
"at most N in flight" should go above 16 while moving, "job lists ... waiting" should fall and
"free of 64" stay above 0; frame time while driving should not rise.

## 2. Texture job list caps x2 (implemented)

**What the title does.** `vic_SetTexJobListCaps` (+0x3bdd9b0) sets the caps that
`vic_TexRequestSkipForListCaps` (+0xfcf00) checks while the main thread builds a frame's texture
level job list: 1,024 pages of 64 KiB (+0x9c3e1c8), 512 changes (+0x9c3e1c4), 128 new textures
(+0x9c3e1c0) outside loading screens; 0x100000 each in loading screens (`vic_SetTexJobListCaps(1)`
from +0x6ed1c0). The list's entries come from a growing pool (+0x9c3e1a0, grown by +0x3bde340), so
any count fits structurally. One list a frame at most (64 lists, +0x3bddca0).

**Patch.** `VICTORY_TITLE_TEX_JOB_CAPS=<x>` (1-4): the three non-loading immediates
(`mov r9d, 400h`, `mov edx, 200h`, `mov r8d, 80h`) are multiplied by `x`. The whole function
(57 bytes) is compared first. Capped at 4 so a list (at most `x` x 64 MB of pages) stays well
inside the 512 MB in-flight budget it must fit in to be issued (+0x4f2a440).

**Expected effect.** Up to `x` times the texture level changes per frame (at 20-25 fps the title
streams 64 MB of pages a frame at most), fewer lists for the same work, so the 64-list pool runs
out less. Textures sharpen sooner.

**Risk.** Medium-low. Bigger lists mean more page mappings and reads in one frame (render thread
work, our page-mapping copies), so possible hitches; more batches per list, so use it **with**
candidate 1 (`-Stream` sets both).

**Verify.** Log: "a texture job list takes up to 2048 pages, 1024 changes and 256 new textures".
Watch the probe's waiting lists and the frame time (p95) while driving.

## 3. Texture job list pool: 64 lists (candidate)

+0x3bddca0 allocates 64 list records of 0x98 bytes (`0x2600`) and links them with a vectorized
loop (count 0x40, last-element bound 0x3e). When it is used up, `vic_TexJobListTakeFree`
(+0x20cf700) returns null and that frame's requests wait. Raising it means three immediates
(0x2600, 0x40, 0x3e) in a vectorized loop: worth doing only if, with 1 and 2 on, the probe still
shows "at least 0 free of 64". Risk medium (the loop must be re-read instruction by instruction).

## 4. `Sleep(1)` polls in the streaming waits (candidate)

`vic_DsWaitBatchSleepPoll` (+0xe8960) polls a batch with `Sleep(1)`; `vic_StreamBatchScopeBegin`
(+0x54df0) sleeps 1 ms per failed try of the ring lock (+0x78f6940) when called blocking. The
render thread's pump and the model streamer call it non-blocking (block=0 at +0x4fd23d3,
+0x4fd250d, +0x504972f), so only synchronous page allocations/frees wait there
(`vic_AllocTiledPoolPagesSync`, `vic_FreeTiledPoolPages`). With candidate 1 the batch wait is
rare. A patch would replace the `Sleep(1)` with a short spin; measure with `VICTORY_PROFILE`
first.

## 5. Texture level pool limit (not binding)

`vic_InitStreamingBudgets` (+0x2479690): `mov r11, 185c00000h` (6,236 MB; Series S 3,977 MB via
`cmov`), checked in `vic_TexLevelPoolReserve` (+0x221c0c0). Run 10:38: peak 3,673 MB of 6,236,
over-limit mark never seen. The memory behind it is the title's own heaps
(`vic_SelectMemTypeHeapSizes` +0x1e1ced0: table at +0x61862a8, entry 7 = 7,218 MB on Series X,
4,722 MB on Series S), which a higher limit could run past. Leave it; on the Series S profile,
check the probe for the over-limit mark before considering it.

## 6. Ring in-flight budget 512 MB (not binding)

`vic_StreamRingReserveBudget` (+0x4f2a440): `cmp rdx, 20000000h` at +0x4f2a483. Run 10:38: at most
90 MB in flight while moving (one 489 MB spike while loading). Leave it.

## 7. Job system worker counts (unsafe)

+0x221edc0 creates the job pools with `vic_JobPoolCreateWorkers` (+0x1ad0d60) from configs at
+0x6188d28 (24 bytes each: depth, workers, priority, pad, affinity table): pool 0 8 workers,
pool 1 5, pool 3 1 (priority 15), pool 2 (+0x6188d70) 1. Affinity is "all logical processors"
(`vic_CountCoresAndLogicalProcessors` +0x1f67680 through GetLogicalProcessorInformation, which the
host answers: 32 here), so the workers already spread over the PC's threads. The worker index
lives in TLS +0x530 (`vic_JobGetWorkerIndexTls530`, +0x502fd60) and indexes fixed static arrays
(+0x87668a0 in +0x52e3b40/+0xc48bd0, object +0x188 in +0x502fd30): more workers would write past
them. Do not raise. (The title's CPU is not the wall anyway.)

## 8. Model streamer flush gate (not a gate)

`vic_StreamerFlushBatchIfTwoMsOld` (+0x2a8bf10, was "...TwoFramesOld"): `cmp eax, 2` compares
`vic_GetTimeMs()` (+0x4e4ba80, QPC to ms) with the batch's start: a partly filled batch is flushed
once it is 2 **milliseconds** old. Nothing to gain.

## 9. Render-phase handshakes (leave)

+0x11fb10 (CAS of the phase +0x745563c with `Sleep(1)` between tries) and +0x126820 (wait for a
phase with `Sleep(1)`) are used by +0x11fa50 / +0x11f920 (phases 1-4: the suspend/resume path),
not every frame.

## Already done elsewhere (for reference)

Frame rate (`frame_rate.rs`), output size/render scale (`resolution.rs`), constant buffers on 256
bytes and a bigger constant ring (`constant_ring.rs`), the pump retiring first (`stream_pump.rs`),
descriptor copies through the device (the device's byte +0x18, read by `vic_CopySrvRecordGated`
+0x4fd2b50, is set by our device so the title calls CopyDescriptorsSimple instead of writing
heap bytes).

# Second pass: GPU work per frame (2026-11-27, afternoon)

The card is now the wall (run 12:57: 95-97 % busy in long stretches, about 30 ms of card time a
frame at 4K output). This pass looks for title-side ways to cut card work. Work in progress:
sections are written as they are found. Tools: Ghidra was unavailable for most of the pass (no
instance until a restart); a small `yaxpeax-x86` disassembler over the PE (xrefs, immediates,
byte patterns, joaat names) did the sweeps.

## A. Render resolution: no dynamic resolution on Series X

- The upscaler the title picks on Series X is its own (kind 6, `+0x7e93f0`; FidelityFX, kind 7,
  only on Series S with a flag). Its object is the static `+0x7b99040`, vtable `+0x6300bf0`.
- Slot +0x48 (`+0x28f1e70`) sets the scale `[obj+0x90] = 2/3` and the largest scale
  `[obj+0x94] = max(2/3, IsSeriesS() ? 1.0 : 2/3)` (`+0x1fb4300`; `IsSeriesS` is `+0x75140`:
  `XSystemGetDeviceType() == 6`, Lockhart, cached in `+0x71b63b0`).
- Slot +0x50 (`+0x7e9440`) is the render size: `size * clamp(scale)` (below 0.2 it is 0.2, above
  1.0 it is 1.0). Slot +0x58 (`+0x7e9380`) the largest size (`+0x94`), which the targets are made at.
- Nothing else writes `+0x90`: the render size is computed once, by `+0x1de4030`, into
  `+0x8fdc558/+0x8fdc55c` (render) from the output size in `+0x8fdc560/+0x91ac9fc`. So at 4K output
  the scene is drawn at 2560x1440 every frame, whatever the card's time. No GPU-time governor
  feeds it.
- `+0x1de4030` also computes a second size, output x `num/den` of the settings' **scalingMode**
  (advancedGraphics +0xb4, copied to `+0x85642b4` by `+0x5eb77a0`; ratio tables `+0x655bc78` /
  `+0x655bcb4`: mode 0 1/1, 1 1/2, 2 2/3, 3 3/4, 4 4/5, 5 5/6, 6 7/8, 7 9/10, 8 11/12, 9 14/15,
  10 29/30, 11 5/4, 12 3/2, 13 7/4, 14 2/1, 15 5/2) into `+0x99fecf8/+0x99fecfc`, read by many
  passes (`+0x13b5a0`, `+0x1f01a0`, `+0x20afa0`, `+0x227b20`, `+0x496260`, `+0x4db220`...).
  Default 0 (1/1). Not yet known what is drawn at that size.

## B. The title's GPU timestamps

The title asks for four GPU timestamps a frame (two pairs, end in the first eight bytes, start
in the second: `crates/victory-gpu/src/queue.rs`, `gpu_load`), written through the list's
bottom-of-pipe 64-bit write (list vtable +0x230, flag 1). Our layer writes all of them when the
frame's last submission lands, so every pair says the card took ~0 ms (`VICTORY_GPU_LOAD_MS`
can fake a value). Since the render scale above is fixed, no dynamic resolution reads them;
the reader was not found yet.

## C. The settings the console build fixes (`settings.xml` and hidden enums)

The title's settings (`Z:\settings\settings.xml`, `rage__fwSystemSettingsCollection`) are parsed
with RAGE parser metadata kept in `.data` (`+0x6c36000..+0x6c39300`): per structure a header
(name hash, size, `80 0d`, then u32 member offsets), a member count and a u16 table of record
offsets, and records of 0x2c bytes (simple members: hash, type 0 bool / 5-6 int / 7 float, the
default as a double at +0xc) or 0x37 bytes (type 0x0e, enums). Member names are joaat hashes
(case kept); names of enum members were recovered by trying `<word><Word>Quality` hashes.

**Enums are not written to settings.xml** (the build has no names for them), so the XML cannot
change them: they keep what the object had before loading. The non-enum members in the XML are
read back and applied.

Layout of the live collection (offsets from the collection; graphics at +0x10, advancedGraphics
at +0x90, video at +0x1d8):

| coll+ | member | type, default |
|---|---|---|
| 0x44 | graphics.ambientLightingQuality | enum, 1 |
| 0x50 | graphics.directionalShadowQuality | enum, 0 |
| 0x58 | graphics.globalIlluminationQuality | enum, 0 |
| 0x60 | graphics.hairQuality | enum, 0 |
| 0x64 | graphics.lightingQuality | enum, 0 |
| 0x68 | graphics.localShadowQuality | enum, 0 |
| 0x6c | graphics.mirrorQuality | enum, 0 |
| 0x70 | graphics.particleQuality | enum, 0 |
| 0x74 | graphics.reflectionQuality | enum, 0 |
| 0x78 | graphics.(hash 0x76e4a5a4) | enum, 1 |
| 0x7c | graphics.taa | enum, 1 |
| 0x80 | graphics.tessellation | enum, 0 |
| 0x84 | graphics.textureQuality | enum, 0 |
| 0x88 | graphics.volumetricsQuality | enum, 0 |
| 0x8c | graphics.waterQuality | enum, 0 |
| 0xa4 / 0xa8 / 0xb8 | advanced (hashes 0xce1eb1e5, 0x630804f1, 0xc2da44e4) | enum, 2 / 0 / 2 |
| 0xb0 | advanced.decalQuality | enum, 2 |
| 0x128 | advanced.particleLightingQuality | enum, 0 |
| 0x138 | advanced.(hash 0x8705a3e2) | enum, 0 |
| 0x141 | advanced.rtDynamicShadows | bool, 1 |
| 0x144 | advanced.scalingMode | enum, 0 |
| 0x148 | advanced.scatteringVolumeQuality | enum, 1 |
| 0x154 | advanced.(hash 0x6dd58bc1) | enum, 1 |
| 0x168 | advanced.ssroSampleCount | int, 2 |
| 0x16c / 0x170 | advanced.terrainQuality / terrainShadowQuality | enum, 0 / 1 |
| 0x178 / 0x180 | advanced.treeQuality / imposterQuality | enum, 0 / 1 |
| 0x190 / 0x194 | advanced.volumetricsLightingQuality / (hash 0xa7b422a1) | enum, 1 / 1 |
| 0x198 | advanced.volumetricsRaymarchResolutionUnclamped | bool, 0 |
| 0x19c | advanced.waterLightingQuality | enum, 0 |
| 0x1a0 / 0x1a4 | advanced.waterReflectionResX / Y | int, 1024 / 512 (XML: 512 / 256) |
| 0x1ac..0x1c0 | advanced.waterReflection / Refraction / Simulation / (0x830ee97f) / Tessellation Quality, (0xfda664e0) | enum, 1 1 2 2 2 1 |
| 0x204 / 0x208 / 0x210 | video.resolutionFullscreen / frameRateLimit | (see `resolution.rs`, `frame_rate.rs`) |

The live collection is a heap object: `GetCurrentSettings` (`+0x504c1b0` -> `+0x504c1c0`,
`(*(*[+0xaad3ce0]+8))->vfunc48() + 0x450`), called from 79 functions. `+0x22434a0` applies it
(it is the function `resolution.rs` and `frame_rate.rs` patch): it copies members into the
renderer's globals or calls their setters, e.g. scalingMode -> `+0x85642b4`, decalQuality ->
`+0xa49ec7c`, lodScale -> `+0xa15e200`, the texture LOD scales -> `+0x7453e20`,
volumetricsLighting / 0xa7b422a1 -> `+0x849ad3c` / `+0x849ad38`, localShadowQuality >= 3 ->
`+0x5edeb90`, and hands the whole object to `+0x58dd9d0` and `+0x5ad09f0`.

**Directional (sun) shadows.** `+0x1ce8bb0(out, directionalShadowQuality, coll+0x138, half)`
gives the cascade size from the table `+0x63deff8`: quality 0 -> 1536, 1 -> 1280, 2 -> 2048,
3 -> 4096 (the atlas is 4 cascades wide: 6144x1536 at 0). Used by `+0x5ad09f0` (texel scale)
and by `+0xcc38a0`, which makes the shadow map target (`+0x501f4a0`) from
`GetCurrentSettings()`; `+0xcc38a0` runs again from `+0x3292f80` / `+0x57060b0` when the settings
change. So quality 0 is the console's own level, 1 is lower.
