# Memory and stacks

Entry points for the staged images' memory layout, placement and stack
contracts; details live with their owners.

## Regions

The [shared layout](../chips/family/platform/layout/README.md) defines the
regions; their addresses and sizes are the
[chip facts](../tools/chip/facts/README.md): the chip layer's internal
SRAM, flash window and retained memory with each region's attributes, the
module's PSRAM, `runtime-psram` after the family's bootstrap probe page, what
the boot chain keeps and what the ROM of the chip's revision uses of the
internal SRAM. Stage two owns the whole internal SRAM, the ROM's boot stacks
and data included: it calls no ROM function, and its entry leaves the
bootstrap's stack before it touches SRAM. The bootstrap's SRAM is the internal
SRAM below the boot chain's reserve, clear of the ROM's data. The
[S31 layout crate](../chips/esp32s31/platform/layout/src/lib.rs) generates its
`LAYOUT` from those facts at build time; `cargo registers generate`
renders the linker scripts from the same facts and the family's link rows
([`runtime.x`](../chips/esp32s31/platform/layout/linker/runtime.x),
[`bootstrap.x`](../chips/esp32s31/platform/layout/linker/bootstrap.x)),
and the host checks read them too.

| Region | Current use and source |
| --- | --- |
| SRAM | The complete bootstrap code and ordinary constants; runtime strict and hot code, interrupt stacks, critical state and DMA storage: [runtime sections](../chips/esp32s31/platform/layout/linker/runtime.x). |
| PSRAM | Ordinary runtime code and data, and the per-hart task stacks where the chip's `[memory] stacks` names `psram` (the S31's): [runtime sections](../chips/esp32s31/platform/layout/linker/runtime.x). |
| Flash XIP | Explicit bootstrap metadata, stage-two payload and tuning-reference data: [bootstrap sections](../chips/esp32s31/platform/layout/linker/bootstrap.x). |
| ROM | Chip routines available to the images: the [S31 ROM facts](../chips/esp32s31/facts/rom-rev0.toml) name them, and the module's part ([`module.x`](../chips/esp32s31/platform/layout/linker/modules/esp32-s31-wroom/module.x)) declares them. |
| RTC retained | Reset-retained records in `.retained.records`, below the boot's stage word; the stage word (`.retained.boot_stage`, [`boot_stage`](../chips/family/platform/layout/src/boot_stage.rs)) is the last word below the reserved tail, written by the bootstrap until it hands off and by the runtime once it has entered: [runtime sections](../chips/esp32s31/platform/layout/linker/runtime.x). |

## Code placement

- The image linker selects strict code by analysis and places its input
  sections in SRAM, after `.isr.text`, and the input sections of the
  data that the strict code of hardware handlers and of the terminal path
  reaches, after the read-only `.critical.rodata`, after `.critical.data`
  and after `.critical.bss`, each selected from its file in the link's
  part `link.x`: [execution in the
  architecture](architecture.md#execution) and [image checks](../tools/image/checks/README.md).
- Hot code is said at the function: [`#[hot(N)]`](../portable/hot/src/lib.rs),
  N from 1 (1 is the best gain a byte), gives the function a section of
  its own, `.hot.<N>.text.*`, and keeps it from being inlined. It says
  nothing of memory. An image names the highest level it takes,
  `[package.metadata.open-radio] hot = N` (absent, none); the image linker
  writes the image's part `image.x` from it, which gives each level taken
  an output section `.hot.<N>.text` in SRAM, and the levels not taken fall into
  `.text` ([runtime sections](../chips/esp32s31/platform/layout/linker/runtime.x)).
  The sizes report gives each level's bytes as its section's; the linker's
  limit of the SRAM holds them. Nothing is selected by name from a file.
  Today the S31 PHY's engine poll is level 1, and every image that links
  the PHY takes it.
- The staged platform uses `.trap`, `.rwtext` and
  `.flash.critical.text` conventions collected by the
  [runtime linker script](../chips/esp32s31/platform/layout/linker/runtime.x).

## Data placement

- `placed_static!` selects SRAM sections `.critical.data`, `.isr.rodata`
  and `.dma.data`: [placement rustdoc](../chips/family/platform/runtime/src/placement.rs).
- `retained_static!` places reset-retained RTC records with a claim in
  zeroed SRAM: [placement rustdoc](../chips/family/platform/runtime/src/placement.rs)
  and [retained storage](../portable/memory/src/retained.rs).
- `zeroed_static!` provides an all-zero initializer for statics in regions
  the boot clears: [zeroed storage rustdoc](../portable/memory/src/zeroed.rs)
  in [`oer-portable-memory`](../portable/memory/src/lib.rs).
- Executor running-context storage has one slot for each facts-defined hart.
  Executor identities remain global software-source identities; their packed
  assignment/poll words derive hart-bit width and the unassigned sentinel
  from `HARTS`, retaining the timestamp wrap bound in const checks.
  Each executor publishes its composition's immutable urgent-source list before
  polling; the source type comes from its doorbell constructor, through a
  copyable zero-sized observation. Its list reference stays in zeroed critical
  SRAM through `zeroed_static!`; `OnceValue` derives its unpublished zero
  representation independently of its payload. The runtime's
  zero-sized hart token survives interrupt enable while stack-install authority
  is consumed. Each executor's tasks and wakers stay on its own hart;
  boot-smoke runs an interrupt-mode executor on hart 1, with its own timer.
  Statics that two harts share (a cross-hart signal's facts word, the
  in-place request slot, the liveness seat, a secondary hart's launch
  mailbox, the executor binding's storage of lines and counter latch, the
  executors' interrupt-mode flags, and the time driver's assignments and
  published deadlines) sit in critical SRAM (`placed_static!`,
  `secondary_entry!`), and so do per-executor or per-comparator arrays
  whose neighbouring entries contexts of different harts write (the
  executors' current tasks, the time driver's slots and fired flags).

Memory shared with hardware has its own layout, placement and ownership
contracts: [Hardware memory](hardware-memory.md).

## Stacks

- **Every image accounts for every hart** in the chip facts' `[interrupts] harts`.
  Each hart has a task stack and an interrupt stack. The policy
  (`[core.N.stack]`, `[core.N.interrupt_stack]`) declares both used
  or both `unused = true`, or, for a secondary hart, both a launch template
  (`launch = "declared"`): the hart runs only in an image that declares it
  in `[package.metadata.open-radio] harts`, and is unused in every other.
  Unused ranges link zero bytes; the image gate rejects linked starters,
  routes or storage that would use them. The bootstrap contains every
  secondary hart: it stalls them, gates their clocks, holds their resets and
  clears their ROM boot addresses
  ([secondary boot](../chips/esp32s31/facts/README.md#secondary-hart-launch-and-containment)),
  and opens a declared hart's instruction bus after it published the
  runtime's code, with the ROM's suspension and resumption of that hart's
  instruction cache: the data cache keeps running and keeps the PSRAM lines
  the bootstrap wrote. A declared hart starts during boot, before any executor,
  through its generated entry, which installs its own task stack and
  calls the image's root for the hart (`secondary_entry!`); the boot hart's
  staged entries admit only the boot hart. A secondary hart's task root,
  interrupt handlers and exception root have complete stack bounds, and its
  interrupt stack is sized by the image linker like the boot hart's. The runtime's critical section masks only its
  executing hart and takes no cross-hart lock
  ([critical-section rustdoc](../chips/family/platform/runtime/src/critical.rs)).
  The staged build/run check confines linked critical-section entry points to
  the hart roots declared through `[package.metadata.open-radio] critical-section-hart`;
  a secondary hart's roots must not reach it.
- The runtime's script places the stacks from the same hart geometry as
  the vectors ([`runtime.x`](../chips/esp32s31/platform/layout/linker/runtime.x)):
  each interrupt stack in SRAM and each task stack in
  the region the chip's `[memory] stacks` names: `psram` after the
  runtime's uninitialized PSRAM, with BSS after the task ranges, or `sram`
  after the DMA memory. It asserts exact sizes, memory ranges, alignment and
  guards, and for each hart that its interrupt stack lies below its task
  stack, which the trap entries' unsigned comparison of the two stack
  pointers needs. A misspelled region, one the chip does not map and one the
  generator cannot place the task stacks in are refused where the facts are
  read. Runtime linker-marker tables are generated and indexed by hart;
  the sizes and guards of an image's stacks are its link's part `link.x`;
  empty ranges contribute no allocation.
- A task stack and an interrupt stack follow one rule of size: a proven
  bound sizes the stack, `align16(ceil(bound * (100 + margin) / 100))`, the
  margin the image's (`stack-margin-percent`, zero included) or else the
  stack policy's (10%); a stack whose bound is not proven takes the size
  its image declares (`stack`, `isr-stack`); neither, or both, fails
  the link. The first link places the policy's analysis placeholders; the
  second places the sized stacks. A task stack's guard (the policy's
  `stack_guard_bytes`, placed unless the image declines it with
  `stack-guard = "declined"`) lies below its bottom, aligned to its
  size, and trigger 0 watches it. The runtime's stack painting is the
  stand's report of what a workload used against the proven bound, not a
  gate. The stage-two header's used-hart word names every hart with a task
  stack, and the image gate holds it to the policy. See the
  [image linker](../tools/image/linker/README.md).
- The staged runtime exports `_runtime_exception_frames` from its trap policy.
  The IRQ bound adds that many complete exception entry/handler bounds above
  the per-level interrupt sum. Its reset gate permits one platform reset attempt;
  with intact SRAM/entry/local mask code, capture, a stop/hook fault and a reset
  fault need at most three copies. Stack allocation and the existing margin
  include those copies; a fault before a complete frame remains outside the
  software guarantee. The FPU remains disabled throughout the trap closure.
- The image linker sizes each used hart's IRQ stack to
  `align16(ceil(bound * (100 + margin) / 100)) + guard`, the margin the
  image's (`stack-margin-percent`, zero included) or else the stack
  policy's (10%). A hart whose bound is not proven takes the size its image
  declares (`isr-stack`) plus its guard; neither, or both, fails the build.
  No maximum limits a stack: the SRAM does. The guard is the stack policy's,
  placed unless the image declines it (`isr-stack-guard = "declined"`), hart
  0's stack rounded to hart 1's placed guard. The second link is final: its bound
  must equal the first link's, and a proven bound plus margin must fit the
  allocation minus the guard. Guard frame coverage, unknown frames and guard
  storage are reported, never gates. See the
  [image linker](../tools/image/linker/README.md).
- Stack roots, storage, the margin, the guards and the analysis
  placeholders are policy inputs:
  [S31 policy](../chips/esp32s31/facts/stack.toml).
- Static bounds and their assumptions are described in [execution in the
  architecture](architecture.md#execution) and the
  [RV32 stack analyzer](../tools/image/stack/README.md).

## Panic

The panic handler records a bounded RTC record without formatting and
resets the chip: [panic rustdoc](../chips/family/platform/runtime/src/panic.rs).

## Checks and reports

- `placement`, `stack` and `interrupts` check the image contracts;
  `Product` and `Diagnostic` select interrupt acceptance policies:
  [pipeline contract](../tools/image/build/README.md#contract) and
  [Gates](../tools/image/build/README.md#gates).
- `interrupt-stack.txt`, `interrupt-placement.txt` and
  `strict-placement.toml` record bounds, placement and the link fingerprint:
  [bundle contents](../tools/image/bundle/README.md).
- Image builds emit compiler frame records with `-Z emit-stack-sizes` and
  take `move-size-limit` from the stack policy as a warning threshold;
  frame sizes and image panic budgets are reports, while proven stack bounds
  and placement remain gates:
  [compiler flags in Gates](../tools/image/build/README.md#gates).
