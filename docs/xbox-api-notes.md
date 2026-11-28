# Xbox API notes: an audit against the GDK

This audit compares our emulation with the Microsoft GDK the user installed
(261000: `xbox\include\gen9\d3d12_xs.h`, `xg_xs.h`, `dstorage_xs.h`,
`mf_x\xdspaudio.h`, `shapexmacontext.h`, `acphal.h`, and the docs shipped in
`documentation\GDKDocumentationMarkdown.zip`). The SDK was used only as a
reference. Everything here is in our own words. No SDK header, struct or doc
text is copied into the repo, and no SDK binary is linked or shipped.

One local experiment fixed the DSP's impulse response format: the SDK's
`TransformImpulseResponseTool.exe` was run on WAV files of known impulses
made for the purpose, and its output was read back.

Findings are ranked by likely impact on what the user sees or hears. Each
one says whether it is **fixed** (commit and switch) or **open**.

## Ranked findings

### 1. Fixed: convolution streams were silent (reverb, TV and phone speakers)

- **Where:** `crates/victory-hle/src/modules/dsp.rs` and `dsp/convolve.rs`.
- **What the logs showed:** every activation logged "impulse response layout
  not recognised; this convolution stays silent ... finite=false" (72 times
  in the last logs). That silenced everything routed through a submix's
  convolution effect.
- **Cause, part 1: wrong partition size.** We expected partitions of `P + 1`
  bins. The header defines a response block as `P` complex values (half the
  float count, divided by the block frame count).
- **Cause, part 2: the NaN.** The title's responses end in a reduction table
  block whose first word is `0xFFFFACE1`. As a float that is a NaN, so the
  whole response read as "not finite".
- **Fix:** responses are read as the DSP's blocks; see "XDSP convolution" below
  for the exact format. Each block repeats the previous partition, so the taps
  are recovered exactly, and the left-out Nyquist bin is solved from the
  repeat. The taps are then convolved as before.
  - Checked against the tool's real output: taps came back to 1e-7, with a
    reduction table present.
- **Also fixed from the header contract:**
  - **Stereo response length.** With a stereo response (option 8) the
    response length is per channel, channels one after the other. We read
    only half.
  - **The two command scales.** `beginScale` and `endScale` are a linear ramp
    over the block's frames, applied to every channel. We applied them as one
    gain per channel, so a fade silenced or boosted one side.
  - **Interleaving.** Stereo blocks are interleaved unless the stream was
    activated with option 2 (deinterleaved). We always assumed
    deinterleaved.
  - **Unrecognised responses.** A response we cannot read now passes its sound
    through unchanged instead of silencing the submix.
- **Switch:** `VICTORY_DSP_CONVOLUTION`.
  - `auto` (the default) reads blocks, then falls back to a guess, then to dry.
  - `samples` treats the response as plain taps.
  - `dry` passes the sound through.
  - `0` restores the old silence.
- **Not emulated:**
  - The reduction table, which is a hardware speed trade. The hardware may
    skip high bins of late blocks; we always convolve the full response,
    which is slightly brighter.
  - `XDspSubmitCommandWithEnvelope` (per-block gains). The title does not
    import it.

### 2. Fixed: command queue slot 0xb8 (`SuspendX`) returned E_NOTIMPL

- **Where:** `crates/victory-gpu/src/queue.rs`.
- **What:** the game logs `method not implemented object="command queue"
  slot=0xb8 caller=+0x24900a5` once per session. In the gen9 header's queue
  table, 0xb8 is `SuspendX(flags)`, the PLM suspend hook.
  - On the console it drains the queue, saves GPU state and drops the frame
    schedule before the title acknowledges a suspend.
  - No D3D call is allowed until `ResumeX` (0xc0).
  - After resuming, the title schedules its frames again.
  - Returning E_NOTIMPL can make the title treat the suspend as failed.
- **Fix:** `SuspendX` and `ResumeX` return S_OK and log.
  `VICTORY_QUEUE_SUSPEND=0` makes both answer E_NOTIMPL again. Also added, by
  their header slots:
  - `SignalX(fence, value, flush)` (0xc8).
  - `GetClockCalibration` (0x98).
  - Kickoff and TLB invalidation as no-ops (0xd0, 0xd8).
  - `WaitX(fence, value, sync)` (0x128).
  - The newer layout's two marker inserts (0x70, 0x78).
- **Table length:** the table was 36 slots long. The header has 38, so
  `WaitX` would have jumped past the table. It is now 44.
- **Still missing, never called:**
  - Tile mappings (0x40, 0x48).
  - PIX capture (0xa0 to 0xb0).
  - `CopyPageMappingsX` (0xe8) and `ClearPageMappingsX` (0xf0). Only the batch
    form is used. These belong with the page-table redesign.
  - HDR tone mapper (0x108) and live debugging (0x120).

### 3. Fixed: pipeline streams stopped at the console's own subobjects

- **Where:** `crates/victory-gpu/src/pipeline.rs`.
- **What:** subobject types 25 to 29 are pixel shader options, depth stencil
  options, graphics shader limits, tessellation parameters and compute
  shader limits. They had no size, so a stream holding one dropped every
  subobject after it: shaders, formats, rasterizer, depth.
- **Fix:** sized from the header. Each subobject is the type followed by
  4-byte-aligned data, padded to 8 bytes: 40, 32, 64, 16 and 32 bytes.
- **Not seen:** the logs never showed the "unknown size" warning, so this is
  latent for this title.
- **Open:** the depth stencil options carry back-face stencil read/write
  masks, back-face references and a back-face disable flag. We do not
  forward them.
- **Open:** types 100 to 102 (depth stencil 2, rasterizer 1 and 2) have no
  struct in this header.

### 4. Fixed: the console's PRESENT state reached the host

- **Where:** `crates/victory-gpu/src/host.rs` (`pc_state`).
- **What:** on the console PRESENT is `0x100000`. On PC that bit is internal
  and PRESENT is 0. Barriers and initial states named an invalid host state.
- **Fix:** the bit is dropped, which leaves the host's PRESENT (0).

### 5. Fixed: `Wait32BitValueX` ignored its mask

- **Where:** `crates/victory-gpu/src/list.rs` and `list/thin.rs`.
- **What:** the header signature is (address, comparison, u32 reference,
  u32 mask, flags). The mask was never read. A wait on part of a shared word
  could be met early or never: a race or a hang.
- **Fix:** the value is compared under the mask. 64-bit waits have no mask.
  A mask of 0 compares all 32 bits: it would otherwise compare nothing, and
  a caller built for a layout without the mask would pass its flags there.
- **Switch:** `VICTORY_WAIT_MASK=0` compares all 32 bits as before. The first
  masked waits are logged.

### 6. Fixed, texture layouts: bank rotation, tiled resources and three formats

- **Where:** `crates/victory-formats/src/texture.rs` (`layout_mode`, `format`),
  `crates/victory-gpu/src/resource.rs` and `crates/victory-hle/src/modules/xg.rs`.
- **Bank rotation.** A layout value is `0x100 | mode`, with an optional bank
  rotation in bits 12 to 15 (the mode mask is `0x11f`). Rotated values were
  refused, so the footprint fell back to a packed guess and the XG computer
  returned E_INVALIDARG.
  - The rotation only moves slice bases while bound as a render target, so it
    is ignored.
- **Layout 2 (64 KiB undefined swizzle).** This is how a title marks a reserved
  or tiled resource. Its default mode is 64 KiB display (64KB_D) according
  to the texture layouts doc. Now mapped, also in `XGSuggestSwizzleMode`.
- **Formats.** R10G10B10_SNORM_A2_UNORM (189), R4G4_UNORM (190) and
  R24G8_UNORM (191) now have element sizes.
  - **Open:** they still have no host format.

### 7. Fixed: unbounded sampler heaps (heap type 4) were refused

- **Where:** `crates/victory-gpu/src/descriptor.rs`.
- **What:** this is the console-only sampler heap with no size limit and
  table border colours. Creating one failed with E_INVALIDARG.
- **Fix:** it is now created as a plain sampler heap, with 16-byte
  descriptors.
- **Not seen:** the title has not been seen to create one.

### 8. Open, high impact: XOR swizzle modes are not addressed

- **Where:** `crates/victory-formats/src/texture.rs`.
- **What:** every mode from 16 up (`*_X`, `*_T`) has no pattern, so these all
  give up or return Unsupported:
  - `offset()`, `tile()` and `detile()`;
  - `gpu/texture.rs` ("texture contents in an XOR mode not uploaded");
  - texback ("a texture copied back could not be tiled e=Unsupported", 6
    times in the last logs);
  - the XG `CopyInto`/`CopyFrom` calls.
- **Which textures use them:** according to the layouts doc, 64KB_R_X is the
  default for render targets *and UAVs*, and 64KB_Z_X is the only depth mode.
  64KB_S_X, 64KB_D_X, 4KB_S_X and 64KB_S_T are legal for ordinary and 3D
  textures.
- **Likely symptoms:** black textures the title fills itself in an XOR mode
  (UAV-written and video textures), and failed copy-backs.
- **Why it stays open:** the XOR equations depend on pipe and packer counts,
  which differ between Series X and S (`XG_HARDWARE_VERSION`). The SDK does
  not give them.
- **Ways forward:**
  - (a) Address XOR modes with their non-XOR pattern. That makes our own
    tiler, texback and XG agree with each other, but it is wrong for data
    swizzled offline.
  - (b) Port addrlib's GFX10 RB+ XOR patterns and calibrate the pipe and
    packer counts against a pre-swizzled XOR asset.
- **Note:** sizes and mip placement are the same for XOR and non-XOR modes,
  so footprints are already right.

### 9. Open: smaller D3D12.X gaps

- `OMSetSampleMaskX(u64 quad mask)` is list slot 0x470 (newer layout). It is
  ignored today. When all four 16-bit lanes are equal, it could set the
  pipeline's sample mask.
- The buffer view flag `STRIDED_TYPED` (0x2) is forwarded to PC, which has no
  such flag. With it, the element fields are byte offsets.
- The RTV descriptor is 112 bytes on the console; we report 128. This is
  self-consistent while descriptor creation goes through our table (device
  byte 0x18).
- Command list type 16 (DMA) has its own 34-slot table. We hand every list
  type the graphics table. This only matters if the title creates DMA lists.
- Indirect arguments: only single-argument signatures of types 0, 1, 2, 10
  and 105 run. The Xbox types 100 to 109 and multi-argument signatures are
  skipped.
- Enhanced barrier layouts: the console has PRESENT = 31 and a
  queue-accessible generic read = 32. PC numbers them 0 and 31. Layouts are
  not forwarded today.
- Unimplemented list methods, none in the logs: ClearState, CopyTiles,
  ExecuteBundle, SetPredication, SO targets, ClearUAV uint/float,
  DiscardResource, FillMemoryWith{32,64,128}BitValueX, DrawIndexedX,
  RSSetDepthBiasX, OMSetDepthBounds, WriteBufferImmediate,
  RSSetShadingRateX, ResourceBarrierX.
- Unimplemented device methods, none in the logs: CreateReservedResource,
  GetResourceTiling, CreatePlacedResourceX, CreatePlacedResource1 and 2,
  CreateSampler2. Also `GetSamplerBorderColorTableX` on descriptor heaps,
  which returns a struct, so the E_NOTIMPL stub would hand back garbage.
- DirectStorage queues: `EnqueueSignal` (0x28, a D3D12 fence signalled in
  completion order) and `CancelRequestsWithTag` (0x38) are not implemented;
  the title has not been seen to call them. The table now reaches 0x68
  (the newer interfaces' event set and second query), so such a call logs.

### 10. Fixed: XG texture computer slots

- **Where:** `crates/victory-hle/src/modules/xg.rs`.
- **What:** the table had 13 slots where the header has 14 (the swizzle
  pattern query at 0x68), and the size, base alignment and mip offset slots
  (0x18 to 0x28), which return 64-bit values, answered a 32-bit E_NOTIMPL,
  so a caller would have read a garbage size. The tiled resource query
  (0x60) returns a bool.
- **Fix:** size, alignment and mip offset (the layout's, plus its plane's)
  are answered from the layout; the tiled query says whether the layout is
  the 64 KiB undefined one; 0x68 logs. The title has not been seen to call
  any of them.

## Checked and matching

- **Vtables.**
  - Device: base table plus Device1 to 11; 0x3e0 to 0x3f0 are Device9,
    0x3f8 to 0x408 Device10, 0x410 to 0x450 Device11.
  - Graphics list, newer layout: 146 slots, plus Barrier 0x490 and the CL8
    slots.
  - Fence, resource, heap, descriptor heap and allocator.
  - Our "newer" queue and list layout is exactly this header's.
- **Structs.**
  - Resource desc 56 bytes, resource desc 1 72 bytes, heap desc 48, heap
    properties 20.
  - SRV/UAV descs 40 bytes; the Xbox SRV/UAV descs are 64 bytes with the
    address at +0x28.
  - CBV 16, RTV/DSV 24, sampler 52, Xbox sampler 108 bytes.
  - Root signature 1.0 and 1.1 with console flags `0xff000000`. The header
    has no 1.2.
  - Command signature 24 and argument desc 16 bytes.
  - Barrier, group, buffer and texture structs: 32, 16, 40 and 64 bytes.
  - Page mapping range and batch, present plane (72 bytes), queue descs,
    query heap desc.
- **Pipeline subobjects:** 0 to 24, with the console's AS and MS at 23 and
  24.
- **Texture layout maths (non-XOR):**
  - Mip order with the tail at offset 0 and tail mips 256-byte aligned.
  - Arrays as whole mip chains; 256-byte linear pitch.
  - BC element sizes; thick vs thin 3D; MSAA block shrink.
  - XG output struct sizes (0x70, 0x6c8, 0x1b40).
  - Default modes: 4KB_S for ordinary textures, 64KB_Z_X for depth,
    64KB_R_X for render targets.
- **Audio.**
  - SHAPE XMA context: every bit field matches `shapexmacontext.h`.
  - ACP command numbers: the title sends 2, 5, 7 and 18 (register messages,
    enable XMA, disable XMA, advance XMA read). All are handled.
  - `XDspCommand` is 32 bytes and `XDspActivationParameters` is packed with
    the pointer at +20.
- **DirectStorage request.**
  - Option bits: zlib bit 0, BCPack 1 to 4, swizzle 5 to 20, physical-page
    destination 21, memory source 22, physical-page source 23.
  - Request field order and the physical-page destination union (page array,
    then a 16-bit offset into the first page).

## XDSP convolution: the impulse response format

The format was found by running the SDK tool on known impulses. It matches
the header's arithmetic.

- **Overall shape.** For a stream of `P`-frame blocks (512 or 1024), a
  response is per channel, one channel after the other for a stereo
  response. Each channel is a run of blocks of `P` complex values: real then
  imaginary, `2P` floats.
- **What a block holds.** Block `k` holds bins `0..P` of the unnormalised
  `2P`-point FFT, with an `e^{-i}` forward kernel, of the taps from
  `(k-1)P` to `(k+1)P`: the previous partition followed by this one. Taps
  before 0 are zero.
- **Missing bins.**
  - The Nyquist bin is omitted.
  - Bin 0's imaginary slot is 0.
  - A unit impulse at tap 0 gives block 0 = (+1, -1, +1, ...) and block 1 =
    all +1.
- **Block count.** A response of `S` partitions has `S + 2` blocks. The last
  one is zero.
- **Reduction table.** When the tool's quality option is used, one more
  block follows: the reduction table.
  - It starts with the word `0xFFFFACE1`.
  - Up to 15 pairs of 16-bit values follow: a cut-off in bins and a block
    index from which it applies.
  - The rest of the block is zero.
- **The length field.** `impulseResponseLengthInFloats` counts one channel,
  table included.
- **Command scales.** `out[i] *= begin + i * (end - begin) / P`, for each
  channel. A ramp from 1 to 1 is the identity.
- **Completion.** A status block's second word is the last completed
  sequence and its fourth word the error. Commands may finish late on the
  hardware; ours finish at submit.

## DirectStorage: ordering and visibility contract

Distilled from `dstorage_xs.h` and the DirectStorage overview and white
paper. Written for the page-mapping redesign (`VICTORY_SOFT_PAGES`).

1. **Start order is not guaranteed.** Requests on a queue may start, and
   finish, in any order. The runtime promises nothing about when a request
   begins.
   - So no request may depend on another pending one: A's destination may be
     B's source only if B was enqueued after A completed.
   - An emulation may run requests in parallel and in any order.
2. **Completion notifications are FIFO.** These are status array entries,
   fence signals and event sets.
   - A notification fires only when every request enqueued before it on the
     same queue has finished.
   - When it fires, all their destination bytes are fully written and visible
     to the CPU, and to the GPU through the fence.
   - Notifications are tied to their position in the queue, not to Submit
     calls.
   - A status entry reports the first failure, in enqueue order, among the
     requests since the previous status entry. If any of them is still
     pending it reads E_PENDING.
   - Enqueuing a status entry resets it to pending. A fence keeps its value
     until the signal.
3. **Queues are independent.**
   - Ordering holds within one queue only. Two queues, including the file and
     memory source types, run fully in parallel.
   - Priorities are weighted round-robin, about 100:10:1 between levels.
4. **Submission.**
   - Requests wait in the queue until `Submit`, or until the unsubmitted
     entries fill half the queue's capacity, which auto-submits.
   - Every Enqueue method can trigger that auto-submit. Queue options can
     disable it.
   - On the console, results arrive at a hardware heartbeat, up to about 8 ms
     later.
5. **Destinations are written in place.**
   - The hardware writes straight into the title's buffer, and decompression
     may run in place.
   - With "destination is physical pages" (bit 21), the destination is an
     array of 64 KiB page numbers plus a byte offset into the first page. The
     write goes to those physical pages, wherever they are mapped, or even if
     they are not mapped at all.
   - **For page mapping:** every virtual alias of those pages must show the
     data. That includes CPU views, GPU views, and mappings made after the
     write.
   - A source can also be physical pages (bit 23).
6. **Size limits.** A request's destination may be up to 32 MiB. Above that,
   up to 1 GiB counting source plus destination, but buffers over 32 MiB must
   use 64 KiB or 2 MiB pages.
7. **Cancellation is best effort.**
   - `CancelRequestsWithTag(mask, value)` matches `(tag & mask) == value`.
   - A cancelled request may still write some or all of its destination, and
     it completes as a success.
   - The title must wait for a later notification before reusing the
     buffers.
   - Requests enqueued after the cancel call are not affected.
8. **Closing.**
   - Closing a file blocks until its outstanding I/O is done.
   - Closing a queue stops all further completions, even of requests already
     submitted.
9. **Swizzle modes 1 to 4.** These interleave the output in 4/8/12/24 KiB
   chunk patterns, a memory channel interleave. Requests that use them fail
   here (`dstorage.rs`); the title's packages do not use them.

## XMem physical pages and GPU page mapping: the contract

Distilled from the XMem and D3D12.X docs. Written for the page-mapping
redesign.

1. **Reservations.** Physical pages are mapped only into reservations made by
   `XMemVirtualAlloc` with `MEM_RESERVE`, `MEM_64K_PAGES` or `MEM_2MB_PAGES`,
   and `XMEM_MAPPABLE`.
   - `XMEM_GRAPHICS` makes committed memory part of the GPU page tables.
   - One map call must stay inside one reservation. Adjacent reservations
     are separate as far as the OS is concerned, and a call spanning two is
     undefined.
2. **`XMemMapPhysicalPages(va, n, pages)`.**
   - **Remapping.** Pages already mapped in the range are first unmapped,
     then the new ones are mapped. A null page array unmaps and keeps the
     reservation.
   - **Aliases.** The same physical page may be mapped at several addresses,
     and all mappings must use the same cache attributes. Writes through
     one alias are the same bytes as through another: they are one
     physical page, not copies.
   - **Page sizes.** 2 MiB reservations take only the first page of each
     32-page cluster, allocated with `XMEM_2MB_CLUSTERS`.
3. **`XMemMapPhysicalPagesScatter(vas, n, pages)`.** Maps page `i` at address
   `i` (64 KiB reservations only).
   - A null array unmaps all of them.
   - A null entry unmaps that one address.
4. **`XMemAllocatePhysicalPages`.**
   - Returns 64 KiB page numbers, possibly fewer than asked.
   - The numbers are opaque to the title.
   - With `XMEM_2MB_CLUSTERS`, pages come in aligned runs of 32.
5. **GPU page tables are separate from the CPU's.**
   - `CopyPageMappingsX`, `CopyPageMappingsBatchX` and `ClearPageMappingsX`
     run on a graphics or DMA queue, at that point on the GPU timeline, and
     change only the GPU page tables. The CPU still sees what `XMem*`
     mapped.
   - The source pages come from a "page pool": a GPU range already mapped
     with system memory (or ESRAM on Xbox One), registered once with
     `RegisterPagePoolX`, which pins those pages.
   - The title must keep the pool mapped as long as copied mappings are in
     use. There is no reference counting.
6. **Ordering of a page-mapping copy.**
   - The GPU pipeline is idled before the update.
   - The update itself is ordered with the queue's other work.
   - The GPU TLBs are flushed after it.
   - So work submitted earlier on that queue sees the old mappings, and work
     after it sees the new ones.
   - Flag `NO_HAZARD` (1) skips the idle: the title promises nothing in
     flight uses the range.
   - Flag `2MB_PAGES` (2) maps 2 MiB GPU pages.
   - Other queues are ordered only through fences.
7. **Range types.**
   - Type 0 maps pool pages `start..start+count` in increasing order.
   - Type 1 maps the same pool page `count` times.
   - Type 2 maps null pages, which read as zero and drop writes on the GPU.
   - Type 3 skips: the destination does not advance and nothing is
     touched.
   - A batch is a list of `(destination, ranges)` pairs sharing one pool.
   - `ClearPageMappingsX(dst, count, flags)` is one null range.
8. **What this means for an emulation that copies pages instead of aliasing
   them:**
   - **Writes reach every alias.** A write through any alias must reach
     every other alias before anything that is ordered after the write reads
     it. That covers CPU writes, GPU writes, DirectStorage writes to physical
     pages, and both directions.
   - **"Ordered after" means:** the same GPU queue after the write; a fence
     wait; a DirectStorage notification; or plain program order on the CPU
     thread.
   - **A GPU remap takes effect at its point on the queue,** not when the CPU
     calls it. A soft page table therefore has to apply GPU remaps in queue
     order. It must keep the CPU's view, which `XMem*` set, apart from the
     GPU's, which the queue copies set.

## What to test

- **Sound.** Reverb in interiors and tunnels, and TV, radio and phone
  speakers in the world.
  - The log should now say "audio DSP convolution stream ...
    layout=Some(Blocks) blocks=Some((n, true, ~0)) what="convolved"" for each
    activation.
  - It should no longer log "not recognised".
  - `VICTORY_DSP_CONVOLUTION=dry` gives the unconvolved sound to compare.
  - `=0` gives the old silence.
  - Listen for overload or clicks. Stereo streams and fades changed too.
- **Suspend.** The once-per-session queue 0xb8 warning should be gone,
  replaced by "the title suspends a queue (SuspendX)". Check whether the
  title behaves differently at that point (it is the PLM suspend path).
  `VICTORY_QUEUE_SUSPEND=0` restores the old E_NOTIMPL to compare.
- **Masked waits.** Look for "a list waits for a memory value under a mask".
  If waits hang or the picture tears at the GPU's sync points, try
  `VICTORY_WAIT_MASK=0`.
- **Presentation and swap-chain textures.** Barriers to PRESENT no longer
  carry an invalid host bit. Look for fewer host debug-layer errors around
  present.
