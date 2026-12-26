# Function and library analysis

Analyze captured code and inspect coverage, symbolic values and explicit gaps.

[Choose a task](../../../blobray-README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Function analysis contract

`oer_analysis_blobray_application::library::analyze_library(inputs, assumptions, decoder, memory,
control, visit)` analyzes the selected functions of the given executables in process
and visits one `LibraryOutcome` per function, in input, object and symbol
order:

- `Analyzed`: the function, the name of the archive member that defines it
  (`member`, none for an object that is no member), its records,
  control-flow coverage and value semantics summary; `complete()` requires
  both to be complete;
- `Blocked`: a function that cannot be analyzed, with its `member` and its
  `FunctionBlock` reason, a fact of the function, its section or its object:
  `unknown-extent` (a symbol without a size), `extent-outside-section` (an odd
  start or an extent past its section), `no-file-bytes` (a `NOBITS` section),
  `relocations` (`non-static-symbol-table`, `several-relocation-sections`,
  `non-symbol-target`), `mapping-isa` (a mapping symbol beyond RV32) or
  `object` (`not-rv32-object`, `dynamic-loading`, `runtime-relocations`,
  `rv32e`, `quad-float-abi`); its behavior is unknown. A function of an object
  that is not a supported RV32 ELF is both: the object is a `Gap` (no code of
  it is read) and each function symbol the inventory found in it is `Blocked`
  with `object`, so a comparison of builds still names it;
- `Gap`: code no function is selected from, such as an object that is not a
  supported RV32 ELF, an unavailable thin member or an executable section with
  no function symbol.

`Assumptions.functions` selects exact names before function analysis; an empty
list selects every definition. With call summaries, analysis includes the
transitive callee groups the selected functions need, including every definition
of an ambiguous callee. Only selected outcomes are emitted, while the work and
limit events of the analyzed dependencies remain accounted for. The named
`function-records` query always uses this selection, and `register-accesses
--function NAME --analyze-named` uses it for the names `--function` gives
([library register accesses](../registers-data/README.md#library-register-accesses)).
Without call summaries a selected function's calls are calls the analysis
cannot follow, as in the whole analysis; no caller of a selected function is
analyzed. The selection is an analysis of its own, not a filter of the whole
one: a callee that only the unselected code reaches is not analyzed, so no
answer is promised to equal the whole analysis'.

`Assumptions.pointer_chains`, `--pointer-chains` on every analysis command
(`function-records`, `field-accesses`, `callers`, `call-arguments`,
`register-accesses`, `mmio-diff`), retains symbolic values from resolved
relocated loads and permits field chains rooted in a pointer loaded from an
absolute address. It is disabled by default and keeps the existing
expression, depth and operation budgets; more values stay symbolic, so an
analysis takes more memory and work and can exhaust its budget where it did
not without the option. Every JSON document then contains
`pointer_chains: true`; it is absent without the option. Scenario inspection
enables it for `fields` and `show`.

### Function records

`function-records` runs that analysis in its own process and prints the complete
records of the functions it names, so an investigation can read how a captured
function derives its addresses and values:

```console
blobray --format json function-records --input libradio=/path/to/libradio.a --function adjust_timestamp
```

Each `--input ROLE=PATH` is an archive or ELF; repeat `--function NAME` for
several functions, and every function of that name in any input is reported.
`--format human` prints each function's record count and completeness, then
its instruction listing: offset, decoded instruction and the symbols its
relocations name (`name+addend`). After `#` each line shows the exact values
the analysis derived at that instruction, in hexadecimal: every register write
other than `zero`, `ra` and `sp` as `reg=value`, and every memory access outside the
entry stack frame as `[address]`, a store with `<- value`. A finite alternative
set is `one-of{a | b}`, a symbol `name+addend`, a section-relative value
`section<index>+offset` and an entry-stack value `sp-offset`. Unknown values and
expressions are omitted, so a missing annotation is no claim either way; the
decoded text itself keeps the disassembler's spelling. An executable image (ET_EXEC) has
no relocations to name its transfers, so for such an input each call or
out-of-function jump to an image address and each taken branch or jump is
annotated `-> name` or `-> name+offset` from the image's sized function
symbols, or with the bare address when no symbol covers it; overlapping
aliases resolve to the one starting last, then the shorter name. These names
are built before the analysis on the operation's one work budget,
as every Blobray resource contract requires: a reached limit fails
the operation, and a completed analysis is never discarded for them. A
relocation to a `.L` local label in a read-only string section
(`SHF_STRINGS`) shows the escaped text there in quotes; labels of other data,
such as jump tables, get no text. The JSON document is
`{"analysis_resources":{...},"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"functions":[...]}`:
an `analyzed` function carries its coverage, its value-semantics summary,
`complete` and every record (instructions, blocks, edges, references,
expressions, values, memory accesses, conditions and return values); a
`blocked` one carries its `reason`. `jump_tables` distinguishes
`{kind: "table", site, first_case, entries}` (original index order, including
duplicates) from `{kind: "target-set", site, targets}` (the complete sorted
union of possible targets, without entry or case numbers). The human view
prints table entries/cases only for `table`, and `jump targets` for a set.
A `--function` name that no input defines as a function is refused with
`not-found` before the analysis, as every query by name is (see
[names](../interfaces-formats/README.md#names-and-exit-status)). `--max-work-units`
bounds the analysis cooperatively.

### Field accesses

`field-accesses` finds the functions that read or write one field when the
function that owns it is unknown:

```console
blobray field-accesses --input libnet=/path/to/libnet.a --offset 148 --width 1
```

It analyzes every function and folds the address of each memory access
into a root and a path: a root symbol (named from the function's
references), an entry register, the entry stack, a call result or a section,
then one displacement per loaded pointer and the field's own displacement
last. `sb a4, 148(a5)` after `a5 = *(g_ic + 16)` is `g_ic [16, 148]`;
additions of constants fold into the current displacement. A base the
analysis could not resolve is the `unknown` root with its exact
displacements after it: such an access is a candidate to read, not a proof.
An access whose last displacement is `--offset` (of `--width` bytes, when
given) is reported with its instruction offset, kind and width; absolute
addresses are no field. The JSON document is
`{"analysis_resources":{...},"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"offset":N,"width":W,"functions":[...],"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N,"unknown_addresses":N}`:
`blocked` lists the functions no analysis could read, `partial` counts the
analyzed functions whose coverage or value semantics is incomplete and
`partial_causes` breaks them down by cause (see
[interfaces and formats](../interfaces-formats/README.md)), `gaps`
counts the code no function covers and `unknown_addresses` the accesses whose
address is not known at all. Any of them means the list may be incomplete.

### Call arguments

`call-arguments` reports the argument registers `a0`..`a7` at every call site
of the named functions, so writes made through calls such as
`bus_write(block, host, register, value)` become a query:

```console
blobray call-arguments --abi riscv-integer --input rom=/path/to/rom.elf --symbol bus_write_mask
```

In a relocatable object a call site is a `call` or `branch` relocation to the
name, and its register state is the analysis' `CallInputs` record at the
`jalr` four bytes after a `call` relocation's `auipc`, or at a `branch` (JAL
or conditional branch) relocation's own offset; a site never takes another
transfer's state, so a jump the analysis kept no state for has no arguments.
Both `call-arguments` and `callers` select transfer records against exact
addresses of named `STT_FUNC` or absolute (`SHN_ABS`, including `PROVIDE`)
symbols from every executable input, a base image included. Function
symbols need not have a size. A matching image-address transfer is `transfer`;
a matching address in a finite target set is `transfer-may`, with
`alternatives` giving the full number of possible targets. Tail transfers are
included. The `destination` carries the target's input, address and name;
equal names at different addresses or in different inputs remain distinct.
A relocation is `relocation` with no numeric `destination`: it does not select
a linker definition by name across unrelated inputs. Each argument is a
constant, an image address, a symbol plus addend, a section- or entry-stack-relative value, a finite alternative set,
the caller's own argument at entry (`arg0`..`arg7`), another entry register,
or unknown with its cause: no value held (`?`: a gap before the site, or a
join the analysis does not keep apart), a load (`?load`), a call's result
(`?result@<site>`) or arithmetic (`?arithmetic`). A site without retained
register state has no arguments; an argument naming an expression its
function does not hold fails the command as a broken record.
These are may-values of one site: there is no interprocedural expansion and
a value does not prove that its path runs. The JSON document is
`{"analysis_resources":{...},"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"symbols":[...],"callers":[...],"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N}`;
`partial` counts analyzed functions whose coverage or semantics is
incomplete, which can hold further sites or less precise values, and
`partial_causes` breaks them down by cause.

### Parameter origins

`blobray parameter-origins --input ROLE=PATH --symbol F --parameter N`
answers which values reach parameter `aN` of `F`. The walk reads
argument `N` at each direct call of `F` (exact and may transfers of
images, call and branch relocations of objects). Where that argument is
the caller's own parameter (`argK`), it asks the same of the caller's
parameter `K`, to the end of every chain. A library analysis indexes the
direct calls, with their argument registers, and every other use of the
address (an object's relocation, a data word, an address made in code)
of the names the walk reached: first `F`, then the callers its chains
reached, until the walk reaches no name the index does not hold. The
operation runs one library analysis per step of its longest chain, plus
one.

Every origin is one of two:

- a value (a constant, an image address, a symbol plus addend or a
  section offset) with its chain of sites, from `F`'s caller outward;
- a stop with its chain, one of:
  - an unknown argument with its cause (as `call-arguments` gives it);
  - an address on the caller's stack;
  - another entry register;
  - a site without register state;
  - a caller without a name;
  - a function no direct call reaches (`no-caller`);
  - a function whose address is taken (`address-taken`, with every such
    use);
  - a cycle.

A taken address is reported beside the origins found through direct
calls, since further callers may exist. Functions are joined by name:
two functions of one name are one function to the walk.

`--stores` also reports where the function's own body stores the
parameter: each store whose value is `aN` at entry (masked to the
store's width, as the analysis records every stored value), wherever the
body kept it until the store, with its width and
its address as the analysis holds it, a tree of the function's
expressions down to their leaves (an argument at entry, a call's result,
a load, arithmetic, a constant or a symbol). The address is not resolved
further. With several functions of that name, each one's stores are
listed. The document names every function name the walk joined that more
than one function defines (`shared`, each with its definitions): the
walk took them as one.

`--constant-word ADDRESS=VALUE@SOURCE` and `--constant-bytes
START:LENGTH@SOURCE` declare memory constant beyond what the image
proves:
- a declared word holds `VALUE` at every load, whatever the file holds
  (a word placed in RAM has no bytes of its own);
- a declared range of a writable section holds its file bytes.

`SOURCE` is the caller's text for where the claim comes from. `--read-only`
keeps its rule of whole sections. A declared word is aligned, a range lies
in the file bytes of one loaded data section, and no two declarations
overlap.

A load the analysis reads from a declaration is recorded as
`declared-read` with the declaration's index. A call through a declared
value becomes a direct call, and so a caller edge. Each site of a chain
names the declarations its caller's analysis read (`declarations`), on
which its target or argument may rest.

A declaration is the caller's claim, checked only against the stores the
analysis sees:
- any store into a declared range refuses the run, naming each such store;
- a store into a declared word agrees when it writes the whole word and
  every value it may be is the declared one; it is listed beside the
  declaration (`agreeing`);
- it contradicts when it writes part of the word, or another value the
  analysis knows it may be, and refuses the run, naming each such store;
- it is not checked when it writes the whole word with a value the analysis
  does not know (a function's parameter, a load); it is listed beside the
  declaration with that value as the analysis holds it (`unchecked`) and
  refuses nothing;
- a store whose address the analysis does not know refuses nothing and
  proves nothing.

The declaration rests on its unchecked stores and on every store the
analysis did not see.

The walk charges the operation's work (`--max-work-units`); past the
limit the command fails, as every analysis does, with no partial
answer. The JSON document is
`{"analysis_resources":{...},"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"symbol":...,"parameter":N,"origins":[...],"shared":[...],"stores":[...],"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N,"scan":{...}}`,
`stores` present with `--stores` only.
`blocked` lists the functions that cannot be analyzed, which can hold
further sites.

### Calling convention

Without an assumption, every register is unknown after a call the analysis
cannot follow (every call, since callees are not expanded): a field read
through `s0` after a call has no address and is missing from
`field-accesses`. `--abi riscv-integer` on `function-records`,
`field-accesses`, `callers` and `register-accesses` assumes the RISC-V integer
calling convention instead: such a call keeps `sp`, `gp`, `tp` and `s0`-`s11`,
and `a0`/`a1` become the call's result. A word of the function's frame below
every address that the function makes in it lives through the call too, as
through a store at an unknown address: the compiler takes no address below its
object's start, and does not read a call's stack arguments back as its own
(`CallAbi` in `riscv-model` holds the premise whole). It is an explicit assumption, never
inferred from ELF flags, and every JSON document records it as `abi`
(`"riscv-integer"` or `null`). On a captured library archive it turns
8000-odd accesses at unknown addresses into known ones.

### Callee summaries

`--call-summaries` on every analysis command (`function-records`,
`field-accesses`, `callers`, `call-arguments`, `register-accesses`,
`mmio-diff`) enables the shared `riscv-model::calls::CallSummaries` port.
The first analysis builds the direct-call and tail-call graph without summaries.
The second analyzes each function in callee-first SCC order, emits its final
records and memoizes its result constants and argument-bit dependencies.
Constants propagate through any acyclic call depth in these two analyses.

A summary requires complete CFG, decoding and references, with no blocked
function or gaps. Partial functions qualify only for `OpaqueCall` and
`AlternativeLimit`; every other partial reason prevents a summary. An exhausted
expression pool reports `expression-limit`, increments
`partial_causes.expression_limits`, and gives the summary outcome
`LocalBudgetExceeded` (`function-expressions`). Each of
`a0` and `a1` has a constant result set only when every return proves at most
eight constants there. Known tail callees supply their result contracts.
Callees are named by image address or relocatable symbol. Incompatible definitions,
recursive SCCs, unavailable targets and exhausted summaries supply no contract.
Without a summary, results are unknown and all argument bits are May uses.

Argument contracts come from the same bit-flow engine as loaded-bit uses,
with entry-register sources. Consumed bits retain Exact/May precision;
returned bits continue in their physical result positions. Without the flag,
no summaries are supplied. JSON records the option in the `call_summaries` member.

### Read-only windows

A linked image is analyzed by its sections, as a firmware packer loads it
([static RV32 images](../../../riscv-program/README.md)), so a firmware
ELF with its code and data in one segment, its flash rodata placed after a
reservation that overlaps code and its thread-local template, is analyzed
whole. A firmware may flag its flash rodata writable, so that no constant
would be read from it: `--read-only START:LENGTH` on every analysis
command asserts a range read-only at run time whatever the section flags say,
and constants and jump tables are read from the sections it covers whole. Take it
from the chip's memory map, the flash window; Blobray never infers it from
section names. It is an
explicit assumption, and every JSON document records it as `read_only`.

```console
blobray register-accesses --abi riscv-integer --read-only 0x40000000:0x4000000 --range 0x20000000:0x1000000 --input image=tracking_reference.elf
```

### Callers

`callers` lists every reference the analyzed functions make to the named
symbols:

```console
blobray callers --input libradio=/path/to/libradio.a --symbol dev_scale_interval
```

Call and branch relocations and proven call/tail-transfer records use the
same search as `call-arguments`. Human output labels each reference as
`relocation`, `transfer` or `transfer-may` (one of N targets). Address and
other relocation references retain their relocation classification; they do
not imply a call. Repeat `--symbol NAME` for several exact target names.

The JSON document is
`{"analysis_resources":{...},"inputs":[...],"abi":...,"call_summaries":...,"read_only":[...],"symbols":[...],"callers":[...],"stored":[...],"scan":{...},"functions":N,"blocked":[...],"partial":N,"partial_causes":{...},"gaps":N}`.
Each `callers` entry has a `function` and `references`. A reference carries
`{offset, site, kind, target, destination, relocation_kind, alternatives}`.
`offset` retains the relocation's original offset or the transfer instruction's
address; `site` selects `CallInputs` (CALL pair: `offset + 4`; branch or
transfer: `offset`). `destination` is `{input, address, name}` for numeric
transfers, otherwise null. `alternatives` is N for `transfer-may`, otherwise
null. `relocation_kind` retains `call`, `branch`, `address`, `metadata` or
`unknown` for relocations, otherwise null. Archive relocations keep their
original offset, target name and classification.

`stored` is explicitly **candidates for indirect calls, not proven calls**:

- `stored-word`: `{input, section, section_name, address, owners, destination}`
  for an aligned 32-bit captured word equal to a target address, in any
  allocated non-executable section of an executable input, including writable
  `.data`. `owners` contains the sized `STT_OBJECT` symbols in that section
  covering the whole word; an empty list means no sized owner is known.
- `materialized`: `{function, offset, register, destination}` for an exact
  constant/image address in an existing register-write `Value` record. No
  instruction is decoded by the query. A value used as the base of a proven
  following indirect transfer in the same straight-line block is excluded;
  a value also stored before that transfer remains a candidate. Unknown
  values and alternative register values are not exact materializations.

`scan` reports `{sections, words, nobits_sections, incomplete_inventories}`.
The first two count scanned file-backed sections and aligned full words;
`nobits_sections` counts allocated non-executable sections with no captured
words, whose runtime contents are unknown. The scan uses captured inventory
and the Blobray data interface under the operation's work budget. Every word charges `Work`. Resource refusal returns
`ResourceLimited` with a failing exit status and no success document, even
if earlier words matched. Neither data scanning nor materialization follows
runtime-populated callbacks. For a stored table word, use `register-accesses`
with its exact word range to investigate readers one step away.

`functions` counts analyzed functions, `partial` and `partial_causes` describe
incomplete analyses, `blocked` lists functions of unknown behavior, and `gaps`
counts uncovered code. These and `incomplete_inventories` limit absence claims.
An unexpanded or unresolved transfer can hide further callers; a captured
pointer value alone establishes neither execution nor a callback owner.

Symbol names in every JSON document are strings when their bytes are UTF-8
and byte arrays otherwise.

Selection takes static and dynamic `STT_FUNC` symbols defined in nonempty
executable sections of RV32 ET_REL objects or static ET_EXEC images. Aliases
and occurrences in different tables remain separate functions even when their
names, addresses and bytes match. ET_REL addresses are section-relative;
ET_EXEC addresses belong to the image. A nonzero symbol size supplies the
extent; a zero-sized symbol is blocked with `unknown-extent`, and no
neighboring-symbol heuristic is used. No function boundaries are inferred from
disassembly.

Analysis uses a bounded iterative worklist rooted at the entry. Calls do not
expand into callees; continuations are possible control flow, not proof that a
call returns. Unknown instructions, indirect transfers and uninterpreted
relocations preserve separate decoding/control-flow/reference gaps. Unvisited
bytes are reported without claiming they are instructions or dead code. There
is no execution or equivalence claim, no interprocedural engine and no
computation reused between calls.

Domain owns values and the ISA port; artifacts lends captured code and
structural ELF facts; `oer-analysis-riscv-lift` interprets instructions and
relocations; `oer-analysis-blobray-analysis` builds local graphs and coverage. Application
enumerates objects, prepares each object once for all its functions and owns
the visit. No analysis or backend module opens a path.

The artifact view lays an image's memory out by its loaded sections
([static RV32 images](../../../riscv-program/README.md)): they must not
overlap, each must be the bytes a load segment carries at its address, and
selected code must agree with an executable section in an executable segment.
A thread-local template and a segment holding both code and data sections
are accepted; dynamic loading, runtime relocations, RV32E/quad-float ABI and
writable code sections are outside this static profile. Static relocation
sections retained by `--emit-relocs` are provenance; their edits are not
applied again during value/flow interpretation. Constants come from sections
neither writable nor executable, and from writable sections only inside the
caller's [read-only windows](#read-only-windows), an assertion about the
chip's memory map that no section flag makes. Single-precision
instructions are decoded and lifted for their integer and memory effects only;
the FP register file is not modeled.

### Structural decoding

Decoder policy 1 uses `oer-analysis-riscv-decode` through an independently injected RV32 decoder,
made for each file by the set it is read by ([instruction sets](../inventory/README.md#instruction-sets)).
It decodes, of that set, the RV32IMAC encodings, the backend's Zba/Zbb/Zbs, Zcb, Zcmp and
single-precision F forms, and records an encoding outside the set as a gap.
Printed instruction text is versioned with that decoder, not a parsing interface;
bytes, offsets and typed flow are the structural interface. Calls use ABI link
registers x1/x5; the decoder marks returns (a `jalr` through `ra` or `t0` at
offset zero that links neither, and the returning Zcmp pops) as `return`
flow, which describes the calling convention, not proof about the dynamic
register value. Other indirect transfers remain unresolved. A direct call records its target but does not enqueue the callee.

Records include instructions, maximal decoded basic blocks, instruction-origin
edges, relocation references and gap ranges. Block IDs are their start offsets;
edge `from` is the controlling instruction offset, not a guessed load address.
Direct fallthrough,
taken branches, jumps, calls, possible continuations, returns, stops and conflicts
are distinct. Unvisited bytes can coexist with complete reachable decoding;
gap records also explain explicit unsupported or conflicting boundaries.
ELF `$d`/`$x` mapping symbols prevent decoding declared data as instructions.

References retain relocation section/index/type/addend and original symbol
identity, raw name bytes, binding and definition kind. Interpreted references keep
separate target and HI/LO pairing evidence. CALL/CALL_PLT, branch/JAL/RVC branches,
absolute HI/LO, PC-relative HI/LO and R_RISCV_32 are recognized. HI/LO pairing uses
relocation identity, never adjacency or equal names. NONE/RELAX/ALIGN remain
metadata, including validated null-symbol references. REL implicit addends and
other relocation types remain uninterpreted rather than being filled with zero.
Named external references need no chosen implementation or final address.

Coverage has independent `decoding`, `control_flow` and `references` fields for
this local scope. A partial function is an analyzed outcome, not a failure.
A fact of the function, its section or its object blocks that function only,
with its reason. Every error fails the whole call with its own code: an input
whose bytes break their format (`integrity`), a fault of the tool
(`invariant`) and exhausted limits.

Names are capped at 4096 bytes and serialized records/manifests at
64 KiB. Graph queues are marked before insertion and cannot grow through cycles.
A function's records are collected, presented to the
caller's visit and released before the next function.

### Values and memory effects

Function records carry register values, memory accesses, transfers and
semantic gaps beside the structural records.

The domain `FunctionSemantics` port extends decoding with typed operations and
relocation roles. The RISC-V backend lifts decoded instructions, never display
text. Analysis owns an iterative fixed-point computation over the existing CFG;
application owns the caller's visit. The computation borrows
captured bytes, an ISA port, control and a sink. It cannot
obtain filesystem or hardware-description access.

Register values are unknown, RV32 constants, image virtual addresses, section-relative addresses, exact
symbol references with addends, offsets from the entry stack pointer, or flat expression IDs. Entry
`x0` is zero, `sp` denotes its entry value, and other registers have symbolic entry values.
Stack-relative values express provenance, not allocated or accessible memory.
Exact incoming values join into canonical sets of at most eight alternatives.
The leaves are constants, image/section addresses, physical symbols and entry-stack
offsets; sets cannot contain other sets, expressions or unknown leaves. Arithmetic
uses bounded Cartesian products and immutable loads read every candidate. These
are may-values: branch correlation is not retained and membership does not prove
that a runtime path selects that value. A ninth distinct result widens to unknown
and emits `alternative-limit`, making semantic completeness false. Unequal
symbolic expressions and incomplete relocation uppers still join to unknown.

Alternative storage and its lookup index belong to the analysis phase and charge
work; exhausting it fails the call. JSON uses
`{"kind":"alternatives","values":[{"kind":"image-address","address":4096},{"kind":"image-address","address":8192}]}`;
human output uses `one-of{... | ...}`. Analysis never selects one of these
callees or composes it as a definite call. Expressions retain alternative operands.
Branches are not pruned and computed indirect destinations do not extend the CFG,
with one exception the build's facts prove: a compiler jump table.

### Jump tables

A compiler dispatches an RV32 `switch` through a read-only table:
`lui`/`addi` of the table, `slli index, 2`, `add` (or `sh2add`), `lw`,
`jalr zero, 0(target)`. The value analysis records each such jump as a
`dispatch` (`{offset, base, index, scale, displacement}`): the target is the
word loaded from `base + (index << scale) + displacement`, with the load,
addition and scaling on the jump's unique predecessor chain; `base` is the
constant, image address or object symbol the
addition reads, so a base the block or a loop's preheader forms gives the
same record on every pass even when the index merges to an unknown value.
A dispatch's table is proven by the build's facts (`oer-analysis-riscv-model`'s
`TableEntries` port):

- In a relocatable object (`oer-analysis-riscv-program`'s `ObjectTables`), a table has
  no label, so the bounds check guarding the dispatch states the entry count
  (at most 4096): the dispatch block's only incoming edge must be the
  in-range side of a conditional branch on the same, known index against a
  constant, the fall-through of `bltu limit, index` / `bgeu index, limit` or
  the taken edge of `bltu index, limit` / `bgeu limit, index`; a comparison
  elsewhere in the function bounds nothing. Every selected entry must carry
  an `R_RISCV_32` relocation with an explicit addend (`SHT_RELA`; a `SHT_REL`
  table keeps its addends in the words and is not proven) to a label inside
  the function.
- In a static image linked with `--emit-relocs` (`ImageTables` over the
  image facts), a table the compiler labelled (`.LJTI*`) is the run of words
  the link kept relocated from its label to the next symbol of its section,
  with or without a bound: the dispatch of a Rust `async` state machine,
  whose state index no check bounds, is followed. A sized read-only data
  object is its words; with a bound, the bound's count of read-only words.
  These need no relocations: an image linked without them proves every
  such table but a labelled one no check bounds.

The dispatch records the load's immediate byte `displacement`. Unlabelled
tables are read from `base + displacement`, wrapping at RV32 width; a sized
data object must start at that effective address. A labelled table has two
candidate starts: `L1 = base + displacement` and, for a negative displacement,
`L2 = base`. Exactly one must start a labelled table; two labels are ambiguous
and prove nothing. L1 uses the ordinary length rules. L2 requires
`(-displacement) % (1 << scale) == 0` and at most 4096 skipped indices, uses
the whole labelled chain, and adds `(-displacement) >> scale` to a known
`first_case`; an unknown `first_case` remains unknown. A data object or a bound
cannot justify L2. Each possible base must prove its own complete table.

Every entry must land inside the function. The function is then analyzed
again with those targets as jumps; passes repeat while each proves again
every table it followed and more, so a dispatch reached only through another
table's case (a nested `switch`) is followed too. A pass that no longer
proves a table it followed proves none: the function is then reported
without following any table. The recognizer and these passes are
`oer-analysis-riscv-analysis`'s (`RecognizedTables`, `research_following_tables`); the
stack analyzer runs the same driver. The facts this needs, the recognizer's
indexes and the found entries are held for the operation, and every record the recognizer visits is charged to the work budget; a return
(the decoder's `return` flow) is never a dispatch. A dispatch whose table the facts
do not prove stays an indirect gap. `function-records` lists each followed table
as `jump_tables` (`{site, first_case, entries}`, entry `i` being case
`first_case + i`, where `first_case` undoes GCC's subtraction of the smallest
case from the switch value, seen through an addition of a constant on either
side or a subtraction under any 8- or 16-bit zero extension; `first_case` is
`null` for any other index shape, and then no case value is claimed), and the
human format prints `jump table +site: +target <- cases …` with those case
values, or `<- entries …` with entry indexes when they are unknown, after the
listing.

Loads retain address and width. In the static ELF image profile, the bytes of
loaded sections neither writable nor executable supply constants, with signed
byte/halfword extension, and so do writable sections inside the caller's
[read-only windows](#read-only-windows). Other writable memory, code, zero-fill
(`NOBITS`) and unmapped addresses remain symbolic loads; atomic load results remain unknown. Stores retain address, width and source value. Atomic operations retain their read/write kind and
conditional store behavior without modeling memory or reservations. Calls are
opaque effects: their possible continuation forgets registers except x0 and symbolic x10/x11 call results. Unknown operations and conflicting instruction
boundaries are explicit gaps and cannot propagate stale values. Missing decoded
regions remain structural gaps. Semantic coverage is separate from value
precision: an unknown input does not make a modeled instruction unsupported.

HI/LO address formation requires compatible relocation identities and an actual
flowing upper value. PC-relative pairs use their recorded label relationship;
a partial pair never becomes a complete address. RV32 integers wrap according to
the ISA; symbolic address arithmetic keeps provenance only for representable
transformations. MMIO naming, call composition, mutable memory forwarding, table models and machine execution remain outside this profile.

The solver keeps at most one queued item per node, and charges every transfer to the shared
work budget. Fixed-point records are emitted once in offset order.
Resource exhaustion fails the call with the phase it reached.

During `analyze-values`, the run position's `table` is the code section index and
`entry` is the current instruction's section offset or image virtual address. The integer
semantics follow the
[RISC-V integer ISA](https://docs.riscv.org/reference/isa/unpriv/unpriv-index.html)
and [RISC-V ELF relocation ABI](https://riscv-non-isa.github.io/riscv-elf-psabi-doc/).
Known-address counts include symbolic and stack-relative expressions; they do
not imply a final load address, valid mapping, alignment or successful access.

Address expressions denote RV32 base-plus-offset arithmetic modulo 2^32; their
signed metadata offsets use checked i64 arithmetic. An overflowing metadata
expression becomes unknown. Both linked calls and relocation-identified tail
calls are opaque effects at the transfer instruction; their AUIPC upper alone
is not a resolved address or an unknown relocation diagnostic.
