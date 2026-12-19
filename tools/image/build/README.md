# Image pipeline

`oer-tools-image-build` is the one image pipeline of the repository: `build(ImageSpec)
-> ImageBundle`. `cargo fw` ([tools/image/cli](../cli/README.md)) and the HIL harness
(`tools/hil/harness`, for a scenario's image) build every image here; nothing
else compiles, checks or encodes one. `images` resolves an image by its
directory in `examples/`, `hil/images/` (named `hil-<directory>`) or
`hil/probes/` and gives its spec and
bundle to both. Every image builds with the `firmware` profile against
the workspace's one `Cargo.lock` (`--locked`).

## Code-generation preconditions

The compiler setup in `src/compiler.rs` pins the conditions required by the
[compiler's classes](../stack/README.md#code-generation-preconditions) for
every Rust image build, including bootstrap and probes: an indirect site
takes the classes of the instance whose body holds it, so no body may stand
for two instances.

- `-Zmerge-functions=disabled` keeps two instances with identical code in
  two bodies.
- No `--icf` option may reach LLD, including `--icf=none`; its default is off.

The pinned stable toolchain accepts the unstable MergeFunctions flag through
this setup's image-only `RUSTC_BOOTSTRAP=1`, alongside the existing stack-size,
move-limit and shared-generics flags. A compiler-driven test checks that two
identical callback wrappers with different source traits keep distinct code.

Cargo's encoded rustflags take precedence over ordinary `RUSTFLAGS`. The
setup reads the effective input, appends the required flags, validates the
whole argument list, and passes it as `CARGO_ENCODED_RUSTFLAGS`; probe cfgs
extend the same list. Argument boundaries are retained, including spaces in
LLVM options and linker paths. Conflicting settings return a typed
`oer_tools_image_checks::codegen::CodegenPrecondition`, even if a later flag would
override them. Explicit passes that re-enable merging are also refused. The [image linker](../linker/README.md) checks the actual expanded
link command, including build-script options and nested response files.
These checks are unconditional; selecting reported image gates does not
relax them.

## The harts' extensions

Every Rust image build (runtime, bootstrap and probes) is compiled for the
whole standard set of its chip's harts. `src/target_features.rs` reads the
chip facts' `isa` and passes every name it holds beyond the Rust target's
letters as one `-C target-feature`, after the flags above: on the ESP32-S31
`+zifencei,+zcb,+zcmp,+zcmt,+zba,+zbb,+zbs` beside the target's `imafc`.
No name of the standard the harts hold is left out, `zcmt` among them. The
vendor's extensions (the facts' `vendor-extensions`) are not names of the
standard and are not passed.

- `core` and the compiler's builtins are the toolchain's, compiled for the
  target alone. Every name of the set changes instructions and none the
  ABI, so they link with code compiled for the set.
- The pinned compiler warns that `zcmp` and `zcmt` are "unknown and
  unstable" features, once for each crate it compiles; the warning stops
  nothing.
- Zcmt's `cm.jt` and `cm.jalt` come from no compiler: they are a linker
  relaxation that no linker of ours performs, and a program that holds
  them must set the CSR `jvt` before the first. The decoder names their
  encoding (`Undecoded::TableJump`, in a set with Zcmt) and decodes it into
  no instruction; the [stack analysis](../stack/README.md)'s sweep refuses
  an image that holds one in a function's code, with the instruction and
  its address, so a toolchain that begins to make them stops the build
  instead of running without `jvt` set up. Using Zcmt (`jvt`'s set-up and
  take-down, the table read by the analysis, the call graph's rule for it)
  is not supported; the instruction is decoded when it is.

## The linker's relaxation

The same `-C target-feature` ends with `+relax` (`RELAX` in
`src/target_features.rs`), for every image whatever its harts hold. The
compiler then marks each call and address it writes with
`R_RISCV_RELAX`, and each alignment of code with `R_RISCV_ALIGN`; the
image linker (`rust-lld`, whose relaxation is on by default) rewrites a
call within ±2 KiB as `c.jal` and one within ±1 MiB as `jal`, and `tail`
as `c.j` or `j`, keeping every marked alignment. On the ESP32-S31 a call
within one memory (SRAM or flash) is within reach; a call between SRAM
and flash lies beyond ±1 MiB and stays an `auipc`+`jalr` pair.

- `--no-relax-gp` is passed beside `+relax` (`NO_RELAX_GP` in
  `src/compiler.rs`): a load or address within ±2 KiB of
  `__global_pointer$` would become relative to `gp`, which every context
  would then have to hold and the stack analysis would have to read as a
  constant. The linker's default is the same today; the flag states it,
  so that a changed default cannot turn it on unseen. Each entry still
  installs `gp`, under `.option norelax`.
- Hand-written assembly whose bytes or distances are measured lies under
  `.option norelax` (the trap entries of the runtime's `vectors.s`, the
  boot hart's start up to its stack and copies); its calls stay pairs.
- `core` and the compiler's builtins are the toolchain's, compiled
  without `relax`: their calls stay pairs.
- A function's size (`.size` by `.` arithmetic) and the line and frame
  tables (`R_RISCV_ADD*`/`SUB*`) are resolved by the linker after it
  relaxes; the image's analysis reads the final ELF.
- The image's analysis reads `jal` and `c.jal` as calls and `j`/`c.j` out
  of a function as tails, as it reads the pair (the stack sweep, the
  recursion proof, the bootstrap's hand-off), and `R_RISCV_RVC_JUMP` is a
  jump as `R_RISCV_JAL` is.
- The pinned compiler warns that `relax` is an "unstable feature", once
  for each crate it compiles; the warning stops nothing
  (`tests/toolchain.rs` holds the marked calls and the warning).

## Contract

An `ImageSpec` names the purpose (`Flash` or `Analysis`), the tree
(`root`: a checkout or a worktree), the
chip, the application crate (package, binary, features), the stack
policy, the layout seed, the variables the runtime's build sets or removes
(runtime configuration), the caller's builder packages and
extra policy files, the bundle directory (every build compiles in the checkout's
`compile_cache()` of its instrumentation classes) and the checks (`Gates` of `oer-tools-image-checks`): which
run, what the interrupt checks require (`Required::Product`, or
`Diagnostic` for diagnostic images), an optional audit of the runtime ELF (HIL's
observer placement), and which requested checks must pass (`Enforced`).
`Enforced::All` enforces every requested check, including the caller's audit;
`Only(BTreeSet<Check>)` enforces only the named built-in checks;
`Reported` turns failures into warnings containing `reported only`.
`Gates::all` and `Gates::of` select `All`; a default `Gates` selects `Reported`
and requests no checks.

Every staged build additionally requires the bootstrap's cache-off placement
audit, independently of `Gates` and `Enforced`. All linked executable sections
and ordinary constant sections must be in the chip's internal SRAM. The
explicit flash payload and tuning-reference sections remain flash sources.
Every allocated flash section must have an exact allowlisted metadata/payload
name and non-writable, non-executable flags; unknown sections fail regardless
of their names. See the [image checks](../checks/README.md).
This audit runs on the actual bootstrap ELF, including a Cargo-cached ELF,
before encoding any flash files; a diagnostic `run` cannot turn its failure
into a warning. `bootstrap-placement.txt` records the result.
The encoded ESP application's mapped segment count must also satisfy the
chip's `[boot-chain] mapped-segments` loader contract; `bootstrap-loader.txt`
records it before any application bytes or bundle are published. On S31,
payload and tuning reference supply two read-only mappings in the unified
D/I window. This grants no executable-flash exception.

| Caller | Enforcement | Required checks |
| --- | --- | --- |
| `cargo fw build`, including `--analysis` | `Only({Interrupts})` | Interrupt stacks; frames and panic budgets in runtime/bootstrap are reports |
| `cargo fw run` | `Reported` | None |
| HIL image builds | `All` | Every requested check and audit |

App builds report frame sizes, panic inventories, stack bounds, the
bootstrap-stack bound and placement. Frame and panic thresholds produce
warnings under every enforcement policy, including HIL's `All`. Missing or
malformed panic-budget metadata is a configuration error.
The staged build/run pipeline also enforces the hart-local critical-section prerequisite:
`[package.metadata.open-radio] critical-section-hart = "boot"` selects the boot
hart from facts; an explicit hart ID selects that used hart. The image's declared
foreign task, interrupt-table handler and exception roots must have complete
resolved paths excluding linked critical-section entries, including inline copies.
`critical-section.txt` records the result.
This prerequisite and unused-hart containment apply even when optional checks
are reported or absent. `[package.metadata.open-radio] harts` (hart IDs or
`"boot"`, the boot hart required; absent, the boot hart alone) names the harts
an image runs: each declared secondary uses its stack policy's launch template
(`StackPolicy::for_image`), and every undeclared template stays unused. The
image linker's analysis specification carries the same set.
`cargo fw probe` emits reachability reports only, even for runtime-linked binaries;
it does not run this gate. Its stacks are sized as an image's: a proven
bound, else the size the probe declares.
`cargo fw flash` uses an existing bundle without rerunning its checks.
For app `build`, a `partial + ?` interrupt stack, an exceeded budget or an
unadmitted assumption fails the build and CI; a bound conditional only on
the admitted executor invariant passes with a warning. A task stack follows
the interrupt stacks' rule of size: a proven bound (or one conditional on an
admitted assumption) sizes it with the margin, at link time by the image
linker (see the [image linker](../linker/README.md)); a task stack whose
bound is not proven takes the size the image declares, `stack = { boot
= <bytes>, 1 = <bytes> }`, its unresolved sites listed in
`runtime-stack.txt`; neither, or a declaration beside a proof, fails the
link. `runtime-stack.txt` names the source of each size; the stack check
after the link is reported. The task stacks' guard is the image's
choice, `stack-guard = "placed"` (the default) or `"declined"`. Any other
value of these keys is an error. HIL retains its
`Product`/`Diagnostic` interrupt policy according to image class: diagnostic
images report strict/executor-task code placement violations and breaches of the
hardware class as warnings; other images
enforce them.

The chip profile's boot kind selects the pipeline:

| Boot | Module | Bootloader and partition table |
| --- | --- | --- |
| `staged` (esp32s31) | `staged` | The ROM-readable DIO bootloader from the `espflash` library's resources, the partition table the image pipeline writes from the chip facts' rows of the flash map's table, the `ota_0` selection |
| `esp-idf-bootloader` (an ESP-IDF catalog image) | `esp_idf` | The catalog project's own bootloader and partition table, built against the pinned ESP-IDF (`esp_idf::catalog`, `esp_idf::idf`); its `flasher_args.json` must place them at the flash map's offsets; the flash map is the chip profile's, or for an ESP-IDF peer chip without a profile (`esp32c5`) its `chips/<chip>/facts/flash.toml` |

An application package names the highest hot level it takes,
`[package.metadata.open-radio] hot = N` (1 to 3, the levels `#[hot(N)]`
takes; absent, none). A probe declares it the same way. The pipeline
passes it to the image linker, which places those levels in SRAM
([code placement](../../../docs/memory.md#code-placement)); the image's
record (`report.json`) gives each level's bytes as the section `.hot.<N>.text`.

An application package may declare instrumentation classes in its manifest,
`[package.metadata.open-radio] instrumentation = ["trace"]`: `trace` (what
happened and execution cost: values and events collected by the image),
`debug-control` (knobs that force execution paths), `fault-injection` (a
one-shot fault on a real path, nothing else) and `cpu-load` (each hart's
idle account: two clock reads and three stores a wake, nothing a poll or a
frame). The
pipeline reads the declaration with `cargo metadata` and compiles the
runtime and the bootstrap with the classes' cfgs (`oer_trace`,
`oer_debug_control`, `oer_fault_injection`, `oer_cpu_load`) in a compile cache of their own
(`target/fw/cargo-<class>-…`); an image that declares none compiles none, in
`target/fw/cargo`. Probes are no class: `cargo fw probe` sets
`cfg(oer_probe)` for its own builds alone, no production crate reads it, no
crate has a probe feature, and production has no item only a probe uses.

A feature of the application package may bring classes of its own, in a
table of its name beside the package's list:
`[package.metadata.open-radio.features.<feature>] instrumentation = [...]`.
The build's classes are the package's list and those of every feature the
build enables (`manifest::enabled_features`: the asked ones, the defaults
unless `--no-default-features`, and what each enables of the package's own
features, transitively). A class the pipeline does not know, in the
package's list or a feature's, fails the build with its name and where it
was declared. The bundle's provenance records the enabled features and the
resulting classes (`BuildChoice`), and two summaries whose choices differ
are incompatible: `cargo fw sizes` refuses to compare them.

An image build fills an `ImageBundle` (format and contents:
[`oer-tools-image-bundle`](../bundle/README.md)) with the files below the bundle's
own, and records `purpose: Flash` or `Analysis`.

Every link using the staged runtime script (`-Truntime/link.x` from
`configure_runtime`) requires an `OER_IMAGE_INTERRUPTS` specification and
runs the final check's analysis after the first link. It links once more
to place strict cached code in SRAM and size IRQ stacks independently by hart
([image linker](../linker/README.md)). The final ELF is analysed again before
fingerprinting; its bound must equal the first link's, and a proven bound
plus the image's rounded-up margin must fit the actual allocation minus its
guard, without another link. Without the specification the linker
fails with the bin name and instructions to use `cargo fw build`,
`cargo fw probe` or `cargo hil`. Links using another script ignore a supplied
specification and produce no analysis part or placement record.
The link's part `link.x` selects the strict sections after `.isr.text`,
`.critical.rodata`, `.critical.data` and `.critical.bss`; with none
selected the second link is the first. A cached runtime link is reused only when the SHA-256 fingerprint
in `strict-placement.toml` matches the final ELF, image linker, specification
and analysis inputs, and `link.x` selects exactly
the placement record's sections. A link Cargo reports Fresh runs no linker: the record
and parts (`image.x`, `link.x`) the last build left in the output, read before the build
empties it, are validated and written into the output again. Only a
mismatch invalidates the runtime package through Cargo and rebuilds it once;
dependencies remain cached. A second mismatch fails the build. The bootstrap
has no such invalidation or interrupt analysis; its cache-off placement audit
always runs before encoding. The existing interrupt check remains final.

`cargo fw probe <package>` supplies the same specification, with the harts
the probe declares, and uses the same fingerprint check and single rebuild. It keeps `image-linker.toml`,
the two parts (`image.x`, `link.x`) and `strict-placement.toml` in
`target/fw/probes/<package>/`; compilation stays in the separate
`target/fw-probe/` cache with `cfg(oer_probe)`. Cargo's executable artifacts,
including Fresh binaries, identify which linked ELFs carry the runtime
script's `__runtime_image_start` boundary and need fingerprint validation.
Standalone probe bins in the same package do not run the analysis or overwrite
the runtime's fragment and placement record.

A build takes its output's lease (`.<name>.build.lease` beside it: a second
build of the same output is refused at once with `another build holds
<output>: run this build again once that build ends`, exit code 1; the
kernel's lock keeps no holder, so the refusal names none), empties the output
and writes the bundle there, its manifest last
([publication](../bundle/README.md#publication)). A build that fails or is cut
short writes no manifest: the output keeps its `build.log` and, when a
requested check failed, the image's record (`report.json`) with each gate's
verdict, and loads as no bundle (``image `<name>` is
not built``) until the next build of that output writes it again.
A catalog ESP-IDF build's bundle is made around its application and the
bootloader and partition table of its own build, so a foreign application is
flashed the same way.

## Flash map

Each chip's `chips/<chip>/facts/chip.toml` `[flash]` table
([`oer-tools-chip-facts`](../../../tools/chip/facts/README.md)' `FlashMap`,
with the flash size of the chip's module) holds the
bootloader and partition-table offsets and the path of the chip's one
partition table (`chips/<chip>/facts/partitions/`), which the facts read
(`PartitionTable`, the one reader of the CSV): its one application partition
is where an image's application lies and its one OTA data partition where
its selection lies. The S31
uses staged boot; its profile supplies the staged flash map. An ESP-IDF peer chip without a profile (`esp32c5`) names the same map in `chips/<chip>/facts/flash.toml` (schema 3), whose table the pipeline reads with the same reader; a chip has one or the other. The flash map is host data: no target code reads it (the
bootstrap finds its payload through the flash MMU). A bundle's manifest
records the offsets resolved from it (`FlashOffsets`), not the map.

## Encoding

Every flash file is encoded at build time with the `espflash` library
(`encode`): the application in QIO at 80 MHz for 16 MB with 64-KiB MMU
pages, the bootloader separately in the ROM's DIO (`rom_bootloader` checks
the segment checksum and digest). `espflash` reads no partition table: it
encodes with its default one, whose rows reach neither output, and the
pipeline audits the application against the facts' application partition.
The local `encode::partition_table` module writes the binary table from the
facts' rows (`oer_tools_chip_facts::PartitionTable`, which reads the CSV:
explicit offsets and sizes, decimal/hex numbers and K/M size suffixes, the
named subtypes `factory`, `ota_0` through `ota_15`, `nvs`, `ota` and `phy`,
numeric byte subtypes, the flags `encrypted` and `readonly`) and checks the
binary table of a catalog ESP-IDF build; `espflash` remains the image
encoder and a stand host tool, including its transitive dependencies. The
build needs no `espflash` executable.

Binary entries use bounded `oer-portable-wire` cursors and typed fields. The writer emits
an MD5 record and erased padding; the reader accepts the format's optional MD5,
verifies any MD5 present, and requires an erased end marker. Unknown flag bits
and all label bytes survive a binary round trip. Invalid input returns typed
errors, including unknown types, overflow, overlaps and malformed records.
Format facts are sourced beside the implementation from the ESP32-S31 ESP-IDF
pin in [`chips/esp32s31/vendor/artifacts.toml`](../../../chips/esp32s31/vendor/artifacts.toml).

The application must fit its partition; at 90 % the build warns.

## Gates

The image build pipeline invokes the gates in `oer-tools-image-checks`.
[`oer_tools_image_checks::stack`](../checks/src/stack.rs) implements the runtime
stack gate (`audit_runtime_stacks`) and the bootstrap stack gate
(`audit_bootstrap_stack`). The checks analyze each ELF once with
`oer-tools-image-stack`, the pinned ROM and its summaries, and resolve
indirect sites with the same facts (waker vtables, function-pointer field
types). The runtime's task and interrupt gates share that analysis.
The `frames` report shares it too, and the bootstrap's frame and stack checks
share one bootstrap analysis. Every record in `Image::stack_sizes` is checked,
whether or not the function is reachable, against the same `max_move_bytes`
that configures the compiler's move reporting threshold. Oversized frames
and frames exceeding their exception ceilings produce warnings. Invalid or
stale exception declarations remain configuration errors.
Exceptions in `[[frame_exceptions.runtime]]` or `[[frame_exceptions.bootstrap]]`
name one exact demangled implementation without hashes, with concrete generic
arguments, its current-code reason and an initial ceiling of its measured
frame plus 64 bytes. A key matching multiple implementations or none fails; aliases
at one address count once. A frame at or below the move limit makes its
exception stale and requires removal. Ceilings are reporting references.
An extending policy can append exceptions without
changing its base's other settings. Absent functions must not retain exceptions.
The [checks README](../checks/README.md) specifies the key and policy format.
The separate frame reports list counts, current frames, ceilings, spare bytes
and reasons, including warnings or configuration errors. This report changes no compiler
flags, frame coverage, IRQ guards, stack allocations or stack bounds.

The policy is a chip's `chips/<chip>/facts/stack.toml` (schema 6), extended
by the HIL target's policy. A secondary hart runs only in an image that
declares it, from its launch template's root (the image's
`secondary_entry!`), where it may run its own executor's tasks. Each stack names the function that
runs on it from its top (its root, by symbol), its storage (a sized symbol, or a
linker script's bottom and top symbols); the bootstrap's stack also names
`minimum_free_bytes`, which the root's worst-case call chain
(`Analysis::bound_with`) must leave free. A runtime stack keeps no such
reserve: its bound sizes it. The runtime's root is `runtime_main` on the boot hart's task stack, which
the platform runtime's assembly enters at the stack's top; the bootstrap's is
the staged bootstrap's `bootstrap_main`. A root the image lacks fails, as does a stack
without storage.
A task bound that reaches a function without a frame record and without its
coverage review is not proven either: its image declares the stack's size.
A task bound of a stack the image declares may be `partial + ?`: an
executor's task polls and trait objects leave sites no fact resolves. It
passes with a warning when the part it proves fits the declared size, and the
report lists every unresolved site with its reason and function; runtime
stack painting is the stand's report of the exercised call chains against
the bound. Unused harts link zero bytes for both stack kinds.
The gate also fails an ELF without `.stack_sizes`
records and every function of `oer-tools-image-stack`'s inventory without a record
that `stack-coverage.toml` does not review exactly once (assembly, vector data,
compiler runtime or a linker script's section label; a review supplies no
frame). The analysis of one image runs within
`oer_tools_image_checks::stack::budget`: 10^9 work units, 512 MiB of working memory
(everything the analysis of the image and its ROM holds, as the budget's
rustdoc lists it) and 5 minutes, chosen from the measured
analysis of every image class; running out fails the gate
with `ResourceLimited`. Reports go to
`runtime-stack.txt` and `bootstrap-stack.txt`: what the analysis used of its
work units and working memory, coverage, then per stack its bound (proven,
conditional or partial), budget, headroom, deepest path and unresolved
sites.

[`oer_tools_image_checks::interrupts`](../checks/src/interrupts.rs) implements the
runtime's interrupt gate. It bounds each hart's interrupt stack from the
shared runtime analysis, using the chip profile's `[rom]` ELF and reviewed
summaries and its `[memory]` map and `[interrupts]` contract. The ROM comes
from the chip's pinned vendor artifacts; a missing or changed ROM is an error.
The analysis reports every hart as a bound or `partial + ?` with its holes;
the gate's policy, `Required`, decides what passes: `Product` (product images)
fails unless every bound is known, `Diagnostic` (diagnostic image classes,
whose observers the product does not carry) also passes a `partial + ?` hart
with a warning. Either way the bound, or the proven part, must fit the usable stack
with the contract's margin, and every table entry's slot symbol and the
handler it calls must lie in SRAM (the slot's own direct calls: a call site no
inlined function owns, by the DWARF). A hart with a bound is `proven`, or
`conditional` on the assumptions it names; the gate admits only the executor
invariant (`ADMITTED`), each assumption until a change proves it. Every copy
of a CLIC level or route writer must run where the contract's
`LEVEL_WRITERS` allows, and no handler may lower the running level. The copies
are read from the DWARF by the writer's name: the check rests on no two
functions being one body, which `-Zmerge-functions=disabled` and the refusal of
LLD's `--icf` hold; the build refuses an image without the first
(`oer_tools_image_checks::codegen::rustflags`), the image linker one with the
second (`codegen::linker_arguments`). Over the
code every interrupt level reaches, a floating-point instruction fails (the
handlers run with the FPU off); calls into the panic machinery and functions
in cached memory (flash, PSRAM) are listed. It writes all of this, each
hart's levels and their critical paths to `interrupt-stack.txt`.
Each hart's exception bound (including its entry frame) plus the largest
own function frame reached at any of its levels, including the exception
and executor tasks, is compared with that hart's guard, the stack policy's
`isr_stack_guard_bytes`: S31 hart 0 has 4096 bytes and hart 1 has 1024.
Guard findings are reported, never gates in build, run or analysis. The image
linker exports the physical guard as `__runtime_isr_stack_hart{hart}_guard_bytes`;
the runtime arms its trigger from that absolute symbol.
The IRQ stacks occupy a separate NOLOAD section at the start of internal
SRAM, before ISR code. A guard is NAPOT-aligned at its stack bottom, and
hart 0's stack is rounded to hart 1's guard. The guard is the image's choice:
`isr-stack-guard = "declined"` under `[package.metadata.open-radio]`
(`"placed"`, the default, otherwise) places no guard bytes, rounds no stack
and compiles no arming code (the runtime's build script reads
`OPEN_RADIO_ISR_STACK_GUARD`, which the pipeline sets from the key). Such an
image loses the watch: an overflow of hart 0's stack runs below the SRAM's
start and one of hart 1's into the top of hart 0's stack, unreported; the
guard table's line for each hart says so. There is no shared
guard-size constant and no maximum. A stack with a proven bound takes
`align16(ceil(bound * (100 + margin) / 100)) + guard`; the margin is the
stack policy's `stack_margin_percent` (10) unless the image sets
`stack-margin-percent` under `[package.metadata.open-radio]` (a whole
number of per cent, zero included, one figure for both kinds of stack). A hart whose bound is not proven, in any
build, a probe's included, takes the size its image declares,
`isr-stack = { boot = <bytes>, 1 = <bytes> }` (the bytes above the guard,
harts named as `harts` names them), plus its guard; neither a proof nor a
declaration, or a declaration where the bound is proven, fails the build.

An image that installs a trap entry of its own in place of the chip's, for
a window it opens and closes itself, declares it under
`[package.metadata.open-radio]`: `installed-trap = [{ entry = "<function>",
installer = "<function>", holder = "<object>" }]`, `holder` (an object whose
every word is the entry's address, a vector table of its own) where it has
one. The link's analysis and the checks after the build hold it against the
image (`oer_tools_image_checks::roots::check_installed`): `entry` and
`installer` are functions; every word of `holder` is `entry`'s address;
`entry`'s address is made only in `installer` or in `holder`, and
`holder`'s only in `installer`. The census then counts `entry` as declared
and `holder`'s words as its declaration's, and `entry`'s depth joins every
bound of the image, since it may be taken on whatever stack is current
(`tools/image/stack/README.md`).
The SRAM limits the stacks. `interrupt-stack.txt` reports the bound,
percentage margin, guard, allocated bytes and source per hart; the usable
budget is the actual linked allocation minus that hart's guard. A task stack
takes the same margin; its guard lies below it, apart from its bytes.
The debug trigger
catches a write into the guard, not a change of `sp`: a function may lower
`sp` by its whole frame before writing, or skip the guard with a larger frame.
The report lists the guard, exception bound, largest frame and function,
their sum and the spare bytes for each hart. A frame on a path other than
the deepest path still counts: reachability is the union of `Bound::reached`
at every level and the exception. Both `Required::Product` and
`Required::Diagnostic` report coverage violations and functions with unknown frames;
negative spare remains visible in the table.
Its placement summary lines separate strict code in cached memory by hart/level
from executor task code in PSRAM and name the task roots. A level's class is
its table entries' (`oer_chips_family_platform_interrupt_table::Class`): the level of an `Executor`
entry is the executor's, every other level is hardware. Only an executor's
level has a task boundary; it comes from
the executor's task poll sites (`task_poll_sites`) through `Analysis::reached_cut`; each level
uses the same interrupt routes as its stack bound. Strict code, including the
exception and panic paths, must lie in SRAM/ROM; executor tasks may also use PSRAM,
while cached flash fails on both sides under `Required::Product`.
`Required::Diagnostic` reports these placement violations and code outside
the permitted regions as warnings, one per kind and hart/level, with function
and byte counts and a reference to `interrupt-placement.txt`. Handler entries
outside SRAM, cached panic code and cached panic-hook data still fail under
both policies. A function with any strict path keeps the strict requirement.
The summaries also count sized data objects referenced
statically from resolved handler code and usable/placed/free SRAM. Full lists in
`interrupt-placement.txt` sort cached functions by size with `strict`/`task`
classification, total them by the first path component of their demangled names,
show strict SRAM/ROM/cache totals and root paths to strict cached functions,
and name every data reference and object.
Code targets are excluded from the data count; aliases with the same address and
size count once, and an interior address counts the whole object. References
without a sized data symbol remain visible and contribute no invented size.
SRAM usage is the union of the placement contract's SRAM ranges and allocated
SRAM sections, including NOLOAD interrupt stacks and DMA. Overlaps count once;
the contract is the whole internal SRAM, the ROM's reserves included (the chip
facts' `[memory] internal-sram`). These are static byte counts of
resolved paths, without relocation alignment or dynamically addressed data;
data and SRAM measurements do not participate in a gate's verdict.
Independently of the installed interrupt handlers, it also follows linked
compiler panic entry points, the platform panic handler and the optional
image panic hook. A resolved callee in cached memory fails the build under
both interrupt policies, so a panic helper or hook cannot silently move to PSRAM.
The hook and its callees also must not statically reference cached memory:
the retained ELF relocations reveal globals, lookup tables and anonymous
constants introduced by the compiler, including constant-copy initialization.

The image compiler flags have one owner, `compiler::configure`, which a
stack policy parameterizes through `compiler::of_policy`:
`-Z emit-stack-sizes`, `-Z move-size-limit` (the policy's `max_move_bytes`) with `-W large-assignments`,
`-Z share-generics=y` and the C/C++ `-fstack-size-section`. Moves above the
limit emit compiler warnings; the limit does not reject them. No
`.cargo/config.toml` of the repository carries Rust flags (Cargo reads those
from the directory it runs in, not from the manifest's, so image builds from
the repository root would never see them). It sets `RUSTC_BOOTSTRAP=1` on the
image's Cargo command alone, only for those `-Z` flags on the exact stable
toolchain `rust-toolchain.toml` pins. Images build without frame pointers;
the staged runtime records panic diagnostics for next-boot reporting
without a frame-pointer walk.

The same setup builds the pinned [compiler-facts wrapper](../compiler-facts/README.md)
and installs it through `RUSTC_WRAPPER`, with an exact workspace-manifest
filter from `cargo metadata`. Dependencies outside the workspace, host build
scripts and proc macros run ordinary rustc with unchanged arguments. The
wrapper preserves Cargo artifact hashes and the image compiler flags.
`rustc-dev` is a component of the pinned toolchain for both host and chip CI.

CI uploads the `*.txt` and `*.json` reports of every image it builds as its
run's `image-reports` artifact, also when a later build fails.

Compiler facts are an input of the link. The wrapper writes each crate's
taken sidecar before code generation and, beside the output of a crate
that links, the list of the crates that link holds
(`tools/image/compiler-facts`). The runtime link's stack analysis
assembles its fact from that list, and every staged app and HIL image has
`taken.json` beside its ELFs (`src/taken.rs`): the fact of each link the
build made (`links`, each with its stage and binary), assembled from the
same list by the same function, `oer_tools_image_stack::taken::assemble`
(`tools/image/stack/README.md`, "A link's taken fact"). A sidecar is its
archive's when it names the crate hash the list names; a unit whose
sidecar is missing, unreadable or of another build is named in the fact
and invalidated by its Cargo unit, a dependency's by its package id's
name, and a binary without its list by its own.

Every staged app and HIL image has `large-values.json` and `large-values.txt`
beside its ELFs; probe reports are in `target/fw/probes/<package>/`. These
report monomorphized MIR locals, temporaries, arguments, return slots and
call operands above the policy's `max_move_bytes`, with full instances,
concrete types, sizes and outer macro call sites. Static allocations are
excluded. The report is separate from image checks and does not reject an
oversized value. It describes pre-LLVM values, including values LLVM later
removes; it supplies neither final frames nor call-chain bounds.

Coverage lists the checked workspace units, host units and unchecked
nonworkspace dependencies for runtime and bootstrap separately. Hashed
sidecars remain at the compiler artifacts. Each image reads Cargo's actual
artifact messages, including Fresh units, and checks the tool identity,
limit and workspace manifest. Cargo metadata supplies the configured
`build_directory` for dependency outputs and fingerprints, independently of
the target directory containing final uplifts. Sidecars must also postdate every compiler
output, so an ordinary rebuild after a source edit cannot reuse older facts. Cargo's binary uplifts select the hashed sidecar by file identity; copies
across filesystems require a unique byte-identical hashed output, rejecting
ambiguous variants. Copy timestamps do not replace compiler-output freshness. The
full ELF digest verifies the contents. Even byte-identical feature variants
retain their own facts.
Missing or stale facts invalidate only the affected units' fingerprints in
that image cache (the workspace packages' for large values, a link's
units' for taken facts), then rerun Cargo once. A remaining missing
report or inspection error is explicit. The image JSON envelope and each
crate's compiler facts have independent schema versions.

The stage-two header, checksum and address map come from the
[platform layout](../../../chips/family/platform/layout/README.md), which application
build scripts also use to configure the linker.

The staged runtime's placement audit (`staged::placement`) checks the
PSRAM/SRAM placement contract of the
[platform layout](../../../chips/family/platform/layout/README.md) and that each
PSRAM trap and interrupt entry first swaps to its SRAM stack; the caller's
audit runs beside it.

A stack policy that names no stacks sets the move and per-function frame limit:
the image is compiled with every image flag and has no whole stack to bound. Staged S31 images
name their stacks and pin their ROM inputs.

## Exclusion

Build exclusion has one mechanism, the foundation's file lock
(`oer_tools_os_process::lock::FileLock`, shared or exclusive): one build at a
time in the shared compile cache (`exclusion::compile_cache`, `<cache>/build.lock`,
waiting, held from the Cargo run until the ELF is copied out), one
build per output (`exclusion::Lease`, refusing; `exclusion::Building` holds it), the host's image build
slots (`exclusion::slot` under `host_build_root()/tokens`: half the cores, at
2 GB each), and the ESP-IDF cache (exclusive while its tree and tools change,
then downgraded to shared for the builds). Each site releases its lock
where its work ends; a release that fails after a bundle or an ESP-IDF
build is done is reported beside the result.

Run host regressions with `cargo test -p oer-tools-image-build`.

## Size summaries and verdicts

App builds (including `--analysis`) and HIL image builds publish the image's
record, `report.json` ([image record](../report/README.md)), next to
`runtime.elf` and `bootstrap.elf`, listed in `bundle.json`'s reports: the
build's provenance, each ELF's memory, and each requested check's verdict
(`passed`, `refused` or `report-only`) with the warnings the checks passed
with. A check that does not pass and is enforced fails the build after the
record is written. The memory observes the checks' existing image analysis;
it changes neither the compiler flags, the ELF nor the checks' verdicts. The
memory's format is specified in [the checks
README](../checks/README.md#size-summary-format).

```console
cargo fw sizes target/before target/after
```

This command recursively finds records in two output directories and builds
nothing; it reads their provenance and memory. Image sets and provenance must match: chip, package and binary, target,
compiler, profile settings, flags, features, purpose, configuration and layout
seed. Commit and dirty status identify the inputs; they need not match. Stack
policy source digests are retained so a policy edit remains reviewable.
Configuration values are SHA-256 digests, including explicit removals; stand
credentials are never recorded as plaintext. Checkout paths in compiler flags
are normalized to `$ROOT`.

The comparison prints a table per image, byte changes for each ELF, new and
removed functions/types, analysis resource use, per-image verdicts and the
overall verdict. `same` means no size, allocation, bound, hole, assumption or
section change; differing provenance commits and resource consumption alone do
not change it. `report` means changes that are only reported; both exit 0.
Errors (unreadable input, mismatched image sets, incompatible provenance)
exit 1.

The verdicts follow the "Sizes" rule in
[`CLAUDE.md`](../../../CLAUDE.md) and are decided in
[`sizes/compare.rs`](src/sizes/compare.rs). Every growth is `report`: the
numbers stay in the table and nothing stops. Growth of an SRAM section or of an
allocated stack (task or interrupt), and a section moving into SRAM, also get a
`GROWTH:` line.

Code growth is the **net** change in executable and read-only image contents
across the runtime and bootstrap, excluding linker filler and byte-verified
embedded copies of the runtime; shrinking contents offsets growth elsewhere,
including a move between sections. A writable PSRAM section is RAM in the
table.
Input-free linker filler carries no owned RAM or image-content budget. A new hole
on an interrupt path already fails `cargo fw build`. Executable and read-only
SRAM also contribute to net code. `NOBITS` reserves occupy RAM where
applicable but are not image contents.

Schema 2 records each section's class (`code`, `read_only`, `writable`, or
`filler`), memory kind and flags. The staged runtime's input-free zero tail is
recognized by the existing linker symbols `__runtime_data_load_end`,
`__runtime_image_start`, and `__runtime_payload_end`: the whole section must
span aligned data end to max(start + 1, image start + 64 KiB), contain only
zero bytes, and contain no sized input symbols or relocations. Bootstrap's
input-free page-alignment gap is likewise measured from
`__bootstrap_payload_end` to `__bootstrap_flash_tuning_reference_start`, verified
against ALIGN(4096), zero bytes and absence of input symbols/relocations within
that range. These partial-section filler ranges are recorded separately;
section names are not used. The bootstrap's embedded runtime is found by matching all bytes
of `runtime.bin` against its allocated read-only sections; its address, size,
section and SHA-256 are recorded and those duplicate bytes are excluded from
code. Bootstrap's own code and read-only data remain counted. `runtime.bin`
and `application.bin` sizes are printed separately.

A hole's identity is its demangled function, complete DWARF inline chain and
reason. Comparison retains the count of each identity: offsets only order
repeated sites. Moving a call inside a function adds no new hole; adding a
second call of an existing identity does. Every new occurrence is reported.
Completeness and assumptions remain visible in the report. New functions/types
are listed separately as additions/removals; a missing baseline is not a measured
zero-byte layout. Growth comparisons use matching keys. Types crossing the
256 B inventory boundary are therefore visible as new/removed. Multiple frame
implementations sharing a demangled name retain their sorted individual sizes.

### PR size table for an agent

When a targeted image comparison is authorized, build its base and head in
two output directories, with the same compiler,
flags, image configuration and profile. For example, from clean main build
`cargo fw build esp32s31-boot-smoke`, then copy `target/fw/esp32s31-boot-smoke` to
`target/size-base/esp32s31-boot-smoke`. Switch to the PR head, repeat the build and copy
the output to `target/size-head/esp32s31-boot-smoke`. Include the selected image's
bundles, or reuse captured bundles with matching provenance. Then run:

```console
cargo fw sizes target/size-base target/size-head
```

Include its table and verdict in the PR. Growth is reported; image-specific
limits remain the gates described above.
Different summary schemas are incompatible, even if both files would otherwise
have matching provenance. To reanalyse saved bundles without compiling or
linking, write new summaries to a separate directory:

```console
cargo fw sizes-refresh target/size-base target/refreshed-base --source-root /path/to/base-configuration
cargo fw sizes-refresh target/size-head target/refreshed-head --source-root /path/to/head-configuration
cargo fw sizes target/refreshed-base target/refreshed-head
```

The input can be one bundle or an output tree. It is read-only; refreshed output
contains only new records (`report.json`), each with the saved build's
provenance and its memory measured again, and its analysis `not-analyzed` with
the reason: the refresh runs no check. A saved build's `report.json` is read,
or, from before the record, its `sizes.json`. The command reads the original ELF and
binary files, preserves original build provenance, and uses the usual analysis
and its unchanged budgets. `--source-root` defaults to the current checkout;
it must supply the original chip configuration and stack policy (recorded
policy hashes must match). A separate checkout or an exported source tree can
supply historical configuration. Existing analysis reports are neither parsed
nor changed. `sizes.json` schemas 1 to 5 and the record's format can be
refreshed; comparison accepts the record's format only.
Schema 4 records no time limit in `resources`. Schema 3 records the build's
instrumentation classes; a refresh of a schema 1
or 2 summary, which did not, takes them from the source root's manifest for
the recorded package and features.
