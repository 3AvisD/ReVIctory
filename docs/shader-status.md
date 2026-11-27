# Shader translation status

Census of 2026-11-27 on the RX 9070 XT (RDNA4, 16 GB, driver 32.0.32029; host
waves of 64, RDNA float settings, as `translate --pipelines` picks them), DXIL
validator of Windows SDK 10.0.26100, `diag` build, translator version 6. The
census was run again after the fix below, with the same counts and every
program's emitted module the same as before.

## How it was counted

```powershell
# every program in the title's files (shaders.rpf, the executable, the DLLs; files
# over 2 GiB are skipped and hold none): translate, emit, validate, make a pipeline
target\diag\victory.exe translate --validate --pipelines --list
# the 19,112 programs the title has actually created in runs (known-shaders.bin)
target\diag\victory.exe translate --validate --pipelines --list <cache>\pipelines\known-shaders.bin
# the title's own pipelines (its states, real pairs), in a cache folder of its own
$env:VICTORY_CACHE_DIR = '<scratch>'; target\diag\victory.exe warm --jobs 21
```

`--pipelines` makes each program's pipeline with a stand-in partner (a stub pixel
shader for vertex, mesh and geometry programs, a stub vertex shader for pixel
programs) and default state; `warm` makes the title's 83,620 recorded pipelines
with their real pairs and states.

## Every program

| Where | Stage | Programs | Translated | Emitted | Validated | Pipeline |
|---|---|---:|---:|---:|---:|---:|
| shaders.rpf | pixel | 12,056 | 12,056 | 12,056 | 12,056 | 12,056 |
| shaders.rpf | mesh | 8,765 | 8,765 | 8,765 | 8,765 | 8,765 |
| shaders.rpf | compute | 2,682 | 2,682 | 2,682 | 2,682 | 2,682 |
| shaders.rpf | vertex | 2,191 | 2,191 | 2,191 | 2,191 | 2,191 |
| shaders.rpf | geometry | 195 | 195 | 195 | 195 | 195 |
| shaders.rpf | ES half of the GS pipelines | 195 | 195 | (not needed) | | |
| executable | pixel, vertex | 15 | 15 | 15 | 15 | 15 |
| ray-tracing builder DLL | compute | 52 | 52 | 52 | 52 | 52 |
| upscaler DLL | compute | 29 | 29 | 29 | 29 | 29 |
| **all** | | **26,180** | **26,180** | **25,985** | **25,985** | **25,985** |
| created by the title in runs | all | 19,112 | 19,112 | 19,112 | 19,112 | 19,112 |

26,599 containers (614 duplicates of code already seen). The 195 ES programs are
the vertex halves of the geometry pipelines: the host runs the vertex
container's plain VS program before the translated GS instead.

So the real number is not 90 %: **every program translates, validates and makes
a pipeline** (it was so before this census; nothing had to be fixed for it).

## Failures by cause

| Cause | Programs before | after |
|---|---:|---:|
| Translator: unsupported opcode or feature | 0 | 0 |
| Resource tracking, I/O raising, structuring | 0 | 0 |
| DXIL validator error | 0 | 0 |
| Pipeline creation with a stand-in partner | 0 | 0 |
| Wrong semantics found by a test (see "Fixed"); title programs it changes | 0 | 0 |

The title's own pipelines (`warm`, 21 processes, no retries,
`VICTORY_WARM_RETRIES=0`):

| Cause | Pipelines per 10,000 | Made alone afterwards |
|---|---:|---|
| Driver's compiler crash (amdxc64.dll access violation) | 4 to 14 | every one (83 tried, 2-3 times each) |
| Refused by the host in a busy process (`E_OUTOFMEMORY`, `DXGI_ERROR_DEVICE_REMOVED`) | 39 to 60 | every one (10 tried) |
| Refused when made alone | 0 | |

The crashes are no DXIL pattern: all happen on the thread making pipelines,
inside `CreateGraphicsPipelineState`/`CreateComputePipelineState`, at
amdxc64.dll+0x361f7fb (reading the first byte of a page past some buffer) or
+0x361f981/+0x361f97d (reading a wild address), within the first 25 pipelines of
a process (about 5 % of the processes started). A 3 s pause after the device is
made moved them along with it; 4 KiB of readable zeros after the DXIL handed
over did not stop them; the same pipelines made alone, or 315 processes started
together on pipelines already in the driver's cache, or 80 started while 11
others compiled new ones, never crashed. The user's last full warm listed 71
such pipelines (fingerprint 349ad422) and the one before 58 (e9cc66c4): all 71
make alone with the current build. Warm's retries (`VICTORY_WARM_RETRIES=2`)
already keep them off `warm-bad.txt`; `VICTORY_WARM_FAULTS=<file>` records each
crash for a later look.

The refusals were written down as made, so no warm made them again and runs
compiled them at their first draw; warm now makes such a pipeline again alone
(commit "Warm: a pipeline the host refuses...").

## Instruction coverage

`victory shader-info --ops` over shaders.rpf: 26,698 programs, 44.4 M
instructions, 5,096 opcode signatures. The translator's tests
(`VICTORY_TEST_OPS`) lower 567 of them by exact signature, 71 % of the uses;
with register, literal and inline-constant operand kinds merged (they do not
change what an instruction computes outside 16-bit and packed operations)
92.5 % of the uses. Of the 392 opcodes the title uses, those no test lowers
are mostly memory operations (buffer and typed-buffer loads, LDS, atomics,
gathers) and control (`s_cbranch_vccz`, `s_getpc_b64`/`s_setpc_b64`), plus
`v_writelane_b32` (30,000 uses in 1,173 programs), which is how the bug below
was found.

## Fixed

- `v_writelane_b32` wrote the lane it names only when that lane was inside
  EXEC, and compared the whole select with the lane number; the hardware
  ignores EXEC and reads the select's low 5 (wave32) or 6 (wave64) bits. New
  ISA cases (lanes inside and outside EXEC, a select past the wave) and
  `v_readlane_b32` cases (which already passed). No program of the title is
  translated differently (its uses are spills the translator keeps in
  registers, or run where every lane is in EXEC, with a lane in range), so the
  translator version stays 6.

## Checked and found right

Spot-checks of the programs behind decals (1,491 programs whose names mention
decals: 734 pixel, 639 mesh, 72 compute, 46 vertex) and vehicle paint (542:
452 pixel, 85 compute): the clustered-decal pixel program's per-tile loop over
decal bits (`s_ff1`, a per-lane blend region re-entered through `exec`
restores), its five MRT exports (all four channels each, raw 32-bit through
the export patch's 32_ABGR variant; blend and write masks are the pipeline's),
derivative pairs taken with quad `ds_swizzle` (read through quad operations),
`image_sample` with implicit and explicit gradients (ISA order dx/dh, dy/dh
then dv: the host's ddx then ddy), comparison samples (reference after offset
and bias), gathers at a level (four loads), cube faces, `SV_Position.w` (the
hardware's W, as D3D's), the front face (every use of 79 sampled pixel
programs tests it against 0), f16 interpolation (`v_interp_p1ll_f16`/`p2_f16`,
packed halves) and the MODE rounding around 16-bit code. No translation error
was found there that would make panels black or decals wrong; the causes of
those are more likely outside the translator (streaming, the host's states,
textures not yet resident).

Known approximations still in the translator (each marked `shortcut:` in
`emit/lower.rs`): implicit-gradient samples in compute read level 0 unless
`VICTORY_CS_DERIVATIVES=1`; a quad read inside a branch from a lane that left
it reads what the host gives (the console reads the stale register); DPP from
a lane outside EXEC reads its value where the hardware (FI=0) treats it as
invalid; cube arrays are taken as cubes; d16 image results as floats.
