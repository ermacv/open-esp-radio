# Image linker

`oer-build-image-linker` checks zeroed input sections, runs LLD, and reuses the
interrupt analysis to select strict SRAM code and each hart's IRQ allocation.
Every staged runtime link needs the fingerprinted `image-linker.toml` supplied
by `cargo fw` or `cargo hil`; ordinary and bootstrap links are unaffected.

The zeroed-input check reads every input file and every member of an input
archive. An input that is not ELF is named on standard error: lld reads it as
a linker script, and an archive member that is not ELF is no object lld takes.
An input or member it cannot read (an unreadable archive or member, a
malformed object, a thin archive's member, LLVM bitcode) fails the link
before LLD runs, named with its reason.

Its `main` routes the process stub of `oer-host-os-process`: `rust-lld`,
and the download of a ROM ELF the store lacks, start under the stub and end
with the linker. Each `rust-lld` start costs one more exec of the linker
binary, as the stub, and a socket pair.

## Code-generation preconditions

Every image link checks its actual arguments after recursively expanding
response files, before invoking LLD. `--icf` is refused in every form,
including `--icf=none`; LLD's default remains off. An explicit LTO pass
pipeline cannot re-enable MergeFunctions. Violations return the typed
`oer_build_image_checks::codegen::CodegenPrecondition` with the offending option
and its consequence for the stack proof. Build-script link arguments pass
through the same checks.

The [compiler setup](../build/README.md#code-generation-preconditions) pins
MergeFunctions off and validates rustc flags. Together these conditions keep
one body for each instance, which the analyzer's
[compiler's classes](../stack/README.md#code-generation-preconditions) read
a site by.

## Placement and stacks

Strict code placement starts from every declared handler on each hart and
level, plus the exception and panic paths. Stack sizing still uses the worst
path of each level; that single path does not limit the code inventory.
Executor task-poll boundaries keep task code separate from strict handler code.
The interrupt float, cached-code and panic-call report uses the full inventory
of those handler contexts, including their task side; exception and panic-entry
paths retain their separate audits.

A complete inventory can place more handler code in SRAM and expose additional
hardware-class or strict-data findings in staged images. The selector accounts for
whole input sections and returns an error when they exceed the remaining SRAM;
it never omits a handler to fit. Image budgets and limits are unchanged.

**Code that must run without the cache though no handler reaches it** is a root of its own: a
function whose input section is `.uncached.text.<module path>::<name>`, which its mark writes. The
runtime's link gathers such functions in `.uncached.text`, in the SRAM. Every function that a root
reaches by direct calls goes to the SRAM with the strict code, and so do the read-only data that this
code names, the tables that the compiler makes of a `match` among them. No image switches it off. The link is refused, with the path of calls from the root, where

- a function or a datum of the reach lies in no input section that can be moved;
- the reach names data in cached memory that the program writes: their owner places them;
- the SRAM has no room: the refusal says how many octets each root wants, and its largest function;
- a hart reaches the root from its task's root with its task stack in cached memory: the code runs on its caller's
  stack, so the stack has to lie where the code does. The image lays the stack into the SRAM
  ([`region`](../build/README.md#the-harts-and-their-stacks)), or a level's task makes the call, whose stack is an
  interrupt's. What the code is passed by a pointer is its owner's to place.

An indirect call, the executor's waker among them, is not followed: what it enters is another's. A read
through a pointer that the code is passed is not seen, so the data's owner gives them their place by
type. `runtime-sram-reach.txt` has each root with its functions and tables, by octets, and names
who makes an indirect call.

The analysis-only first link places every used interrupt stack at the stack
policy's `analysis_isr_stack_bytes` with zero guards: a placeholder to link
and analyse with, no limit. The second link sizes each used hart's stack.
A hart's bound is proven when it is complete, no handler may lower the
interrupt level, and it reaches no function without a frame record and
without its one coverage review (the stack check's coverage), as a task
stack's; a proven bound takes `align16(ceil(bound * (100 + margin) / 100)) + guard`,
with the margin the image names for this stack of this hart (`margin-percent`, zero included)
or else the policy's `stack_margin_percent`; a hart whose bound is not proven takes the size
its image declares (`bytes`) plus its guard, with no margin added. What an image says of each
stack of each hart is its one table
([the harts and their stacks](../build/README.md#the-harts-and-their-stacks)). A size
has one source: a hart with neither a proof nor a declaration fails the
build naming the key and the hart, and a declaration for a hart whose bound
is proven fails naming the proof. The diagnostic flag of a probe build
changes neither. The guards are the stack policy's (`isr_stack_guard_bytes`),
placed unless the image declines a hart's (`guard = "declined"`: zero guard bytes). Hart 0's stack is rounded to hart 1's
placed guard so that the guard is aligned; what limits a stack is the SRAM, and stacks that do
not fit fail with their figures. The SRAM left for strict code is counted
from the selected sizes, so the placeholder does not change the result.
Guard coverage and unknown reachable frames are reported in the guard table, never
gates.
A hart whose interrupt stack the image policy declares
unused (`[core.N.interrupt_stack] unused = true`), or a launch template the
image does not declare in its `harts`, gets 0 bytes in both links and takes
no part in the sizing.

Before the first link it writes the link's part of the runtime's script beside the
specification, which it adds to the linker's search path
(`oer_build_chip_render::parts`): `link.x`, each hart's stack sizes and guards (the image's allocations
or the policy's analysis placeholders) with no strict section; and
`path-in-sram.x` and `path-in-order.x`, empty.

**The path of the image's role**, where the image asks for one
([image build](../build/README.md#the-path-of-a-roles-frames)), is found in the first link: the functions by their
names without types, and those that are inlined everywhere by the DWARF. The second link takes the two lists, a line
`*(.text.<symbol>)` a function; strict code is in neither, for it has its place. A role of which no case has 90 % of what runs found fails
the link, with the largest functions that are missing.

One second link rewrites `link.x` with each used hart's
`ISR_STACK_HART<N>_BYTES` and the strict code and the data it reaches, each
input section selected from its file
([image checks](../checks/README.md)). No value is a `--defsym`. The final ELF's bound must equal the first
link's: nothing the second link does changes a frame or an edge, so a
difference is a fault of the analysis and fails with both bounds. A proven
bound with its margin must fit the actual allocation minus guard. There is no
third link.
The final ELF carries the actual guard size, including zero; the runtime arms
only a present guard. Linker assertions and checks enforce the NAPOT alignment
of each present guard. `Interrupt guards` reports negative spare and unknown frames
without failing a build or a run.
The first MTVT table requires 256-byte alignment, so `.isr.text` starts on
that boundary; the gap after `.isr.stack` is at most 255 bytes and is not
included in either section.

Each used hart's task stack follows the same rule in the same two links.
The first link places it at the policy's `analysis_stack_bytes`, with
zero guards. The second link passes `STACK_HART<N>_BYTES` and
`__runtime_stack_hart<N>_guard_bytes`. A task bound is proven when it
is complete and reaches no function
without a frame record and without its one coverage review (the stack
check's coverage); a proven bound takes
`align16(ceil(bound * (100 + margin) / 100))` (at least 16 bytes); a hart
whose bound is not proven takes the size its image declares for it (`stack = { bytes = … }`). A size has one source, as for the
interrupt stacks: neither a proof nor a declaration fails the link naming
the unresolved sites and the key, and a declaration beside a proof fails
naming the proof. The guard (`stack_guard_bytes` of the policy, placed
unless the image declines the hart's) lies
below the stack's bottom, its start aligned to its size within the section of the
stack's region: `.stack` in PSRAM or `.sram.stack` in SRAM, each hart's where the image
names it (`region`) or else where the chip's `[memory] stacks` does; trigger 0 watches it. After the second link a proven
bound must equal the first link's and fit the allocation; otherwise the link
fails with both bounds and attempts nothing further. The image's placement
range for the stack is then exactly the linked size.

`strict-placement.toml` retains first-pass bounds, selected sizes and their
sources, together with the final ELF/input fingerprint. `interrupt-stack.txt`
reports final bounds, margins, guards, allocations and size sources per hart.
The checks read actual storage from the ELF. A stand run compares the depth that each
stack of the program reached with its bound, and fails where it went deeper
([harness](../../../hil/host/harness/README.md)).

The runtime's `runtime.x` places the stacks from the fact
geometry. It contains all N IRQ/task ranges and their assertions; a zero
allocation reserves no storage. The runtime's generated address tables
use that same geometry. `strict-placement.toml` keys task selections by hart,
and the final pass verifies the complete inventory and each bound separately.
