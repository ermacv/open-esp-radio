# Espressif staged runtime

`oer-soc-espressif-family-platform-runtime` owns stage-two entry, SRAM initialization,
traps, vector tables, interrupt stacks and
retained panic/fatal reporting. Chip access uses the platform port selected
by the image's `entry!` parameter. Build-time chip facts generate the
vectors and stack symbols. The line entries, the vector
tables' constructor and the secondary entries are generated only for the harts the
image runs: the image pipeline passes its used-hart word as
`OPEN_RADIO_USED_HARTS` (absent, every hart of the chip), `_runtime_mtvt`
holds a table for each hart up to the highest of them, which `interrupt_table!` places
where the image declares its rows, and `launch` of a hart
the image does not declare does not compile.

`_runtime_start` initializes application data and SRAM interrupt/DMA sections,
selects the boot hart's PSRAM task stack and calls the image's `runtime_main`.

An image that declares a secondary hart brings it up in its start, before any
executor, with `secondary::launch` over the platform's `SecondaryStart`: the platform
releases the hart into its generated `_runtime_start_h<N>`, the boot hart
waits for ENTERED (`secondary-entered`), retires the boot word, lays the
hart's interrupt grant and the image's parts for it into the hart's
`Mailbox` by the one right to it, fences, publishes ACK and waits for READY
(`secondary-ready`)
under the image's deadline. It refuses what the hardware did not do and nothing else. The
entry (`entry.rs`, generated per secondary
from the facts) masks interrupts first, installs a stack-free fault stub,
checks PMP, programs the facts' PMA chain with read-back, installs `gp`, its
PSRAM task stack and the FPU and tail-calls `runtime_secondary_main_h<N>`,
the root the image declares with `secondary_entry!` beside its mailbox (in
SRAM). The root checks its hart, takes the mailbox once, mints the hart's one
`SecondaryHandoff`, installs the hart's interrupt stack and the common
exception path, reports READY and calls the image's hart main, which does not return. A
fault before READY stores its kind and observations; `LaunchFailure::reset`
records any failure (`SecondaryLaunch` or `SecondaryEarlyFault`) and resets.
Only an image that launches a hart links its entry.

The hart main makes the hart's own interrupt context:
`SecondaryHandoff::adopt` makes the hart's controller from its grant on the
hart itself (its CLIC is reachable only from it, `HW1_S31_CLIC_20261026`),
installs a router over it that silences the hart's bank and writes the hart's rows of the
table once, every line closed, and returns the hart's `Adopted<C, H>`. Like the boot
hart's, it lends the router with `Hart<H>`. `enable_interrupts` consumes it for a hart
whose executor never ends; `Adopted::enabled` enables the interrupts for one run and masks
them again, for a hart that rests between two. Each hart has
one grant, so one controller and one router.
`entry!` supplies that entry, the image's single panic handler and the common
CPU-exception handler. The image
passes the HAL reset root's unstarted runtime partition to `adoption::run`,
with its composition binding, the chip's arming of its watchdogs, its interrupt table and its
previous-fault reporter. The runner calls `oer-soc-espressif-family-boot::adoption::initialize`
for CPU-rate/clock adoption, core/debug installation, runtime watchdog
arming and interrupt-owner publication. Isolated verifiers call that same driver
without linking the runtime. The HAL split performs no startup effects.

The image's callback is lent the hardware after watchdog arming, before the
interrupt context. It reports raw causes for every hart and the image's retained
records by the early console writer (`EndLog`), which lies in the hardware with its clock
(`Binding::early`) and passes through to the program. Each is a line of the host link whose text
is in the program's ELF; what a panic said, and a reason's name, go as text, since the image that
wrote them may be another ([`diagnostics`](src/diagnostics.rs)). HIL also keeps the reset-cause
value snapshot for later boot evidence. The runner reports the runtime's named,
boot and CPU-exception records, then
installs the interrupt context. Only a successful arm/adopt path constructs
`adoption::Runtime`; its constructor and fields are private. `into_parts`
returns the projected hardware and interrupt context together.
HIL reports reset/retained evidence in that callback and emits its startup banner
and layout checks after successful adoption.
Adoption writes no CPU clock, PSRAM, cache or MMU register and repeats no cold boot.
It reads none of them back either: the bootstrap of the same image brought the CPU to its
profile, or ended the start. The HAL's `CycleCounter`, made of that profile's rate, counts
every settle of the image: it samples `mcycle` and rounds a limit up to whole cycles, so a
lower rate makes a settle longer and never shorter.

Adoption makes the boot hart's controller from its grant
(`adoption::Binding::controller`, on the boot hart), installs the SRAM
interrupt stack and vectors, silences sources, closes lines and writes the hart's rows of
the table through that controller. The returned `Adopted` lends its router and
affine hart token for executor setup. `enable_interrupts` reads back
nothing the adoption wrote: it consumes pre-admission authority and returns the router
with that same hart. [Interrupt-table](../../interrupt-table/README.md) owns
binding and the right to a handler's line.

Stage-two code and ordinary data use PSRAM, the task stacks the region the chip's
`[memory] stacks` names (the S31's: PSRAM). Interrupt entries,
hot code, critical state, DMA and interrupt stacks use internal SRAM; image
checks enforce placement.

In an image that links the HIL's agent (`cfg(stack_paint)`, which the image pipeline
sets) the start paints every word of every hart's two stacks before it stands on one of
them, and `stacks::depths` says how deep each was written since: it reads one word at a time
from the stack's bottom to the first that is not paint, with interrupts open. A depth is the least that
was used, so it can refute a proven bound and never make one. No other image paints a stack.

In an image of the class `profile` (`cfg(oer_profile)`) the interrupt entry of each row, right after it saved the
interrupted registers, stores the interrupted `ra` into its hart's word of
an SRAM record (`.critical.bss.interrupted_ra`, exported as
`_runtime_interrupted_ra`, whose aligned word stores the stack analysis'
entry check allows). `stacks::interrupted_ra` reads the current hart's
word: the `ra` of the code the most recent entry on this hart interrupted,
meaningful in a handler at the hart's highest bound level, such as a PC
sampler. Without the cfg the entries assemble unchanged and the record
does not exist.

The panic handler records bounded binary details in retained memory without
formatting. Interrupt-context records omit text and location metadata that
may be cached; task-context records can retain them. The image resets. A panic
inside this path finds the claim held: it records nothing and
resets, so the first record stays.

No code of the image runs between a fault and the reset. What an image wants to know after one
it keeps in retained memory as it runs, and its next start reads that beside the record. A probe
that needs a fatal path to fail at a step gives `entry!` a platform of its own (`ends = …`), which
wraps the chip's.

The exception entry captures `mcause`, `mepc` and `mtval` in the existing
96-byte frame before Rust/platform work. A hart may be told of a refused load or store only behind
later instructions, and `mepc` is then of one of those: the chip says which instruction made the
access (`Platform::failed_access`), and the record has it beside `mepc`. The entry writes the record
in its slot before the other hart's stop, then resets. What the chip's port reads of its interrupt blocks after that stop
(`Platform::observe`) goes beside the record, as its supplement, and never touches it. A second exception inside the handler does
not enter it: the hart locks, and while the switch that the loader sets stands it is reset
alone; the record stays. So as many exception frames count in an interrupt stack's bound as
the chip's facts say (`exception-frames`, one on the S31), and the image check refuses the
two instructions that enter again, `ecall` and `ebreak`, on the exception's path. An
exception inside a panic's path or a named end's finds its own hart's claim and resets.
These guarantees require intact SRAM, trap entry and local mask code;
capture and retention remain best effort.

The hart's debug triggers (`debug-triggers` in the chip facts, 4 on the S31)
are the platform's in part: trigger 0 watches the guard below the hart's
task stack, trigger 2 the guard below its interrupt stack, and
trigger 1 stays free; both used triggers are checked against the count at
compile time. A trigger a connected debugger owns (`tdata1.dmode`) stays its
own and watches nothing for the runtime. Armed (`mcontrol` M-mode, store,
NAPOT, action 0, timing 0), a store into a watched region raises a
breakpoint exception (`mcause` 3) at the storing instruction. The
trap enters the common exception entry on the interrupt stack below the
current `sp`; the entry clears `tcontrol.mte`, so its own frame inside the
guard does not trigger again, and the guard holds that frame when the
exception bound plus the largest reached frame fits it (the guard table of
`interrupt-stack.txt`). The handler (`trap::handle`) commits `mcause`,
`mepc` and `mtval` as the retained CPU-exception record (`Domain::CpuException`)
and resets through the platform's reset (`fatal`); the next
boot's `adoption::run` reports the record. `mtval`
is the address of the store. A store
that lowers `sp` past the guard in one frame, or a write that skips it, is
not caught.

A trigger watches no more than the chip facts' `debug-trigger-octets`, 256 on the S31
(`HW_S31_TRIGGER_MATCHES_256_OCTETS_20261229`), so what is watched are the last octets of the guard,
against the stack's bottom: the first store below the stack is seen. The rest of the guard is room
for the exception's frame, and a frame larger than what is watched may pass it unseen.

An image may decline the guard of either stack of either hart (`guard =
"declined"` in its declaration of the hart,
[the harts and their stacks](../../../../../build/image/build/README.md#the-harts-and-their-stacks)):
the generated `guards.rs` names the harts that have one, the arming of the others is not
compiled, and the linker places no guard bytes for them. Such a hart loses that watch and
nothing else: an overflow of hart 0's interrupt stack runs below the SRAM's start, one of
hart 1's into the top of hart 0's stack, one of a task stack into what lies below it, and none
is reported. Over a proven bound an overflow is not a case: the guards are
reported, never a gate.

`retained_fault` owns a boot-initialized SRAM election, which holds the hart that came
first. `claim` answers at once: the exclusive terminal claim, or `Taken`. A path that finds
the other hart's claim halts, masked: the claimant stops its hart or resets the chip, and the
record it writes is not torn by a second reset; the RTC watchdog is the last resort. A path
that finds its own hart's claim resets
at once and records nothing. The winning claim stands until the reset.

Every staged fault slot uses `fault_record::Record`, layout version 4:
nine numeric header words (completion, version, payload length, registry class,
domain, reason, the hart's own number as it was read, context, and the number of the start it
was made in), 152 payload bytes and a checksum, 192 bytes in total. It is written where it lies, its mark
last; unsupported versions, oversized payloads and corrupt records return typed errors. A
supplement lies in the payload's octets past the record's own, with a mark and a sum of its
own: it is read whole or is absent, and the record is whole either way. There is no
previous-layout decoder.

**An exception inside an interrupt leaves the addresses of code on its stack** (`crash_stack`):
behind the record and before the other hart's stop, the first forty words from `sp` up that are
addresses of the image's code, each with its place. They lie in a retained cell of their own,
248 octets, under the number of their start and a sum, and stay there when the record is said and
cleared: a host asks later. The next start says them behind the exception's line, in a frame of
their own (`EndLog::crash_stack`), and clears the record behind both. The chip does not know which of them are of a live frame; the host
tells the chain of calls by the image's ELF. No other word of the stack is kept, since a stack
may hold a key; the record's registers may hold a part of one too, so a crash's report is no text
to publish. The stack of a task is not read: it lies in the PSRAM, which this path may not touch.
A panic leaves none.

`panic::peek_previous` only reads: it returns a retained panic and writes or
clears nothing. Every other retained fault is reported by `adoption::run`
by the early writer it is lent, an exception with what the chip read beside it in
one report: a line that is refused, of either, keeps both. The diagnostics renderers clear an
ordinary panic only after whole output of its exact snapshot; named faults and
image reporters likewise clear only after their complete output went out whole
(`oer_soc_espressif_family_contracts_platform::Written::Whole`: the FIFO took every byte and sending
started, the host's receipt is not observed). A dropped, refused or partly
written report keeps the record for a later boot, and answers so (`panic::Kept`): who reports
says why the start goes on.
The HIL console serves the panic and the exception the boot read before its
report printed and cleared them. Output refusal retains diagnostic bytes. A new boot's
first terminal may replace an unreported older record. Retention is best effort;
checksums are no guarantee over a loss of power.

## How the last start ended

The starts are counted, not their ends, since a watchdog and a brown-out leave no word. Of a
lock-up the first exception's record tells the end; what the chip itself keeps of one, its
binding reads. Each word is checked by itself and has one writer:

| Word | Writer | Where |
| --- | --- | --- |
| this start's number, and the stage found | the bootstrap, once it holds the core beside the harts | right below the boot's stage word ([`starts`](../../contracts/layout/src/starts.rs)) |
| where each hart stood when it was reset, as the ROM kept it | the bootstrap, as it counts | beside the number |
| the slow clock's rate, which this start measured | the bootstrap, once it measured it; it clears the last start's as it counts | beside the number |
| the step at which a start refused in its bootstrap and why, by the numbers of their texts, under that start's number | the bootstrap, as it refuses; the next start keeps it for its program | beside the number |
| the boot's stage | the bootstrap, then the runtime | the chip's fixed address |
| the last start that was well | the runtime (`starts`) | its retained records |
| the last start that did not fail by its record | the runtime (`starts`) | its retained records |
| the last start that released a secondary hart | the runtime (`starts`) | its retained records |

- **The number** goes up by one a start, whatever it ends by. Where memory holds none it
  begins at one, and the runtime lets go every record: they name starts of a count that is
  gone.
- **The rate** (`starts::slow_clock`) is what the watchdogs' holds are counted at. Without
  one the adoption refuses (`slow-clock-rate-unknown`) before it arms them, once the chip
  can be reset.
- **Where each hart stood** (`starts::stood`) is zero where the chip kept none: after a
  power-on, and after a reset that took the memory it is kept in. It is zero for a secondary
  hart too where the last start did not release it: the ROM copies what the recorder holds, and
  that is of an older start then.
- **How many in a row** (`starts::count`) is the distance to the last well start. A
  program says when it is well (`starts::well`); no library does, but the HIL's agent for its images. A power-on and a
  program's own restart begin a new row.
- **How the last one ended** (`last::end`) is one value. A start that ended in the
  bootstrap is told first, by the stage found and by the step that refused, if one did: only one whose runtime entered can have
  left a record. A record tells the end only if it names the start just before this one:
  an older one, never printed whole, tells nothing, and the end is `Unrecorded`.
- **What a program ends by itself** (`fatal`): `boot_failure`, a start that refused;
  `program_fault`, a running program's own fault; `restart_chip`, its own word, which is no
  failure. The first two are counted.
- **The runtime's three words** each lie under a mark of their own (`starts::Mark`): after a
  write of the flash another image's word may lie there, and is none.
- **Failures behind each other** (`last::Before`) end in the widest reset the chip has at the
  second, the fourth, the eighth and so on by doubling, and in the software's reset at every
  other: what fails may lie in what the narrow reset leaves, and the wide one takes the
  console's USB off the bus. So a board that fails at every start is made clean now and then,
  and between two such resets there is ever more time to write a new image over USB. What is
  counted is the starts that failed by their records right behind each other, and not the row
  above: a hang, a restart, a start that ended in the bootstrap, and one that had called itself
  well begin it anew. The path writes its record,
  sets the boot's stage word to `WIDE_RESET_ASKED` and requests the software's reset; the
  bootstrap puts the word back, does not count itself, and resets the chip by its watchdog
  (`BootProfile::reset_all`) before it does anything else. So the fatal path takes no block of
  another owner, and the start after it reads this program's end as the last.

Every record printed is followed by the number of its start (`fatal start`).

## What the terminal path guarantees

It is less than [the policy](../../../../../docs/architecture.md#fatal-decisions-and-reset) asks:

- Its code lies in SRAM and nobody waits for it: it is built for size (`#[optimize(size)]`)
  whatever the image's level is.
- `fatal::reset_recording` masks the local hart, tries to stop the other
  (`stop_the_world`), calls the recorder and requests the HAL's software reset. A
  recorder writes nothing when its slot cannot be claimed. The stop comes first, so a
  failure in it can prevent the record; it shows neither that DMA is quiet nor that the
  stopped hart's bus transactions have drained. One compare-and-swap elects the fatal
  hart, so two failing harts never stall each other.
- A core-control owner that is not available answers `AwaitWatchdog`, which says why, and whether
  the boot ROM's clock was restored: the hart waits for a watchdog that is already armed and
  takes over nothing.
- An architectural ID outside the facts' harts is `InvalidHart { raw }`, never another
  hart. The path records the raw ID, seals the free control owners and requests the
  reset; it takes no lent or held owner.
- A stage-two boot failure keeps its reason before any output and resets the chip. The
  watchdog is armed by then: the runtime's own, and before it the one the bootstrap handed
  on, which stands behind the refusal for a missing rate too. The bootstrap's halt is a path of its own.
- The panic handler keeps a message without parameters (`PanicMessage::as_str()`) and marks
  one with parameters without rendering it.
- `NOLOAD` prevents an initialization at startup and promises no retention.
  `HW1_S31_RESET_20261026` (the register evidence) observes a probe's record surviving
  `SYS_SW_RST`, and `HW_S31_LP_RAM_OUTLIVES_RTC_WATCHDOG_20261223` the count of the starts
  surviving the watchdog's reset of the RTC domain; nothing is established for the super watchdog,
  a brownout or a loss of power. A checksum validates stored words, not their atomicity
  when the power fails.

## What masks interrupts

No task raises its threshold. In the pair's probes the threshold is written by an
interrupt's exit, which gives back the interrupted context's own, and by the panic and the
fatal path, which raise it to the maximum and do not return. The runtime gives no critical section:
a crate that enters one does not link. There `mstatus.MIE` is cleared by the vectors, by the thread-mode
executor's check before it waits for an interrupt, by the install of the interrupt stack at
boot, before interrupts are enabled, and by the panic and the fatal path. The start of the
program counter's sampler and some probes clear
it for a bounded stretch. The list of one image is its `interrupt-masks.txt`
([image checks](../../../../../build/image/checks/README.md)).

## Neighbours

What a program observes at its end beside the runtime's record is the chip composition's
(`oer-soc-espressif-esp32s31-composition`). The
[bootstrap](../bootstrap/README.md) owns cold initialization and
[staged layout](../../contracts/layout/README.md) owns the image boundary.

`layout::payload_crc32` reads the image's identity from its own stage-two
header: the payload CRC-32 the host packer wrote after the link (the linker
script names the word `__runtime_payload_crc32`) and the bootstrap checked.
