# RV32 stack bounds

`oer-tools-image-stack` computes worst-case stack bounds of a static RV32 image from
its machine code, over the program model of
[`oer-tools-analysis-riscv-program`](../../analysis/riscv-program/README.md),
[`oer-tools-analysis-riscv-analysis`](../../analysis/riscv-analysis/README.md) and
[`oer-tools-analysis-riscv-lift`](../../analysis/riscv-lift/README.md). It reads the image through one
`ImageFacts` of `oer-tools-analysis-riscv-program` (functions with their aliases,
executable ranges, read-only words, sized data objects, relocation-visible
address uses, checked address words and `.LJTI*` labels, parsed once) and its frame records, relocations
and DWARF through [`oer-tools-analysis-elf`](../../analysis/elf/README.md), whose RV32 relocation
table decides which relocation is an address word or a control transfer.

## Code-generation preconditions

The Waker rule in `src/wakers.rs` selects a vtable slot from the innermost
DWARF scope at the unresolved call, or at every reaching target load when
the call's scope has ended. That scope must retain the identity of the
operation that produced the instruction. The image pipeline fixes these
conditions in its [compiler setup](../build/README.md#code-generation-preconditions):

| Condition | Why the scope proof needs it |
| --- | --- |
| `-Zmerge-functions=disabled` | LLVM MergeFunctions can merge identical bodies from different source functions and discard one DWARF origin. |
| `-Cllvm-args=-enable-machine-outliner=never` | Machine outlining creates functions without the original instruction scopes; the disable applies regardless of RISC-V features or optimization level. |
| `pick-merged-source-locations` absent | Picking one merged origin can assign both wake and drop paths to `Waker::wake`, incorrectly excluding the drop slot. |
| LLD `--icf` absent (default off) | Identical code folding can put different symbols and source origins at the same machine bytes. |

The pipeline validates its complete rustc flags, including Cargo's encoded
form, and the linker validates its expanded arguments. Violations are typed
build errors. This is a precondition of the proof, not a property the analyzer
can recover from arbitrary ELF bytes: other producers must establish it too.
LLVM's debug-location correctness, complete vtable/relocation evidence and
the unsafe-memory invariants below remain trusted boundaries. A lost or
broadened scope does not itself establish a Waker method; the existing
scope/load checks still have to identify the slot. Prebuilt compiler-runtime
code retains its separate [coverage boundary](../../../docs/unsafe.md).

## A link's taken fact

`taken::assemble` is the one assembler of a link's taken-address fact,
reading the sidecars and the list by the format's types
(`oer-tools-image-taken`, `tools/image/taken`): the
link's analysis calls it with the list beside its output
(`taken::list_path`), the image pipeline with the same list for its
report. Compiler facts are an input of the link: the wrapper
(`tools/image/compiler-facts`) writes each crate's sidecar before code
generation and the list of the crates a link holds before it links. The
fact merges the sidecars (a symbol read in any unit is a body, generated
where any unit generates it; a callee is bodiless only where no unit read
it; every other list is the union) and reads the bodiless functions in the
toolchain's archives the list names, with the Rust target's set
(`taken::target_set`, by the letters of the target's name).

A unit whose sidecar is missing, unreadable, of another schema or driver,
or names another crate hash than the list (written for another build of
the crate) is `Coverage::Missing` with why, and its facts are not in the
fact; a missing or unreadable list is the one such unit. The link's own
crate is listed without a hash: its sidecar is written in the list's
session, before the list.

## A load of `sp` that hands the stack back

A function whose `sp` stops being relative to its entry is unframed, with one
exception, read in its own instructions. The first value off its entry's
frame is a load of `sp` from memory through another register. After the
load, in order to the function's end, come only these:
- loads and stores whose base is not `sp` and which neither load into nor
  store `sp`;
- CSR accesses that read and write no `sp`;
- then one way out: a return through `ra` or `t0`, or a trap return.

No transfer and no other instruction lies between. Such a load hands the
function's stack to whatever it loads (a trap entry giving the interrupted
code its `sp` back). The function's depth is what it used before the load;
where its exit goes is not claimed.

## The compiler's classes

`classes::resolutions` gives the image's indirect sites their targets from
a link's taken fact (`Fact::Classes`), beside the facts of the machine code
and of the image's types, and refuses where the fact cannot answer. Every
refusal is a hole that names what it refuses (`Refused`); the stack report
lists them under "compiler facts' refusals".

- **A site's targets.** A site the machine code leaves unresolved, in a
  function with a body of ours (an instance the compiler read), takes the
  classes of the indirect calls of that function's MIR closure (its
  instance and every instance its direct calls reach). Its targets are the
  image's functions whose address the program takes in one of those
  classes, the classes closed over the retypings. The graph's edges stay
  the image's: the closure classes a site and adds no edge.
- **The fact answers for itself.** A site whose classes have no member in
  the image is refused (`NoClassMember`), naming the site, its function
  and its classes, whatever another fact gives it.
- **The prebuilt part.** The closure continues into the functions it has
  no body for, read in the toolchain's archives, and back into ours along
  their transfers. A function whose closure reaches an archive function
  with an indirect site (a table's dispatch among them), an unread offset,
  or a return through `t0` that fails one of rule 3's three conditions
  (every transfer into it links `t0`; it does not write `t0`; the jump is
  its only way out) is refused where a bound reaches it (`PrebuiltSite`);
  so is an archive function the image holds with one.
- **The census is the cross-check.** Every function entry a relocation of
  the image makes (a use that makes an address: not the low part
  completing a high part, nor a linker script's absolute symbol) is a
  member of a class, a declared root or layout bound, a word of the
  generated vector table (each hart's of the chip), or made by an archive
  function. Any other address is refused (`Unexplained`), named with what
  holds it. With missing facts of a crate (`FactsMissing`) and a forging
  form (`Forged`), it refuses the facts: a hole of every site the machine
  code leaves unresolved, and of no bound that reaches none, which does
  not rest on the facts.
- **An installed trap entry** (`Resolutions::add_installed_entry`), which an
  image declares and installs in place of the chip's, may be taken on top
  of any point of any root's stack: its depth joins every bound, its holes
  too.
- **Calls without a body anywhere** (in no instance read and in no
  archive) are counted by kind in the stack report; no code exists for
  them to read.

## The toolchain's archives

`archive::read` reads the functions an image's code reaches without a body
of ours in the toolchain's own archives (the prebuilt `core` and
`compiler_builtins`), by their symbols, with the set the Rust target's
letters name. It classes a `jalr` by the one definition the sweep uses,
`sweep::jalr`:
- a call links `ra` or `t0`, the alternate link register;
- a return goes through `ra` or `t0` at displacement 0 and links nothing;
- anything else is a jump.

A call or tail call whose `auipc` a relocation names is a transfer. Any
other call or jump is an indirect site: a table's dispatch too, since no
structural check reads an archive's tables. For each function the reading
reaches, through the transfers of what it reads, it records:
- its indirect sites;
- its exits (a return with its register, an indirect jump, a tail
  transfer);
- whether it writes `t0`;
- the offsets the decoder cannot read, from which the function is unread;
- its transfers, and the functions whose addresses it makes;
- where it returns through `t0`, every transfer into it in the archives,
  with the register that transfer links in.

## Analysis facts

`taken_addresses`, task-spawn ownership and the shared callback audit
read the common address-use index. Their projections preserve distinct
rules: `taken_addresses` excludes direct section targets and clears the
instruction low bit; spawn ownership recognizes source function symbols
only of kind `Text`; typed provenance recognizes any source symbol at a
function entry. Both the callback and task-spawn audits retain arithmetic, odd, interior and
unknown-role uses, which cannot prove an exact typed materialization.
They project onto the joint analysis's numerical function catalog without
interpreting another ELF's section identities. Field-type, executor and
instruction-pattern proofs remain in their consumers. The callback audit is the global resolver's.

`analyze` charges the caller's `Work`, as Blobray's analyses do:
running out of work fails it with
`ResourceLimited` instead of running on. A local expression-pool limit instead
marks the function partial and retains `FunctionFacts::expression_limited`.
`Analysis::expression_limited_functions` counts these functions; image stack
reports print the count when nonzero. The queries over an image's facts
(`stack_sizes`, `taken_addresses`, `waker_vtable`, `interrupt_table`,
`vector_table`, `trap_entry`) charge the same control for each relocation,
word, entry or step they read. The caller decides the limit; the image
checks' budget is `oer_tools_image_checks::stack::budget`. `read_debug` reads
the DWARF once (and `read_locations` once more), from sections borrowed from
the ELF's bytes; its inline chains are addr2line's over the same bytes
(`Symbolizer::shared`).

`read_debug` collects global storage types but no local/parameter
locations. After the instruction pass, the image pipeline builds the
`location_queries` of its `Analysis` and `read_locations` walks the DIEs again,
keeping a location only when `LocationQueries` can ask for it: its half-open
range contains a queried PC (a target load, a witness of its base, an
unresolved transfer, or a word store, and the instruction after it, in the
lifetime of a register an address-use low materializes), or it is a register
place of a complete word or the whole value and intersects the PCs of a
function with target loads, where a Waker proof joins neighbouring entries.
Every other location is one each consumer skips on its own conditions, so
their answers are those of the complete collection.
`audit_function_addresses` prepares instruction aliases once and audits the
existing `ImageFacts::address_uses` observations. The resolver accepts this
`FunctionPointerAudit`; it loads no DWARF and rebuilds no ELF/symbol
index. Callers that read no locations leave their code stores unknown to the
audit. No global cache is used.

Local locations preserve exact half-open PC ranges, location-list gaps and
independent byte-aligned aggregate pieces. Missing or unsupported pieces
advance the object offset; unsupported bit pieces stop subsequent offsets.
A variable's own type takes precedence over its origin/specification chain;
locations themselves are direct attributes. Globals retain their separate
absolute-address/piece rules, signatures retain their own inheritance rule,
and `noreturn` follows subprogram declaration/origin links only when the
concrete entry omits the attribute, requiring agreement at each address.
Present false or malformed flags, broken links and cycles do not prove noreturn.
Sharing expression decoding and source-reference selection does not unify
those interpretation policies. Retained facts and temporary
range/piece storage use the caller's memory ledger; per-unit ranges and
per-expression global pieces release their reservations when complete.

Facts of the build come first. An image linked with `--emit-relocs` keeps
its relocations, each checked against the word it describes (a mismatch is an
integrity error): a compiler jump table is the run of relocated words from its
`.LJTI*` label, however the code indexes it, and its entries inside the
function become edges of the value analysis's graph, which then also reaches
the code behind them. Any other table is located as Blobray locates it: the
value analysis records each jump through `table[index]` as a `Dispatch`
record, the shared recognizer (`RecognizedTables` of `oer-tools-analysis-riscv-analysis`)
proves its entries from the image's facts (`ImageTables` of
`oer-tools-analysis-riscv-program`: a labelled table, a sized object or a run the guarding
bounds check counts), and the shared driver (`research_following_tables`)
analyzes the function again following it, while each pass proves again
every table it followed and more; a pass that loses one reports the
function following only the tables the sweep names. The sweep stays for
transfer coverage: a base kept across an early return or in a register set
far before the jump, which a linear sweep forgets, is still located. A jump
followed through a proven table, whose entries all lie in the function, is
no unresolved transfer.

Illegal-instruction traps are exactly `c.unimp` (`0x0000`, with C enabled)
and `unimp` (`0xc0001073`); `ebreak`, `ecall` and other exceptions retain
their existing behavior. The image pipeline derives `TrapSemantics::Terminal`
only when every hart has (a) a checked `trap_entry` that switches to the
interrupt stack before memory access and calls one handler on all paths,
(b) a proven nonreturning handler, using a closed graph without reachable
`Return`, whose exits call or tail-transfer to proven nonreturning functions
or loop forever, and (c) an exception-root `Bound` with no `level_drops`
(trap returns or writes of `mnxti`/`mintstatus`). This proof runs with
`traps = Unknown`, so a handler's own `unimp` cannot justify itself. The
result applies to every function: `Unknown` leaves a gap, while `Terminal`
ends the path with a targetless `Trap` edge. The reports print the result
and any failed condition. The exception path adds no task-stack cost:
the checked entry uses the interrupt stack, and the exception bound is
already included above every hart's interrupt levels.

`analyze` also takes reviewed summaries (`Summary`, parsed from a
`[[function]]` TOML such as `chips/esp32s31/facts/rom-functions.toml`) of
companion functions the machine code alone does not bound: each names its
function's address, which must carry that name. A summary of a function the
image reaches applies: where the analysis bounds the function itself, the
two must agree on frame and calls, and otherwise the summary stands for it,
its holes and its calls through `t0` included, with every call it names
counted below its whole frame, whatever depth the machine code measured at
the function's entry, unless the machine code resolves a target outside the
function that the summary does not name: then the summary is refused, the
function keeps its machine code's facts, and each such site is a
`Reason::SummaryOmits` hole. `Analysis::summaries` lists the ones that applied; a summary no image of the
platform uses is stale, which the platform's audit over all its images fails.

`analyze` takes the image and its companions, such as the chip's ROM ELF
(`esp32s31_rev0_rom.elf` of the pinned `esp-rom-elfs`): a call from one into
another reaches the callee like any other, and no two may place code at the
same address. Every function symbol is a function, and so is a global
untyped symbol in an executable section outside every sized function (an
assembly entry, the ROM's `__call_*` trampolines); a symbol without a size
extends to the next one of its section. Its frame is the compiler's `.stack_sizes`
record (a ULEB128 size that does not fit 64 bits is an error), cross-checked with the deepest entry-relative `sp` the value analysis
observes under the psABI's preserved `sp` (a deeper observation is an error);
without a record, the observed depth counts only when the function's
local control-flow graph is complete. Calls retain their continuation under
the psABI even when their target is unresolved, provided that continuation
stays inside the function; this proves only the caller's frame. Its bound
remains unknown until every callee is resolved and bounded. Fall-through
outside the function, conflicting instruction boundaries, stop edges, decode
gaps, unknown outgoing jumps and dynamic `sp` prevent an observed frame.
A sole open indirect exit whose value analysis
proves every target external is fed back through `KnownJump` for one complete
graph analysis; neither its frame nor its callees receive an assumed bound.
Its transfers are every direct call, out-of-function jump and external taken
conditional branch of a linear sweep over its whole extent, which also
reaches code behind jump tables the graph does not expand, plus the indirect
transfers whose target the value analysis resolves; an indirect jump whose
targets the analysis finds inside the function is a jump table, not a
transfer. An encoding the sweep's decoder refuses may be a call or a jump
it cannot see (a custom opcode, say): unless it is a trap return or `wfi`,
which transfer no control, it is a `Reason::Undecoded` hole
of the function, whatever its frame. The sweep decodes with Zcmt in its
set, so the decoder names a Zcmt table jump (`cm.jt`, `cm.jalt`); one in a
function's code refuses the whole analysis (`ErrorCode::Incompatible`,
naming the instruction and its address): no image sets up `jvt`, and the
analysis reads no jump-vector table. Bytes outside functions' code are not
swept and refuse nothing. A call or jump through `table[index]`, whose base is a constant or a
register the value analysis knows at the transfer, reaches each entry of the
table when its length is exact: the index's bounds check on the path to the
dispatch (`bltu limit, index` or `bgeu index, limit` against a constant) or
mask (`andi`), or the size of a data object the base starts in a section
neither writable nor executable, against which the language bounds-checks the
index (a table in code loaded into RAM may be rewritten at run time, so its
file bytes are no constant). Labelled relocation tables also cross-check every
entry against the image's read-only words; a label alone cannot admit mutable
storage. A captured indexed address can survive calls in a saved register:
its candidate dispatch uses the same table extent and target proofs on every
table-following pass. A zero entry is an empty
`Option<fn>` slot, never a target, since a Rust function pointer is not
null. Entries of a jump inside its own
function are already in the sweep. A table of unknown length, such as a
`match` on an enum whose range no check states, stays unresolved: reading
until the first word outside the function could stop short of an entry that
leaves it.

A function's bound is its frame or, if deeper, a callee's bound below the
`sp` of the transfer that reaches it: the analysis's depth at that site, or the
whole frame at a site it did not reach. The bound never underestimates the
code it reaches. LLVM's record of a frame the code realigns (`andi sp, sp,
-N`, `N` a power of two above 16) is the frame below the realigned `sp`; the
realignment may lower `sp` by up to `N - 16` bytes beyond it, so the frame is
the record plus `N - 16` for the largest such `N`, and every site after the
realignment, whose `sp` is no entry-relative value, is taken at that whole
frame. The slack rests on the psABI's 16-byte `sp` alignment at a function's
entry (RISC-V ELF psABI, Integer Calling Convention: "the stack pointer shall
be aligned to a 128-bit boundary upon procedure entry"). Our trap entries'
check does not prove the alignment of the `sp` they call a handler with:
there it is an assumption. A frame of dynamic size has no record, and its
`sp` is no entry-relative value: the function is `Reason::Unframed`.

The psABI's preserved-register contract (`sp` and the saved registers
restored across a call) is assumed only across a call that links `ra`. A
call that links `t0` (x5), as millicode does (`jal t0, __riscv_save_N`
returns with `sp` lowered by its frame), is a `Reason::UnpreservedCall` site
unless its callee's own complete graph never moves `sp` (the machine
outliner's bodies), or a reviewed summary stands for the calling function.
An external conditional branch is a tail transfer, like a direct jump out
of the function: the destination's bound counts below the source's retained
stack depth, while the fall-through path remains in the local graph.

Bounds fail closed. A root has a number only when nothing it reaches is
unresolved; otherwise `Bound::reasons` counts the unresolved sites and
functions by `Reason`: indirect calls through a stack slot
(`core::hint::black_box`), through a loaded pointer or another register,
indirect tail calls through a pointer, transfers outside the image (ROM), into
a function's middle or to code in no function (a label without a type and a
size), functions without a frame, recursion, indirect
sites whose facts found no target, encodings the decoder does not know,
resolved targets a refused summary leaves out, and calls through `t0` whose
callee does not keep `sp`. `Reason::needs` names the proof that would
resolve each under the rules below, and the report prints it as
`(needs: …)` after every unresolved site. It is a hint, not a status: the
site stays unresolved, the bound does not use it, and no stage is promised
to supply the proof. `Bound::partial` is the deepest path over
what is resolved: the bound when nothing is unresolved, otherwise `partial +
?`, neither an upper nor a lower bound, since a hole may reach deeper and a
path may be infeasible. Interrupt contexts (`LevelStack`, `HartStack`) carry
the same `partial`.

Traps run on the hart's interrupt stack. `vector_table` reads a vector
table's entries from the words its relocations name (an empty slot holds
zero), and `trap_entry` checks one entry by executing it symbolically on every
path to the call of its handler: the trap arrives with the interrupted `sp`
and `mscratch`, the other stack (the interrupt stack's top in thread mode, the
task's `sp` inside a trap), and the interrupt stack (SRAM) lies below every
task stack (PSRAM). Each memory access must address the entry's frame below
the lower of the two, which the entry may learn only from an unsigned
comparison of both (a register swap through three `xor`s keeps the values
apart); an access before that, an unknown transfer or different handlers on
different paths fail. The one access outside the frame is an interrupt
entry's aligned word store, once `sp` is on the interrupt stack, into the
image's `_runtime_interrupted_ra` (`ENTRY_RECORD`), when the image
defines it: a trace build's per-hart record of the interrupted `ra`; no
entry reads it, and the exception entry may not store into it. Before an entry sets `mstatus.MIE` (admits nesting) its
frame must hold `mepc`, `mcause` and `mstatus` as the trap left them; it
changes `tcontrol` only once the frame holds it, and it calls its handler
with the FPU off (`mstatus.FS` cleared). No trap saves the floating-point
state, so any floating-point instruction fails, and so does a write of a CSR
other than `mscratch`, `mstatus`, `mepc`, `mcause`, `tcontrol` and the CLIC
threshold. `TrapEntry::frame` is the deepest `sp` below the interrupt stack's
position on any path up to the handler call: what every nesting level adds
beside its handler's bound.

`interrupt_entry` checks an interrupt's entry the same way and then its exit,
from the handler's return to `mret` on every path. The handler leaves the
frame, `mscratch` and the callee-saved registers as it found them; every
other register and `mepc`, `mcause`, `mstatus`, `tcontrol` and the CLIC
threshold are unknown. The exit must clear `mstatus.MIE` before it restores
`mepc`, `mcause` (whose `mpil` is the level `mret` returns to), `tcontrol`
(whose MPTE is the trigger enable `mret` returns to) or the threshold, never
set it again, keep `sp` within `TrapEntry::frame`, and reach `mret` with
every register, `sp` and `mscratch` at their values at the trap and those
CSRs restored from the frame; a value the frame holds is followed through
its loads, and a flag it holds decides a branch. A lost or stale
`mepc`/`mcause`/`tcontrol`, a wrong `sp`, an early or repeated `MIE`, a
deeper exit, the FPU left on or touched, another CSR written or a register
not restored fails the check (`trap_exit_tests.rs` checks the staged
runtime's own `vectors.s`, as a plain and as a trace build assembles it). The compiler fixture reuses the runtime's
`global_asm!` invocation, `TrapFrame` declaration, architectural definitions
and generated Rust vector tables and markers. Its operands therefore come
from the same `size_of`, `offset_of` and constants as the runtime. Mutations
name the assembly's operands and must match before compilation; the entry
and exit checks reject the resulting machine code.

Facts outside the machine code close indirect sites through
`Analysis::bound_with` and its `Resolutions`, which apply only where the
analysis left a target unresolved. Each site's targets carry the `Fact`s that
gave them; the facts of one site unite, each being a superset of what the
site reaches. An empty set resolves a site only where its fact is complete
for it (`Fact::proves_empty`: the interrupt table, no tasks); an empty
set of found facts (the waker vtable, field types) is a hole,
`Reason::NoCandidate`, never a site that reaches nothing:

- `interrupt_table` reads an image's interrupt table (the slice an exported
  symbol holds, its pointer word and every non-zero handler word carrying the
  relocation that names it) in the chip's `TableLayout`.
- `Dwarf` reads the chain of functions inlined at an address and what each
  function returns (`Returned`): its own return type or, through
  `DW_AT_abstract_origin` and `DW_AT_specification`, its origin's; nothing
  in a unit that describes types; unknown in a unit that describes none (a
  library built with line tables only, such as the precompiled `core`),
  without DWARF, or where descriptions disagree. `waker_vtable` takes a
  census of the image's `RawWakerVTable`s. Every `Waker` carries a
  `&'static RawWakerVTable`: `Waker::from_raw` and `Waker::new` (both
  unsafe) take one, `Waker::noop` carries `core`'s own, and `Clone` copies
  the one a clone function returns. The census finds vtables by type and by
  layout. By type: a function the DWARF says returns
  `core::task::wake::RawWaker` is a clone function, and every use of its
  address the link kept (`--emit-relocs`), in code and in data of every
  section, writable (`.data`, SRAM or PSRAM) or not, must be the first of
  four relocated function pointers in data whose other three return no
  type. By layout: four relocated function pointers in a row in data whose
  first function's return is unknown are a vtable when that function's code
  takes the row's address, as a clone function of a static vtable does;
  otherwise the row fails the census. Every static the DWARF types as or
  containing a `RawWakerVTable` (`.bss` included) must hold a vtable found
  so, unless the link discarded it (its location lies in no allocated
  section). A clone function's address taken anywhere else (code that could
  build a vtable at run time, a lone pointer, a relocation naming no
  address), a row the census cannot classify, a typed vtable the relocations
  do not show, or a second vtable fails the analysis with `Integrity`; so
  the image holds at most one vtable, the executor's, and every waker it
  builds carries it. `Fact::WakerVtables` therefore names no `Assumption`;
  the census itself rests on what it reads being whole:
  - the DWARF: a function it gives no return type is found only where its
    address heads four function pointers in data, so a vtable built at run
    time from such a function (its address taken by code), or one inside an
    executable section, is not found;
  - the relocations: `--emit-relocs` keeps every one the link resolved, each
    `HI20`/`LO12` pair the linker's relaxation rewrote included;
  - memory safety: unsafe code, the image's and its dependencies', does not
    forge a `RawWakerVTable` or write the vtable pointer inside a waker by
    other means than the constructors above.

  `waker_resolutions` sends an
  unresolved call inside `Waker::wake`, `wake_by_ref`, `drop` or `clone` to
  that slot of the vtable; without one the site keeps an empty set, a hole.
  When the inline scope ends before the call,
  every reaching target load in a closed local control-flow graph must
  identify a method and its matching slot. A merge of methods keeps the
  union of their slots; an unknown producer leaves the call unresolved.
  An unresolved indirect tail can also use these loads when its own exit
  is the graph's only open site. The resolution is accepted only when every
  selected slot of the vtable targets an address outside the containing
  function; otherwise the tail could add missing local predecessors.
- `Analysis::constant_arguments` reads an argument register's exact value at
  every direct call of a function, complete when `taken_addresses` holds no
  relocation that takes the function's address other than a transfer.

### Waker calls from typed locations

`WakerVtables` also trusts the correctness of the compiler's DWARF type
identities, member layouts and variable/parameter location lists, just as
the method-scope rule trusts its inline scopes. This is a premise of the
proof, not a guarantee for arbitrary ELF or incorrect debug information;
it introduces no additional `Assumption`. Missing or unsupported metadata
leaves the site unresolved.

With locations from `read_locations`, `waker_resolutions` can prove a
target load without a Waker method scope. Its `TypeFacts`, `Dwarf` and
`Analysis` must describe the same ELF. It
projects the complete four-byte `vtable` field of exactly
`core::task::wake::Waker` or `core::task::wake::RawWaker` from the DWARF
layout. A register piece must cover the entire byte interval from the
chosen base witness through the end of `jalr`, including every intervening
PC. Adjacent entries for the same variable and piece may join; a gap,
another variable, an incomplete piece, a spill or an unsupported expression
cannot extend that interval. User types with the same unqualified names
supply no proof.

`core::option::Option<core::task::wake::Waker>` is accepted only when DWARF
describes a two-variant null niche at that same vtable word and a local
machine branch proves the word nonzero on every incoming path. An
unselected variant supplies no initialized Waker field.

The retained local graph and shared instruction semantics establish that
every reaching target load uses that vtable value plus a constant, through
register copies, `li`, `addi` and `add` only. RV32 additions wrap; every
resulting displacement must be exactly 0, 4, 8 or 12, and the DWARF
`RawWakerVTable` members must confirm those four slots. The existing census
supplies the sole vtable and the reaching-target proof connects each load
to the transfer. Joins retain all possible slots. An unknown input,
unsupported arithmetic, memory write, call boundary, cycle or the bounded
128-step backward search leaves a hole. The existing value-identity
`RegisterWitness` contract is unchanged.

A closed graph is required, with the existing sole-open-tail exception
only when all selected targets lie outside the function. Multiple open
tails remain unresolved. No source name, source line, nearby scope or MIR
call list substitutes for these machine and location facts.

`task_poll_resolutions` finds the executor's task polls: the executor
(`oer-chips-family-platform-executor`) polls each declared task by a direct call of its
never-inlined poll boundary, whose zero-sized first parameter has the type
`TASK_POLL_MARK` (`oer_chips_family_platform_executor::task::PollBoundary`). `read_debug`
marks every subprogram with a formal parameter of that type, directly or
through its origin or specification (`Dwarf::poll_boundaries`): each
out-of-line copy is a boundary, each inlined copy a failure. Every direct
call of a boundary is a task poll site (`Resolutions::task_polls`) and the
boundary is the task's root (`Resolutions::task_roots`); no function name,
symbol or kept record is read, so a task set whose executor the image never
runs links no boundary and none of its tasks' code. An inlined boundary, a
boundary no direct call reaches (its address only taken), or an image with
the executor's waker vtable and no boundary fails the analysis. The calls
are direct: a task poll assumes nothing, and an executor's bound reaches
only its own tasks. The mark rests on the same DWARF type identities as the
waker census.

A direct recursive function can be unfolded once when path-sensitive
instruction facts prove that every self-call passes a payload for which
another self-call is unreachable. The terminal invocation still includes
the function's full frame and every nonrecursive callee. Unknown control
flow, unsupported operations, loops and exhausted analysis budgets prevent
the proof; indirect and mutual recursion remain unresolved.

`function_pointer_resolutions` discovers fields through absolute globals:
the sweep's load address, or the value analysis's base register plus the
load displacement. Merged/split global pieces retain their own DWARF rules.
The shared audit does not extend this discovery rule.

It uses `audit_function_addresses` and exactly one candidate rule: a
function leaves a call site's candidates only when every place that takes its
address provably keeps its type. Each
relocated use of a function address retains its original index and either
all proven storage types or a specific `UnknownUse` reason. An absolute word
can prove a unique global function-pointer field. Code materializations use a
small straight-line proof: the absolute HI20/LO12 form or a PC-relative
AUIPC/ADDI pair must reach typed word stores before the result register dies.
PC-relative binding reuses `PreparedReferences::{normalized,pair}` and
`RiscvDecoder::reference` through an adapter over the prepared address uses;
LO12's label is kept for diagnostics while its effective target comes from HI20.
The linked instructions and `LowerPcRelative` semantics must agree, every gap
must preserve the upper register, and no incoming path may bypass the upper or
enter the subsequent lifetime. Unsupported forms and unclosed graphs stay
unknown. An unpaired/unresolved low cannot identify a callback owner and keeps
the joint function catalog as candidates. Function merging unites all aliases'
uses at their shared entry.
Addends retain both their source function and numerical containing function
when different. Facts remain bound to their source ELF; another ELF's DIE
and section offsets cannot establish a storage proof.

A candidate remains when any storage type can match any call-field type,
when any use is unknown, or when its taken address has no storage evidence.
Matching compares parameter/result sizes and, for two Rust-ABI storage
types, the names rustc assigns; a missing signature fact excludes nothing.
A cast before storage therefore participates through its stored type. A
function declaration, a merged symbol's declaration and a trait method's
arity alone prove no pointer provenance. Empty candidate sets still leave
`Fact::FieldType` calls unresolved. Memory recovered through an erased
pointer retains the existing executor-invariant assumption.

The firmware gate uses this global field discovery. It does not model
interprocedural pointer propagation or constructor summaries.

`interrupt_stacks` bounds each hart's interrupt stack (`Stacks`): one
interrupt per level the hart takes (its table entries' levels), each the worst hardware-vector entry's frame plus its
handler's bound, where the dispatcher's calls through the source table reach
only the handlers the table routes to that hart at that level; an exception
on top. A level's bound is unknown when its handler's is.

The sum over levels rests on the CLIC: an interrupt preempts only above both
the threshold and the running level `mintstatus.mil`, which the hardware sets
on entry, so lowering the threshold, setting `mstatus.MIE` or restoring
`mstatus` after a critical section lets no interrupt of the handler's own
level in. Only an instruction that lowers `mil` can (`LevelDrop`): a trap
return (`mret`, `sret`, `dret`), or a write of `mnxti` or `mintstatus`. The
trap-entry check refuses one before the handler call; each bound lists those
its root reaches (`Bound::level_drops`, over what is resolved), and
`HartStack::level_drops` gathers a hart's. A hart with none has that half of
the nesting rule checked; one with any is conditional on the rule those
sites may break.

A bound also names what it assumes (`Bound::assumptions`, `Assumption`): the
facts found from the image's types but not enumerated whole (field types)
rest on the executor invariant, that an erased pointer is read back as its
own type; the interrupt table and the executor's direct task polls name no
assumption, nor does the waker vtable census, which rests only on the
completeness of the DWARF and relocations and on memory safety (above).
`HartStack::assumptions` gathers a hart's. A hart with
a bound and no assumption is proven; with some, conditional on them. The
firmware gate admits exactly the named ones, each until a change proves it.

A bound also records every indirect site its walk took (`Bound::sites`, a
`TakenSite` by site): how many targets the site reaches and where they come
from (`SiteSource`). The machine code's own resolutions are a `CodeFact`
(`JumpTable`, a table of exactly known entries; `ValueAnalysis`, a target
register the value analysis knows), which the analysis keeps per function
(`FunctionFacts::code_facts`) and which assume nothing; the others are the
site's `Fact`s, each with its `Fact::assumption`
(`SiteSource::assumptions`). `Bound::assumptions` is the union of the
assumptions of these sites.

A bound also lists every function its root reaches over what is resolved
(`Bound::reached`), and each function its floating-point instructions and
floating-point CSR accesses (`FunctionFacts::float_sites`): what checks of a
context's code, such as the firmware gate's interrupt-context checks, read.

`Bound::predecessors` retains one caller/callsite edge at first discovery of
each non-root function. `Bound::witness` reconstructs a root-to-function path
through these parents without searching call edges again. It returns no path
for a function beyond an unresolved transfer. This first-discovery path need
not be shortest and is independent of the deepest stack path in `Bound::path`.
Cloned interrupt bounds share their immutable
predecessor map.

`Analysis::reached_cut(root, resolutions, cut, keep, control)` uses the same walk as
`Bound::reached`, stopping at transfers whose instruction sites are in `cut`.
The function owning a cut site remains reached. `task_poll_sites` obtains the
task poll sites from `Resolutions`; their direct targets are task roots. The
image gate uses each hart/level's own `Stacks::resolutions_for`, including
its interrupt routes, for both the bound and the cut. A function reachable
without crossing a task poll remains strict even if a task also calls it.

The nesting rule's other half, each source at its table level for good, is
the image's configuration. `Dwarf::instances` finds every copy of a function in the
DWARF, out of line or inlined; the firmware gate requires each copy of the
CLIC level and route writers to run inside the functions its contract
allows (start-up, the table's routes).

This is the repository's only stack analyzer. The image build pipeline
(`oer-tools-image-build`) invokes the gates in `oer-tools-image-checks`:
[`oer_tools_image_checks::stack`](../checks/src/stack.rs) checks the runtime
task stacks and the bootstrap stack, and
[`oer_tools_image_checks::interrupts`](../checks/src/interrupts.rs) checks
the runtime's interrupt stacks above. The runtime gates share one analysis;
each task stack's root uses `Analysis::bound_with` with the same resolutions.
An ELF without `.stack_sizes` analyses here with observed frames only; the
gate refuses it, and requires a review for every function without a record.

```console
cargo test -p oer-tools-image-stack
```
