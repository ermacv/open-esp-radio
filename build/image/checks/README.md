# Image checks

`oer-build-image-checks` owns the image pipeline's frame, interrupt, stack, placement and
post-link input checks. The chip profile and stack policy supply their
contracts. An image that breaks one of `frames`, `interrupts`, `stack`, `placement`,
`panics`, `copies`, `futures` and `polls` goes on no board (`Enforced::for_a_board`), whichever command
builds it ([`cargo fw`](../../../tools/fw/README.md)).
What a link refuses
is a gate for every build: a runtime stack that it can size from nothing, and
strict code left in cached memory ([linker](../linker/README.md)).
Stack guards are reported, never a gate: insufficient
exception-plus-frame coverage and unknown reachable frames produce report rows.
The IRQ bound plus the image's margin remains a gate against the stack's
linked allocation, excluding its guard. The guard is the stack policy's,
placed unless the image declines it; for a declining image the guard table
names, per hart, what is lost: no trigger watches the stack, and an overflow
runs below the SRAM's start (hart 0) or into the top of the hart below.

Every staged build also audits the final bootstrap ELF before encoding it.
All executable sections and ordinary constants must lie wholly in the chip's
internal SRAM. Every allocated flash section must be non-writable,
non-executable and exactly one of `.flash.appdesc`, `.payload.rodata`,
`.flash_tuning.reference`, `.eh_frame`, `.eh_frame_hdr` or `.metadata`. An unrecognized name or an
allowlisted name with another suffix fails; ELF flags identify ordinary
constants without relying on their section names. Explicit flash payload
and tuning-reference sections remain in flash. This cache-off placement prerequisite also gates diagnostic
`run` and `probe` builds and reused ELF files; `bootstrap-placement.txt`
records its result. The shared bootstrap linker script places out-of-line
callees and their constants in SRAM without relying on caller attributes
or cross-crate inlining.

The S31 loader's shared D/I address window requires two mapped ESP image
records, not an executable IROM section. Payload and tuning reference occupy
separate read-only flash spans; `.flash_tuning.reference` has the same strict
flags as every other allowlisted section. After encoding, the staged builder
checks the actual mapped record count against the second stage's `[memory] mapped-segments`
and records `bootstrap-loader.txt`. ELF section counts cannot establish this
contract because the packer merges adjacent sections. The source is pinned
with the chip's loader contract.

The `frames` check reports every compiler frame record in both the runtime
and bootstrap ELF above the stack policy's `max_move_bytes` (currently 4096).
It uses the existing `Image::stack_sizes`, including functions no root reaches.
It does not invent sizes for missing records: the stack coverage check owns
those. Oversized frames produce warnings under every enforcement policy;
they do not fail a build.
The runtime shares its analysis with the task and interrupt checks; bootstrap
shares its analysis between the frame and bootstrap-stack checks.

Both runtime and bootstrap outcomes export the frame coverage reviews
(their symbols) their stack checks applied. The reviews are the chip's, rendered in memory from its tracked
facts with every hart, whatever harts an image runs; a chip without a
secondary hart has no secondary entries' review
(`stack::CoveragePolicy::of`); the pipeline passes them in `CheckInput`. The image bundle records their union. No tool
compares it over the images, so a review that none of them applies is found by nobody.

The stack and interrupt checks also fail when a root's walk, which follows
calls into the ROM, reaches a function overlapping the ROM's code, naming
the path that reached it. The ROM's code is the `rom` row of the chip's
address map (`[windows]` of `chip.toml`, `Facts::rom_code`); a chip whose
facts name a mask ROM (`[rom]`) without that row does not load.

The stack check has to pass. A task stack whose size the image
declares is held to the part of its need the analysis knows: a smaller size is
refused with both figures and the path. The rest is reported, the unresolved
sites and the linked functions without a frame record or its review; an image
that declares no stack is refused for such a function.

The stack check also proves each core of the chip: `cores.txt` lists every
core's task stack and interrupt stack, used with its linked bytes or `unused`
(0 bytes). An unused stack fails the build when the image links a core starter
(`[core-start]` of `chip.toml`: the HAL's `Cores::start*` and the runtime's
generated `_runtime_start_h*`), links storage for it, or routes an interrupt
to its core; a used secondary core's task stack is sized as the boot hart's,
from its proven bound or the image's declared size. The stage-two header's
used-hart word (`__runtime_used_harts`) must name exactly the policy's used
task stacks. A proven frameless root takes the stack pointer's aligned 16
bytes. The bootstrap links no starter.

`interrupt-masks.txt` lists every instruction of the runtime image that clears `mstatus.MIE` (`csrrci`/`csrci` with bit 3, `csrrc`/`csrc` by a register, a write of `mstatus`) or writes the CLIC's threshold (`mintthresh`, CSR 0x347): its address, the instruction, what it does and the function that holds it, decoded function by function. The CSR numbers are `oer-portable-machine-riscv`'s. It is a report, never a gate: no list of allowed functions, no count compared. A secondary hart starts only in an
image that declares it. `cargo fw probe` emits reachability reports only, including for
runtime-linked binaries.

The chip's stack policy (`stack.toml`) may name exact exceptions:

```toml
[[frame_exceptions.runtime]] # or frame_exceptions.bootstrap
function = "example::receive::<example::Packet, 1664>"
reason = "The owned receive packet and decode result occupy this frame."
ceiling_bytes = 8192
```

`function` is the complete demangled symbol without Rust hashes, as printed
by `oer_analysis_elf::demangle` and the frame report. Concrete type and const
arguments, closure identities and compiler shims remain part of the key;
there are no prefixes or wildcards. Matching examines every alias; aliases
at one address count as one implementation. A key matching zero or multiple
implementations fails. Duplicate exceptions, including different aliases of
one implementation, also fail.

A ceiling records the measured frame plus 64 bytes. A frame above its ceiling
is refused, as one above the limit without an exception is. An exception whose frame
now fits the move limit is stale and fails: remove the entry. An exception
cannot supply a missing compiler record. These remain configuration errors.

An extending policy can append exceptions while retaining its base's stack
allocations, reserves and move limit. Exceptions apply only to implementations
linked by that image configuration.

`runtime-frames.txt` and `bootstrap-frames.txt` report the limit, recorded
functions, the count of at least 1 024 bytes (`stack::LISTED_FRAME_BYTES`)
and the count above the limit, each frame of at least 1 024 bytes or above
the limit, largest first, with its status, and each applied
exception's current frame, ceiling, spare bytes and reason. Warnings and
configuration errors are written into these reports before returning the
result. Frame exceptions do not change the guard reports or whole-stack bounds.

Interrupt entries, handlers and the executor code they run must execute from
SRAM or the analysed mask ROM. The panic path and the compiler panic entries
retain their independent checks. The strict code of a
hardware handler and of the terminal path (the exception entry's strict code,
the panic entry and what they reach) references no cached data: a
static reference of it into cached memory that is not code fails the image
under every policy, by function, site and address
(`hardware and terminal data` in `interrupt-stack.txt`). The image linker
moves what it reaches into SRAM (below), so a reference left is one no input
section holds.

An `ecall` or an `ebreak` that the exception's handler reaches fails the image under every
policy: each enters the handler again, which the bound of the interrupt stack does not
count (`exception-frames` of the chip's facts). Such a bound is not proven either, so it
sizes no stack at the link.

Each interrupt table entry declares its class (`oer_soc_espressif_family_interrupt_table::Class`,
the byte at `table-class`); a level with a level's task is the task's, every other
level is a hardware level. The class, never a
level number or a handler's name, decides the rules:

- **Placement.** Two level tasks on one level and core, or an entry with a source
  on its core's task level, fail every policy (`interrupt_table!` refuses
  them at compile time).
- **Hardware** levels run strict
  code throughout: from SRAM/ROM, with no task poll (the executor's direct
  calls of its marked task poll boundaries) and no call that may reach a
  function of the executor's waker vtable (by any fact's targets).
  `Required::Product` fails a breach, `Required::Diagnostic` warns per
  context. The cached data their strict code references is reported per
  context, writable (`.data`/`.bss`) and read-only objects by name, and not
  gated yet.
- **Level task** levels separate their task's poll. For each hart and priority
  the gate follows the bound's root with exactly that context's resolutions.
  `Analysis::reached_cut` stops at the entry's direct call of its
  marked task poll boundary (`task_poll_sites`), retaining the owning
  functions. The entry up to it is strict.
  Functions beyond the cut are the task's; any function also reached on a strict
  path remains strict. Only a level task's level grants this task-side
  permission: the task and its callees may execute from PSRAM as well as
  SRAM/ROM, what must run without the cache placed in SRAM by `#[uncached]`. Cached flash XIP is
  forbidden on both sides. The strict part's
  cached data is reported as for hardware levels; its waker calls are not
  checked (a task wakes itself).

Exceptions retain strict placement throughout. Calls into the panic machinery
from each context's strict code are reported with their sites, not gated.

A check decides about a function by every name its address carries: a panic
entry, `core::panicking::` code and the copy entries are
found by any alias (`stack::Names`); a report labels a function by its first
name.

The panic's names are the compiler's, and one that renames them would leave
the checks with no panic to look at. They are one list, `panic_entry`, and a
test on the pinned compiler holds it: a program with each kind of panic calls
no name that the list lacks (`build/image/build/tests/toolchain.rs`). An image
says the rest of it (`panics::known_by_name`): the runtime's build is refused,
with `--diagnostic` too, where a function of a panic's is found and no
`rust_begin_unwind`, and where a function enters that handler which is no panic
entry. A runtime with no function of a panic's has no handler either, for the
linker drops it, and holds no panic; so may the bootstrap.

Compiler facts are an input of every analysis of an image: the link's own
reads the taken fact its link's list names
(`oer_build_image_stack::taken::assemble`), the checks after the build and
a probe's report read the fact of the same link from the
image's `taken.json`. The analysis gives each indirect site the compiler's
classes beside its other facts, and the stack report names the facts'
refusals and counts the calls without a body by kind
(`build/image/stack/README.md`, "The compiler's classes").

The `panics` check counts the panic sites each root reaches: a direct call or
jump into a panic entry (`core::panicking::*`, `unwrap_failed`,
`expect_failed`, the slice-index failures, `panic_already_*`,
`rust_begin_unwind`) from a function that is not
one itself. The roots are each interrupt context (hart and level, each
hart's exception), each used hart's task entry and each task root in the
runtime, and the bootstrap root; it runs with the stack and interrupts
checks, over their bounds' `reached` inventories. A site belongs to the
layer of the crate its function's demangled name starts with (the self type
of `<T as Trait>`): workspace crates by directory (`soc/*/*/pac` is `pac`;
`soc/*/*/hal` is `hal`; the rest
of `soc/` is `soc`; `portable`, `protocols`, `firmware`), then `core`
(core, alloc, compiler_builtins), `embassy` (`embassy_*`), `third-party` (every other crate) and `unnamed` (names
without a crate: `#[no_mangle]` and assembly symbols). An inlined call counts in the function it is inlined into.

The compiler's own panic for an async function that is polled after its end is in no
image: the pipeline compiles without it (`-Zasync-panic=no`,
[the build](../build/README.md#a-finished-future)). A call of it would count as any other.

A site that a root reaches refuses the image, at either level of the optimiser.
Only a probe whose subject is a panic states how many it has, each ELF's by
layer, sites counted once over all its roots:

```toml
[package.metadata.open-radio.panic-budget]
runtime = { firmware = 1 }
```

`hardware` budgets the distinct sites all `Hardware` interrupt contexts
reach together, whatever their layer. A key it does not name has 0, and so has
all of an image without the table. A count above its budget is a refusal, which
names the functions; one below it is a warning to lower it. A malformed
declaration is a configuration error. The levels of the optimiser share the
budget. `runtime-panics.txt` and `bootstrap-panics.txt` give the
counts and budgets by layer and for `hardware`, each root's sites by layer, and every site with
its caller, entry and the roots that reach it. `cargo fw build` prints both
ELFs' frame and panic reports.

Beside the panic report, the runtime ELF's copy report
`runtime-copies.txt` lists every direct call or tail jump into `memcpy` or
`memmove` (and their `compiler_builtins` names) from the final machine
code: constant sizes from the value analysis' `a2` at the call, sites of at
least 128 bytes one by one with their caller and DWARF inline chain,
smaller ones counted and variable ones per caller. Each listed site and
caller names the panic check's roots whose bound reaches its caller, and
each root has its totals (sites, constant sites and bytes, variable sites);
`-` collects the sites no root reaches. The image's record holds the
report's part (`oer_build_image_report::copies::Copies`): every site with
its return address, its caller's code range, its source and roots, and the
copy entries' code ranges.

Each site says whether it is **repeated**: the site lies in a loop of
its function's own control-flow graph (`FunctionFacts::edges`, asked by
`FunctionFacts::loop_head`), or a caller on a way from a root calls
towards it from inside a loop of that caller's graph; the nearest such
loop is named by its function, its head and the calls between it and the
site. The calls are the stack analysis' own: its resolved transfers and
the resolutions of the others. A function on the way with an indirect
jump the analysis did not follow makes the mark "unknown" where no loop
is found nearer. The sites of a constant size of at least 64 bytes
(`copies::MARKED_BYTES`), and the variable ones, whose nearest loop
lies at most one call above them (`copies::NEAREST_CALLS`) are
listed one by one, the largest first and the variable ones last; the JSON
carries the mark on every site. How often a site runs is not known statically:
a mark says where it may repeat, and decides nothing.

**On the longest path.** For each interrupt level, exception and task root the
report names the copies on its longest path (`runtime-stretches.txt`, the path of
the most instructions from the root's entry to its return), the most passed first:
how often the path passes the copy, its size, its caller (a generic one by its
definition) and its source line, and of the whole path the passes and the octets.
Each loop is passed once, so a copy in a loop counts once; the longest path may
hardly ever run. It says where to look with a board's figure beside it, and decides
nothing.

`runtime-generics.txt` (`oer_build_image_report::generics`) names each generic
function of the runtime by its definition, the generic arguments left out, with the
code of all its instances together and their number, the largest first. What the
compiler inlined is in its caller's.

**One thing of it is a check, `copies` (`copies::held`).** A copy of a constant
size above the stack policy's `max_copy_bytes` (256), in any function a root
reaches, is refused with its size, its function, its source innermost first and
its roots. The
machine code is where every move of a state shows, in a generic function of a
library as in the image's own, and those LLVM adds. The limit tells a state from
data by size: a frame, the largest datum an image copies, has a length that is known
as it runs. The mending is always the same, the state built where it stays and
lent from there, so there is no list of exceptions.

What the check does not see:

- a copy the source writes element by element, where an element has padding, or
  by volatile accesses: a loop of loads and stores, never the compiler's own
  move. A value moved whole is a call from 36 bytes on, at both levels;
- a size that neither the value analysis nor the straight stretch of code before
  the copy gives (`FunctionFacts::stretch_arguments`): such a site is listed as
  variable. The stretch gives the size behind an indirect jump that the analysis
  did not follow, and at a tail jump. An entry of a jump table that was not read
  either may lie inside a stretch unseen;
- the bootstrap, whose copies are not reported.

Beside the copy report, `runtime-futures.txt` lists the runtime's futures
and the large values their polls copy (`futures.rs`; the record's part,
`oer_build_image_report::futures::Futures`). From the image's DWARF, one
pass of its own: every future (a structure `{async_fn_env#N}`,
`{async_block_env#N}` or `{async_closure_env#N}`), its size, its size above the
largest future nested in it, the future whose state holds it across a wait, and
for each wait (`SuspendK`) its line, what the future holds of its own across it
and the members of at least 128 bytes it holds (`futures::MEMBER_BYTES`), each
with its type. **Its own** is every member, the small ones and what the future
captured among them, less the futures nested in them, however deep: in an
enumeration, a structure or an array, never behind a pointer. An array of arrays has the
elements of every dimension; of an enumeration that holds a future the variant with the
most of its own counts. What a future captured is read from its state `Unresumed`, and
of a wait every other place once. The text
lists the members of the futures of at least 512 bytes
(`futures::HELD_FUTURE_BYTES`). A member that is a pointer or a reference
has the pointer's size, its unit's address size where the DWARF states
none, never its target's; its type is printed as it is (`&mut T`). The poll
of a future is the subprogram whose first parameter is its `Pin<&mut _>`.
Each copy site of at least 1 024 bytes (`futures::VALUE_BYTES`) whose
inline chain passes a future's poll is listed with that future, its frame
and its chain, and read as what it copies: the result of the chain's
innermost function, returned by value, where that function returns a type
of exactly the copy's size; a future of exactly that size, carried; or a
value of that size. A copy carries no type: the reading is the report's,
not the machine code's. A future no copy reads as carried lies where it was
made, in its holder's state or its task's place. `cargo fw compare` names the
futures of at least 1 024 bytes that grew, came or went and the values in a poll
that came and went.

**One thing of it is a check, `futures` (`futures::held`).** A future that holds
more than the stack policy's `max_future_own_bytes` (512) of its own across a wait
is refused, with that wait's line and its members. A whole future grows with every scope that nests,
as the rule "A level is a guard" asks; its own octets name the function that keeps
too much. The compiler fixes a future's layout before it optimises, so the figure
is the same at both levels.

How a future stays small. Lend an async function what it needs, and pin a future
where it is made. Let no arm of a `match` wait, and put no `?` into the arguments of
a call that waits. Take a wait's result in a block of its own. Declare a value in the
arm that uses it. Wait for room first and make the value afterwards. Write lines and
reports into their owner's place.

Worse than a large future, and no mending of one: a static claimed at run time or an
`Option` filled and taken, to get a state out of it; a value cut into pieces;
`#[inline(never)]` to push a temporary off the deepest path; a guard undone to save
its 24 to 40 octets.

What cannot be read is refused and is no figure (`futures::part`): debug information
that names no wait of a future, a member without a size, a wait whose members have more
octets than their future.

What the check does not see: of two members of one wait with one name the compiler's
debug information gives the first twice, its type and its place with it (rustc
1.101.0). An argument that a local hides is seen, since it is read from `Unresumed`. The
second of two locals of one name is in no figure, and a future it holds reads as held by
nobody: the text says of such a wait how many members it did not see.

## Loops that wait on cached memory

**`polls` (`polls.rs`; the loops are the stack analysis's, `polls::polls`).** A hart that
loads one address behind the data cache again and again may keep the other hart's miss
waiting for good (`ESP_IDF_ISSUE_19369_DCACHE_ARBITRATION`). The analysis finds each load
that a loop of its function reaches again past no store, call, fence or `wfi`, at an
address that stays, and what ends the loop. `pause`, which is
`core::hint::spin_loop`, is a fence by its encoding. `runtime-polls.txt` lists them.

| The loop | An address behind the cache | Its own stack, or one that is not read | An address in SRAM or of a device |
| --- | --- | --- | --- |
| waits: only what it reads, or the clock, ends it | refused | refused | lawful |
| counts: a register moves by itself, or constants end it, the loop's own and those written before it | refused, but a word of a compiler's jump table, or a load that is proven to read eight times at the most | lawful, in the report | lawful |
| settles: it ends once two reads agree, as an atomic update | lawful | lawful, in the report | lawful |

**How often a load is read at the most** is asked of what the hart does, and not of the form of the loop. The analysis
follows the ways of the function with the value that one register has on them: a write of a constant gives it, an addition of a
constant moves it, and a branch that compares it with constants leads only where that comparison does. Every other branch leads
both ways. Where no way comes to the load twice with one value, the longest of them says how often it is read
(`counts to 3 at the most`); eight are let pass (`FEW` of `polls.rs`, with its reason in cycles of the other hart's miss).
A way ends at a store, a call, a fence or `wfi`, as the search does. A count that begins with an argument, that may step past
its bound, or that is made anew with nothing stored between comes to the load with one value again, or to more values than are
followed, and has no such proof.

**What is known before the loop is believed where no way into it is missing.** A jump through a register whose target the
analysis does not find, as a wake's through its table, leaves the function where the image makes or holds no address inside
it: every relocation that the link kept is asked, but those of a transfer itself. Where one makes such an address, or the
link kept none, the jump may lead anywhere in the function, and no constant from before the loop ends it.

A probe whose loop is the subject names the function,
`[package.metadata.open-radio] cached-polls`; no other package may, and a name that no
such loop answers to is refused.

A jump table is read by the dispatch of its own function alone, and nobody writes it: its load in a
loop that counts is a `match` in a loop over something else, and no poll. In a loop that waits it is
refused as any other: the hart loads it at every turn for as long as the wait lasts.

What the check does not see: a poll through a function that is not inlined, whose call ends
the search; a wait with a bound that dispatches by a jump table behind the cache at each turn; a loop that stores something at each turn too, of which no run has shown that the
store lets the other hart in; a loop over an indirect jump the analysis did not follow; the
ROM's loops.

The S31 accesses flash and PSRAM through separate MSPI controllers: a flash
operation does not disable the PSRAM cache. Placement follows this hardware
contract. The image linker runs the same interrupt analysis and `CodePlacement`
after its first link. It resolves strict cached functions to their defining
input sections using the objects' symbol tables, selects those whole sections
from their files in the link's part `link.x` (after `.isr.text`), and links
once more. A
function with more than one defining input section is refused: it rests on no
two functions being one body, held by `-Zmerge-functions=disabled` (refused
without it by `codegen::rustflags` at the build) and by the refusal of LLD's
`--icf` (`codegen::linker_arguments` at the link).
The same analysis of the first link names the data that the strict code of
each hardware level and of the terminal path (the exception entry, the panic
entry and what they reach, `fatal::reset_*` among it) touches in
cached memory: each address an access reaches, by the value analysis, and
each address made and passed on. The input section that holds each address
is found by a symbol of the linked ELF and the offset its object gives the
symbol in its section (a mergeable section by the symbol's own extent), and
moves whole: a block of statics the compiler merged moves with all its
members, an anonymous constant by its own section. The image linker selects
the read-only ones after `.critical.rodata` (SRAM the image does not write,
so that a jump table moved there is still read-only words), the writable
ones the image carries after `.critical.data`, and the zero-filled ones
after `.critical.bss`, each output in its anchor's range of the entry's
copy or clear (the family's `[[link.inserts]]`); an address
two sections hold is refused, and one no section holds stays where it is and
is listed. The moved code and data together must fit the free SRAM. The
second link is the placement's fixed point or the link fails: no strict
function lies in cached memory, and its strict code reaches no cached data
that an input section holds.
The same second link sizes the IRQ stacks independently by hart; see the
[image linker](../linker/README.md). Even with no strict section, a
proven bound selects its bound plus the image's margin, rounded up to 16
bytes, plus its guard; a stack without a proof takes the size its image
declares plus its guard. Checks use the actual linked ranges; the SRAM region
limits them. A second-pass bound that differs from the first, or a bound plus
margin that no longer fits, fails without another link.
Strict code has no manual function-section annotations. The staged platform
places its assembly entry and trap code in SRAM.
The post-build interrupt check
verifies the final ELF.

Analysis runs if and only if the link uses the staged runtime script
(`-Truntime.x`, supplied by `configure_runtime`). Such a link requires
`OER_IMAGE_INTERRUPTS`, the path to `image-linker.toml` in its output directory.
Without it the linker fails before invoking LLD, naming the bin and directing
the caller to `cargo fw build`, `cargo fw probe` or `cargo hil`.
A link using another script ignores the specification even when it is present:
the other bin of a probe package and the bootstrap link normally, without
analysis or generated placement files.

The specification names the repository, chip contract and stack policy;
the analysis loads that chip's pinned ROM exactly as the check does.
The linker compares whole selected sections with the same free-SRAM measurement
before its second invocation. An analysis error, an unrepresentable script name
or insufficient SRAM fails the link. A diagnostic's partial stack still supplies
its known strict functions. Bootstrap has no analysis specification.

`interrupt-stack.txt` reports each hart's bound, rounded-up percentage margin,
guard, allocated bytes and size source (`proven bound`, `conditional bound
(nesting)` where a handler may lower the interrupt level, or
`declared size`), the margin the image used,
as well as its exception entry and path,
largest reachable own frame and remaining guard bytes (including negative spare), as well as strict code in cached memory by hart/level,
each table entry's class, hardware-class breaches,
panic sites of strict code by context, executor task code in PSRAM and its
task roots, static cached data references and
sized objects, and usable/placed/free SRAM. `interrupt-placement.txt`, listed
in the bundle manifest, gives the full cached function inventory with
`strict`/`task` classification, crate totals, strict SRAM/ROM/cache totals,
paths to strict cached functions, data references and objects, and SRAM
ranges. Code sizes come from the existing analysis. SRAM usage counts the
union of allocated sections and placement ranges, including overlapping
NOLOAD stacks and DMA; the usable contract already excludes the ROM tail.
Data without sized symbols remains visible without an invented size.
Both reports include `strict code placed by the image linker: N functions, B bytes`
and `strict data placed by the image linker: N input sections, B bytes; M addresses
no input section holds`.
The placement inventory also lists each selected function's actual input section,
final size and the other symbols moved with that section, each moved data
section with its bytes, symbols and the functions that reach it, and the
addresses no section holds. `strict-placement.toml`
and the generated fragment remain in the bundle.

The existing checks of floating-point instructions, interrupt entry points,
direct handler calls, nesting rules and bounds still
apply to the full resolved interrupt context, including its tasks.

Run host regressions with `cargo test -p oer-build-image-checks`.

## Size summary format

Each ELF's memory is the image record's `memory.elfs`
([image record](../report/README.md)), published by `oer-build-image-build` in
`report.json` beside the image's ELFs. The check outcome carries its
`Measurements` (`sizes::measure`) from the same `Image` used for checking. During a normal build, task bounds and context-specific
interrupt bounds are captured when the checks compute them; no second analysis
or firmware compilation is run.

The record's `memory` contains `type_min_bytes` (the constant
`oer_build_image_report::memory::TYPE_MIN_BYTES`, **256 B**), `elfs`
(`runtime` and `bootstrap`), `image_files` and `embedded_payloads`. The latter
records the byte-verified runtime copy excluded from the image code total.

Each ELF contains:

- `sections`: every `SHF_ALLOC` section, keyed by name, with memory kind from
  the chip map, content class, input-free filler ranges, `executable`, `writable`,
  `nobits`, address and byte size. `totals` gives executable/read-only contents,
  filler and owned RAM separately per memory kind (`sram`, `psram`, `flash`;
  a ROM companion allocates no image section). Content totals exclude filler;
  image-level accounting also subtracts the embedded payload copy. Overlapping
  NOLOAD RAM sections remain separately visible, so RAM totals are not a
  physical free-memory estimate.
- `bootstrap-stack.txt` names the end of the bootstrap stack's path when the
  policy's `[bootstrap_stack] handoff` (the stage-two entry's symbol) holds:
  the bootstrap jumps to the constant entry the build knows (`hand_off::<ENTRY>`,
  which halts if the payload header names another), the checks find that
  jump in the bootstrap ELF, and a scan of the stage-two ELF shows every path
  from the entry installing the boot hart task stack's top as `sp` before anything
  reads it. Otherwise the jump stays a hole.
- `runtime-stack.txt` and `bootstrap-stack.txt` label each bound `proven`,
  or `partial` without a number; `interrupt-stack.txt` labels each hart the
  same way, or `conditional (nesting)` where a handler may lower the interrupt
  level. `runtime-stack.txt` ends with
  each task stack's allocation and where it came from: its proven bound with
  the margin, or the image's declared size (`bytes`).
- `runtime-indirect-sites.txt` and `bootstrap-indirect-sites.txt`, printed
  from the record's parts (`oer_build_image_report::sites`), list, for each root of the reachability reports (each hart/priority and its
  exception, per-hart entries and the task roots; the bootstrap root), every indirect site
  its bound took (`Bound::sites`): the site, its function and offset, the
  number of targets, and the facts that give them (`JumpTable` and
  `ValueAnalysis` from the machine code; `StageTwoEntry` and `Classes`
  from outside it). Each root counts its sites by fact; the totals
  count the distinct sites by fact. The reports read the bounds the gates computed and change no
  verdict.
- `allocated_stacks`: each hart's linked task stack, each hart's linked IRQ range and
  the bootstrap stack, in bytes.
- `bounds`: each task root, IRQ hart/level/exception and nested IRQ total, with
  byte bound (or resolved partial bytes), `complete`, all holes,
  and the largest reachable own frame (including off-critical-path frames).
  A hole retains its demangled containing function, full DWARF inline chain,
  function-relative offset and reason; address movement alone does not turn it into a different hole.
- `frames`: every `.stack_sizes` record under each full demangled function
  alias, preserving concrete generic arguments. Repeated names retain sorted
  individual sizes instead of silently overwriting an implementation.
- `types`: DWARF aggregate layouts (struct/enum/union/class, tuple, future and
  enum variant views) and arrays of at least 256 B. Keys retain enclosing named
  scopes and concrete generic arguments from rustc; arrays use `[element; N]`.
  DIE offsets are local reference identities, never comparison keys. Repeated
  identical layouts coalesce; ambiguous keys with different sizes fail summary
  generation with examples. Variant views are layouts, not separate allocations.
- `resources`: actual work units of the image analysis, their limit, the
  number of incomplete function facts (including the ROM companion) and
  partial roots. Following #369,
  local analysis can yield partial facts; operation exhaustion is an error and
  is never reported as a successful partial summary.

`cargo fw sizes` compares two parts of the runtime's analysis too: the copies on
each root's longest path, by root, size, caller and source file (a line moves with
any change above it), in passes; and the generic functions, in bytes and instances.

`cargo fw sizes` reads two output directories; its thresholds and verdicts are
documented in [the build README](../build/README.md#size-summaries-and-verdicts).
The summary itself never changes a check's verdict.

### PR size table for an agent

Build the same app/analysis and HIL configurations on main and on the PR head,
copying all bundles into `target/size-base` and `target/size-head` respectively.
Keep compiler/profile/flags/configuration identical. Run
`cargo fw sizes target/size-base target/size-head` and put the table in the PR;
a `stop` requires a question to the owner. The build README gives an example.

## Reachability reports

The family's `observed-functions`
([`link.toml`](../../../soc/espressif/family/decisions/layers/link.toml)) and an
image stack policy's `observed_functions` select demangled linked function
names, examining every alias and the analysed ROM companions. `*` matches
any substring; every other character is literal. An extending image policy
appends selectors to its base. Empty and duplicate selectors are errors.
The family selectors also apply when an image defines an independent stack
layout instead of extending the chip policy. Report selection is
the union of family and image selectors, deduplicated before matching.
The chip policies select `core::fmt::write`, `Formatter` methods, the runtime
`Argument::fmt` entry, debug builders, `Write::write_fmt`, and the `fmt`
implementations of Debug, Display, Binary, Octal, LowerHex, UpperHex, Pointer,
LowerExp and UpperExp. Selectors are general and may watch other functions.

`runtime-reachability.txt` reports each hart's task entry and each task root (a task poll
boundary, marked by its `PollBoundary` parameter) as T0, T1, ... in address order.
`interrupt-reachability.txt` reports each hart/priority and its exception
context with the same context-specific resolutions as the interrupt bound.
`bootstrap-reachability.txt` reports the bootstrap root.
Probe builds write `runtime-reachability.txt` below
`target/fw/probes/<package>/<binary>/`. They report each present boot entry
(`runtime_main`, `bootstrap_main`, `main`, `_start`, deduplicating addresses),
the task polls and, where a staged interrupt table is linked, IRQ contexts.
Without that table the report explicitly makes no IRQ completeness claim.
These files are separate from stack, frame and placement reports and do not
introduce a formatting gate or change stack limits.

For each root and selected implementation the verdict is:

- `reachable`: the bound's `reached` inventory contains its address. One
  witness lists the root and each traversed caller, callsite and callee.
- `proven-unreachable`: the address is absent and the root has no holes.
- `unknown`: the address is absent and the root has holes. The report lists
  all those holes once per root, with their sites, owners and reasons.

An unmatched selector is explicit (`linked=0`) and follows the same negative
verdict rule. Inlined bodies are not separate linked function entries.
An unknown verdict never claims that a function behind a hole is unreachable.

The root summary counts one witness per reached implementation, deduplicating
aliases and overlapping selectors. It does not count every possible call
chain. The stack walk retains one predecessor at first discovery; a witness
follows these parent links and is neither a shortest-path search nor the
deepest stack path. Reporting does not traverse call edges again. The reports carry `analysis_resources`. Charged work describes the original image analysis; bounds retain
their existing separate work guards.

It also records section classes (`code`, `read_only`, `writable`,
`filler`), input-free filler ranges within sections, `NOBITS`, totals by class/memory, final binary sizes, and the
byte-verified embedded-runtime range in bootstrap. Net code excludes filler
and that duplicate payload. Hole comparison uses the multiset of function,
inline chain and reason; offsets order repeated sites. See the
[comparison rules](../build/README.md#size-summaries-and-verdicts).

Stack and reachability text reports begin with one `analysis_resources` JSON
line. The `image-checks` profile gives one billion work units per analysis. The line records effective limits,
local formulas, charged image-analysis work and typed-limit
events/affected functions/output records. Preparation and final value passes
contribute events while the same physical function counts once. Output counts
cover explicit reasons, including the expression-limit summary line in stack
reports; unknown bounds do not acquire an inferred resource cause. Limits
without typed local reasons are named in `unaccounted`. These headers do not
change stack bounds, holes, verdicts or allocated firmware stacks.
