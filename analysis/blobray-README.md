# Blobray

Blobray investigates captured RV32 ELF/archive inputs inside the calling
process and returns analysis results. `cargo blobray` runs the CLI; other
host tools call the same operations as a library. Inputs are given as bytes
and identified by their SHA-256 content; nothing is imported, stored or
published.

Blobray, like all of `analysis`, is a general-purpose analyzer of
binaries: it names no vendor and no chip.

Use Blobray when the missing information is in a captured binary: where a
register is accessed, which calls reach it or what data a function consumes.
Implementing the hardware operation belongs to the PAC, the blocks, the PHY and the driver;
choosing protocol behavior belongs to the portable protocol layer.

## Choose a task

Real input needs your own identified binaries.

| Task | Interface | Reference |
| --- | --- | --- |
| List symbols and strings | `blobray symbols`, `blobray strings` | [Symbols and strings](cli/reference/inventory/README.md#symbols-and-strings) |
| Check the set each file is read by | `blobray instruction-sets` | [Instruction sets](cli/reference/inventory/README.md#instruction-sets) |
| Inspect inputs | `oer_analysis_blobray_application::captured::inventory` | [Inventory](cli/reference/inventory/README.md#inventory) |
| Investigate code | `blobray function-records`, `blobray field-accesses`, `blobray callers`, `oer_analysis_blobray_application::library::analyze_library` | [Function analysis](cli/reference/analysis/README.md#function-analysis-contract) |
| Investigate call arguments | `blobray call-arguments` | [Call arguments](cli/reference/analysis/README.md#call-arguments) |
| Follow a parameter to the values that reach it | `blobray parameter-origins` | [Parameter origins](cli/reference/analysis/README.md#parameter-origins) |
| Investigate registers | `blobray register-accesses` | [Library register accesses](cli/reference/registers-data/README.md#library-register-accesses) |
| Check what a change does to the hardware | `blobray mmio-diff` | [MMIO difference between builds](cli/reference/registers-data/README.md#mmio-difference-between-builds) |
| Recover tables and coefficients | `oer_analysis_blobray_application::data::export` | [Tables and coefficients](cli/reference/registers-data/README.md#captured-data-tables-and-coefficients) |

| Question | Required input | Inspect in the result | Next action |
| --- | --- | --- | --- |
| What is in this archive or ELF? | The executable's bytes | Inventory and diagnostics | Select exact symbols or ranges |
| Which code accesses this MMIO range? | Libraries and an explicit address range | Observations, masks and unresolved addresses | Review physical meaning; do not infer register width from access width |
| What values or coefficients does this code use? | An exact object and data range | Exact bytes, provenance and relocation counts | Review and record required data with provenance |

## Loaded bit uses

`register-accesses` gives signature narrowing counts, and `reads` for each load observation. Source bit
positions belong to that load's access width. Each bit is in exactly one class,
with precedence `uses` > `unknown` > `preserved` > `unused`:

- `uses` names the branch, dispatch index, indirect target, memory address,
  store, call argument or return register the bit reaches. `Exact` records
  bit wiring; `May` records arithmetic, comparisons or differing mappings at
  a control-flow join. One bit can reach several sinks.
- `unknown` names where following a dependency stopped: a partial CFG edge,
  an untracked or escaping stack spill, an unsupported operation, or a work
  limit. An unrelated unknown value does not affect other loads.
- `preserved` identifies bits only stored back into the same word at their
  original positions, unchanged. A moved or inverted bit has a `Store` sink. An
  address computed anew by the same operations on the same values is the same
  word: a block's base made of its number, for one.
- `unused` contains the remaining bits proven to reach no sink or stopping
  point in the analyzed function.

Dependencies flow through instruction CFG edges to a fixed point, including
loops. Joins union sources; an exact mapping remains exact when all paths
carrying that source agree. Known stack offsets transfer byte dependencies
through stores and reloads. With an ABI and `--call-summaries`, the same pass
seeds entry argument registers to compute memoized callee contracts through
`riscv-model::calls::CallSummaries`. A first analysis records the direct/tail-call
graph without contracts. The second analyzes functions in callee-first SCC
order and supplies final records, result constants and argument dependencies.
Only bits consumed inside a callee emit `CallArgument`;
returned bits continue at their output positions in the caller's `a0`/`a1`.
Ignored arguments become unused unless they reach another sink. Summaries
include tail transfers and preserve the worse precision across the boundary.
Recursive components, unresolved/external targets, flow-incomplete callees
and exhausted summary budgets consume all argument bits with May precision.
Opaque-call and value-alternative gaps alone do not hide instruction flow;
other semantic gaps prevent narrowing through a summary. Summary stack or
unsupported-flow limits remain May consumption.
Argument sinks retain the resolved callee's address, captured defining function
and symbol name; unresolved indirect callees are `null`. Blobray does not
classify diagnostic functions. Calls clear clobbered registers and keep
callee-saved register dependencies. The expression DAG
continues to supply addresses and the selected load sites.

State sets and the work queue charge the caller's work checks. A function's dependency pass has an additional cap of
`max(100000, 512 * instruction_count)` work units, so a pathological CFG can
report `work-limit` without exhausting the
whole library operation. Known sinks take precedence over limits.

`stored` projects a second domain of the same CFG engine. Each register bit
holds one tag: unknown, zero, one, or a source bit; stack bytes hold eight tags.
This pass tracks every load word and entry register. Word tags use the address
and width, so distinct loads of the same word share a tag. `stored` is present
for stores in selected ranges, including selected indexed addresses; plain
unresolved stores carry none. Joins keep equal tags and
replace differing tags with unknown. Integer operations, stack forwarding and
callee return mappings use the common interpreter. Numeric alternatives retain
only constant bits shared by all alternatives. Its function budget has the same
formula, independently of the dependency pass. On exhaustion, stores outside
the forward closure of pending transfers retain their proven cells; literal
store facts remain available inside it.

Read dependencies describe paths carrying each physical source. Stored
provenance requires one word or entry tag across all incoming paths; loads of
the same word agree independently of their instruction sites.

Grouped human output prints `reads[used=... unknown=... preserved=... unused=...]`
with sink sites, precision and limit reasons. Read selection comes only from
this dataflow; no expression observations duplicate it. Blobray reports these paths; register checker policy,
reset comparison and field-model intersections belong to `cargo registers`.
Unresolved addresses remain in the output and cannot identify a register bit.

## Two different choices

- **Research method:** static analysis. An analysis is not an executed trace
  or an equivalence proof. An executed run, beside these analyses, is
  [`journal-run`](journal-run/README.md)'s: a function's bytes run on the
  evaluator over device models onto a journal, and two journals compared;
  `cargo vendor-run` ([`tools/vendor/run`](../tools/vendor/run/README.md)) runs
  a vendor's functions so against our procedures.
- **Output format:** `--format human` or `--format json`; this changes presentation,
  not the research method.

Related tools have different owners: `cargo registers` publishes reviewed
hardware interfaces; `cargo fw` builds repository images;
`cargo hil` obtains device observations. Blobray does not decide product readiness.

`cargo blobray` invokes the repository's command,
[`oer-tools-vendor-blobray`](../tools/vendor/blobray/README.md): the grammar and
output of `oer-analysis-cli`, whose
[operator index](cli/README.md#reference-navigation) describes that interface,
over this repository's files and its pinned artifacts (`ROLE=pin:CHIP/ID`).
CLI and JSON use the same application operations. `--help` is available on the
top-level command and subcommands. Blobray has no TUI or code generation.

## Start an investigation

The Blobray CLI is a member of the repository's root
Cargo workspace. It shares its `Cargo.lock` and `target` directory. From the
repository root, `cargo blobray` runs `oer-tools-vendor-blobray` with the
`tools` profile. The general command, `blobray` of
`oer-analysis-blobray`, reads only the files a caller names
(`ROLE=PATH`).

Use `cargo blobray` in the checkout: Cargo rebuilds the CLI when its Rust
inputs or the tracked chip fact layers (`oer-build-chip-facts`) change. A
directly invoked binary checks every layer file of a pinned input's chip
against the one compiled in and refuses changed or newly added layers with a
`cargo blobray` rebuild message before resolving the artifact. Both the tools
and debug profiles use this check; even a comment change in a layer requires
a rebuild.

```console
cargo build --profile tools -p oer-tools-vendor-blobray
cargo blobray --format json register-accesses --input lib=/path/to/lib.a --range 0x60000000:0x100000
```

`--max-work-units` bounds each command cooperatively inside its
process; the process's heap has a 4 GiB limit, at which Rust prints
`memory allocation of N bytes failed` and aborts
([resources](cli/reference/resources/README.md#the-heaps-limit)). CLI/JSON share the
[application](blobray-application/README.md) operations. Register accesses are
observations, separate from reviewed physical declarations.

The analysis commands take their assumptions as flags, each off by default
and recorded in the JSON document when given: `--abi`, `--call-summaries`,
`--read-only`, `--pointer-chains` (follow pointers loaded from named or
constant words, at a cost in memory;
[pointer chains](cli/reference/analysis/README.md#function-analysis-contract))
and, on `register-accesses`, `--symbolic-stores` and `--analyze-named`
(analyze the `--function` names alone instead of filtering the whole
analysis; [library register accesses](cli/reference/registers-data/README.md#library-register-accesses)).

Register source publication belongs to the independent
[register tool](../build/registers/generate/README.md). It consumes reviewed hardware models and
policies, without loading an investigation or executing captured code.

```console
cargo registers validate --chip <chip>
```

The [architecture](blobray-docs/design/architecture.md), [contracts](blobray-docs/design/contracts.md)
and [workflows](blobray-docs/design/workflows.md) describe the implemented scope. Qualifying production behavior remains an external responsibility.
