# Interfaces and ownership contracts

This is the contract authority for Blobray. It describes implemented
boundaries; a capability it does not describe is not provided. The
[command reference](../../cli/README.md) owns CLI syntax.
[Architecture](architecture.md) owns components and [workflows](workflows.md)
owns supported use cases.

## Operations in process

Every operation runs inside its caller's process over executables the caller
supplies as bytes. Nothing is imported, stored, journaled or published: an
operation returns its result, or streams it to a caller sink, and keeps no
state after it returns. There is no project, revision, run record, worker
process or recovery protocol.

| Operation | Inputs | Result |
| --- | --- | --- |
| `captured::inventory` | One executable | `ArtifactInventory`: container kind, member completeness, every object's content identity, ELF tables and diagnostics |
| `library::analyze_library` | Library executables and the ISA semantic port | One `LibraryOutcome` per function symbol of an executable section, plus gaps, in input, object and symbol order |
| `library::register_accesses` | Library executables and optional address ranges | Streamed `RegisterAccess` records and a `RegisterAccessSummary` |
| `data::export` | A `DataRequest` and the executable holding its object | `DataExport`: exact selected bytes with per-span provenance |

The CLI's commands and other host tools call these operations as a library.
JSON output is a serialization of the same typed results, not a second
implementation.

## Identity

`ArtifactId` is the SHA-256 of exact bytes. `Executable` pairs caller bytes with
that identity; a request names an executable only by content, and an operation
fails with `InvalidRequest` when a request names content it was not given.
Paths, file names and roles are presentation; they never identify an input.

| Identity | Meaning |
| --- | --- |
| `ArtifactId` | SHA-256 of an executable, a member's payload or a derived image |
| `ObjectId` | Executable identity plus standalone-object or archive-member ordinal |
| `SymbolId` | Object identity plus symbol-table kind, table section and entry index |

Archive member ordinals keep repeated names and repeated bytes as distinct
occurrences of one container content. A thin archive names external files
rather than holding members; its inventory reports every member with a
`MissingMember` diagnostic and the caller gives the member objects themselves.
A section offset identifies a location in an object section; an image address
identifies a location in a linked image and converts to a source location only
through that image's recorded mapping.

## Result assessment

Operation success and research completeness are separate. An operation that
returns has delivered a valid result; the result states its own coverage:

- an inventory is complete only when membership framing is intact and every
  object parsed without diagnostics;
- an analyzed function reports control-flow and value-semantics coverage
  separately, and a blocked function or a gap is an outcome, not a failure.

Unknown structure stays explicit and never becomes a zero-byte observation.
The CLI returns success for valid partial research.

## Resources and bounded computation

The caller owns every limit. `WorkingMemory` admits the capacity an operation
reserves; `RunControl` charges work units and checks the deadline; the
`in_process::Limits` control combines a work-unit limit, a wall-clock deadline
and the run position that a working-memory failure reports. A work or memory
limit that is reached fails the operation with `ResourceLimited`, a passed
deadline with `TimedOut`; nothing is truncated or returned as a partial
success. `Integrity` says an input is not what it claims; `Invariant` says a
contract between two of the tool's own modules broke, and is never a gap of
an input.

| Resource | Owner and contract |
| --- | --- |
| Input bytes | The caller; operations borrow them and never reopen a path |
| Working memory | The operation reserves capacity before growth; exhaustion is a typed failure naming the phase, input and member |
| Work and deadline | One control across the whole operation, never reset at a phase boundary |
| Scratch | Scoped owners release capacity on success, error and unwind |

Working-memory capacity, work units, elapsed time and process memory are
distinct quantities; capacity admission is not an RSS meter or a claim that
every heap allocation was charged. Input-controlled recursion is prohibited:
explicit stacks and queues are bounded, cyclic traversals declare their
termination, and nested scans take part in work accounting. Deadlines are
checked every 256 checkpoints. An opaque library call remains outside
cooperative cancellation.

A memory failure reports the rejected request size, the available capacity
and the last run position; it does not estimate the memory needed to finish.

## Artifact inspection

Artifact inspection returns every enumerated member and its parse outcome.
Broken member framing ends enumeration and records that the remaining
membership is unknown; a member whose payload is malformed is still a known
member, with a diagnostic and no ELF tables. Unsupported content contributes
explicit gaps. Symbol association and linker selection use different result
types: an inventory never decides which duplicate, weak or common definition
an original firmware link selected.

Prepared function and data views select `SHT_SYMTAB` or `SHT_DYNSYM` by
physical table kind, section and entry index; conventional section names are
not identities. One table of each kind is supported. Missing, duplicate or
mismatched tables and invalid indices fail explicitly. Dynamic symbols in
static RV32 objects remain ordinary metadata and grant no dynamic loading or
TLS support. Static relocations keep their own `sh_link` table independently of
the selected symbol.

Artifacts owns parsed ELF views, symbol targets and section metadata.
`with_prepared_object` owns captured bytes in a callback scope;
`prepare_captured` borrows caller-owned immutable bytes for repeated visits.
Both verify the payload digest, admit metadata and keep function views borrowed
from the prepared object. Analysis owns normalized section references and logarithmic
offset, symbol and relocation-pair lookup. Whole-section HI/LO resolution
preserves missing and ambiguous outcomes.

## Captured data

`DataRequest` names one object by `ObjectId`, an optional anchor symbol and
1–32 ranges: a symbol with its size or an explicit length, a section offset and
length, or an image address and length. The export returns the exact bytes of
each range, concatenated, with a span per range recording its section and
section range, file range, image address when the object is an image,
writability, the SHA-256 of its bytes and the counts of section relocations,
relocations overlapping the range and relocations of unknown extent.

Image addresses resolve only through loaded sections, each the bytes a load
segment carries; a range with no exact section fails. Writable section bytes are initialization values only.
Relocations are never applied. `NOBITS` ranges, overflowing lengths, symbols
of another object and empty or oversized range lists are rejected. A
successful export claims no completeness or comparison result.

## Analysis ports

Library analysis visits every function symbol of an executable section with an
explicit or declared extent and produces a local graph with separately
qualified coverage. Its ISA port is injected; analysis never selects an
external symbol implementation, and there is no pass scheduler, provider
registry or computation cache. One prepared object serves all functions of an
object during one call.

Artifacts owns the borrowed `ImageMemory` view over the image's loaded
sections, each the bytes a load segment carries, with the caller's read-only
windows ([static RV32 images](../../riscv-program/README.md)). Analysis reads constant
bytes through that narrow port and cannot load files or request mutable
machine memory.

### Local value analysis boundary

The implemented [value and memory-effect contract](../../cli/reference/analysis/README.md#values-and-memory-effects)
extends local function analysis through an injected semantic port. The ISA
owner lifts operations and analysis owns fixed-point state. Unknown values,
incomplete effects and failed resource admission are distinct outcomes. No
hardware knowledge or executable memory environment is acquired implicitly.

## Finite value alternatives

The RV32 values profile preserves at most eight canonical exact alternatives
at a register join. Domain owns nonrecursive leaves and validates 2..=8 sorted
distinct entries. Analysis owns the finite lattice and admitted,
operation-local set/index storage. Values and expression outputs borrow no set
owner after analysis. No global cache or additional allocator authority exists.

Joins retain a may-set; arithmetic applies to each bounded operand pair and
immutable image loads require all candidate reads to be modeled. Unknown inputs
absorb exact information. Distinct expression IDs and incomplete relocation
uppers are not exact alternative leaves. Overflow emits `SemanticGap::AlternativeLimit`
and unknown, never a truncated set or a chosen target. Work/cancellation admission
includes set lookup/growth and each candidate evaluation. Cycles converge under
the finite-height lattice. A function holds at most `8*N+32` expressions for
`N` instructions. Once full, existing interned expressions remain usable and
new expressions become unknown. Analysis continues to convergence and emits
`SemanticGap::ExpressionLimit`; such a function cannot publish a call summary
and its summary outcome is `LocalBudgetExceeded` in scope `FunctionExpressions`.
Working-memory and caller run-control failures still fail the operation.

Register accesses match each possible address without changing the analyzed
facts. CFG edges and original instruction/relocation records remain provenance;
sets do not encode path correlation, prove reachability or expand indirect
control flow.

Contract regressions: analysis `value_sets::tests` and
`values::tests::joins_and_loops_converge_independently_of_visit_order`.

## Register research and source publication

Register accesses read the functions of the given libraries. Candidate
addresses, instruction access widths and expression masks are observations,
not physical register/field declarations. Unknown addresses, alternatives,
partial analyses and blocked functions remain visible. No hardware meaning is
inferred from a coincident address; the reviewed register model owns register
identity.

The independent register owner initializes editable source models from explicit
peripheral geometry and imports CMSIS-SVD into the same native source format.
Neither operation accepts hardware claims. Imported XML is retained verbatim;
unsupported XML extensions are not promoted to native semantics. Reviewed source
assertions, applicability, evidence and publication policy remain explicit inputs
to validation and the existing four-output publisher. Blobray does not acquire
register-generation or production dependencies.
