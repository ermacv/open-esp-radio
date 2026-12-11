# Investigation workflows

The following profiles define current support; a use case missing here is not
provided. Blobray has no general equivalence proof, TUI, project repository,
cache, provider registry, or correspondence between library versions. The
[command reference](../../cli/README.md) owns syntax and format versions.

| Scenario | Status and boundary |
| --- | --- |
| Inventory of an archive or ELF | Implemented in process; partial inventory remains explicit |
| Whole-library function analysis | Implemented in process; blocked functions and gaps are outcomes |
| Library register accesses → review → source-model publication | Implemented; Blobray observations and source-owned hardware acceptance remain separate |
| Exact data ranges → bytes with provenance | Implemented for captured RV32 ELF bytes; relocations are counted, never applied |

### Contract verification links

| Contract | Implementation | Regression coverage |
| --- | --- | --- |
| Failed record growth releases the incoming payload without losing old records | [record memory](../../riscv-model/src/record_memory.rs) | `failed_record_growth_rolls_back_payload_and_allows_reuse` in the same module |
| Inventory keeps repeated members distinct and broken framing visible | [captured executables](../../blobray-application/src/captured.rs) | [inventory tests](../../cli/tests/inventory.rs) |
| Exact data ranges keep their provenance and reject unmapped ranges | [data export](../../blobray-application/src/data.rs) | [data tests](../../cli/tests/data.rs) |
| Section relocation admission supports small extents | [prepared object](../../blobray-artifacts/src/function.rs) | `ten_thousand_section_relocations_fit_small_function_capacity` in [analysis tests](../../cli/tests/analysis.rs) |
| A memory failure names the phase it happened in | [in-process limits](../../blobray-application/src/in_process.rs) | `value_state_capacity_failure_names_its_phase` in [analysis tests](../../cli/tests/analysis.rs) |

## Workflow contract map

These routes define Blobray's user-facing responsibilities. An arrow transfers
a typed request or result, never a path the operation reopens.

| User question or action | Operation route | Governing contract | Acceptance scenarios |
| --- | --- | --- | --- |
| What is in these inputs, including missing/unsupported parts? | executable → artifacts inventory | [Artifact inspection](contracts.md#artifact-inspection), [identity](contracts.md#identity) | archive occurrence identity, thin archive coverage, malformed member coverage |
| What does this library's code do? | executables → library analysis with ISA ports → outcomes | [Analysis ports](contracts.md#analysis-ports) | unknown source mappings, API and CLI parity, work exhaustion, bounded graph traversal |

A workflow requires all its relevant authority, resource and coverage contracts,
not just its successful path. Resource containment does not make a wrong symbol
association correct.

## Inspect inputs

The caller supplies vendor libraries or linked images as bytes. Inventory
reports every object, member ordinal, symbol, section, relocation, unsupported
content and missing thin member. A malformed member is an inventory outcome; it
cannot disappear from archive-wide coverage. A thin archive's members are given
as executables of their own.

## Analyze a library

Library analysis visits every function symbol of an executable section of
every given object and reports, per function, its records, control-flow
coverage and value-semantics summary, or why it is blocked. Code no function
covers is reported as a gap. Register accesses are the memory addresses these
functions access, filtered by optional ranges. A repeated request recomputes
its result; no computation is reused.

## Recover a table or coefficient

The caller selects an exact object and sized symbol or explicit section/image
range. Export returns the captured bytes and, per span, the relocation counts
that constrain their interpretation. Writable bytes describe initialization,
not runtime state. The observation is evidence, not an accepted interpretation.
Required recovered hardware tables and calibration coefficients retain source
identity, purpose, representation and applicability under the
[source policy](../../../../docs/source-policy.md). Their binary origin does not
justify dropping them or substituting another profile.

## Update a vendor library or interpretation input

A changed library is different content with its own identities. Reviewed
contracts and register models change through Git review. No correspondence or
automatic transfer of research between library versions exists.

## Acceptance scenarios

Each scenario states observable behavior Blobray guarantees; the table is not a
record of tests already run. Synthetic ELF/AR fixtures exercise contracts
without vendor inputs. Tests assert observable behavior and ownership rather
than internal layout or generated register constants.

| Contract | Scenario | Required observable result | Responsible boundary |
| --- | --- | --- | --- |
| archive occurrence identity | Two archive members have equal names and bytes; symbols repeat across tables | Every occurrence remains selectable by its ordinal | artifacts, domain |
| thin archive coverage | Thin archive with external members | Every member is reported with a missing-member diagnostic; the caller gives the members themselves | artifacts |
| malformed member coverage | Mixed or malformed archive members | Every payload occurrence has an outcome; supported subsets cannot claim complete archive coverage | artifacts, analysis |
| unknown source mappings | Required source mapping or relocation is unknown | Affected claim is incomplete, never inferred from an equal label or placeholder value | artifacts, analysis |
| work exhaustion | Exhaust work in an ELF table, member iteration or long name | Typed resource failure retains the last position | application, artifacts |
| scratch reuse | Exhaust scoped scratch, unwind a phase, then start another | Typed capacity failure; no escaped reference or stale ID; temporary capacity is reusable | computing module |
| deterministic accounting | Repeat with the same work policy and budget; overflow a counter | Deterministic accounting and checked arithmetic; no budget reset or wraparound | application |
| bounded graph traversal | Cyclic CFG/call graph or nonconvergent dataflow | Program traversal is iterative and bounded with declared completeness | analysis |
| retained allocation accounting | A sink retains records or a phase grows a buffer | Simultaneous allocations and result lifetimes remain charged | consumer, application |
| API and CLI parity | Issue equivalent requests through API and CLI/JSON | Same selection, results and diagnostics; only presentation differs | application, frontends |
| standalone build | Build generic Blobray without open-radio-specific code | No generic dependency on production code or chip hosts | crate dependency checks |
| dependency direction | Attempt a forbidden crate dependency | Dependency checks reject it | architecture checks |

## Contract enforcement

Crate-graph checks enforce dependency direction and standalone composition. They
cannot establish module authority or lifetime safety; behavioral tests cover
resource failures and claim semantics.

Capability tests establish what the supplied API permits, not an OS security
sandbox: code linked with `std` can still attempt ambient filesystem or process
access. Source/dependency review must reject such hidden access in computation
modules.

Tests use synthetic AR/ELF inputs for structural contracts. Nested/compressed
formats not supported by a parser test explicit coverage gaps, not nonexistent
decompression behavior. Real vendor cases supplement these tests without
replacing them or entering tracked fixtures. Documentation validation alone
establishes neither runtime guarantees nor hardware qualification.

## Register discovery and source publication

Run `register-accesses` over the libraries. It reports each function's
observations, unknown/alternative addresses, blocked functions and gaps. An
instruction access width never becomes physical geometry or hardware behavior.

To publish source, the independent register tool initializes explicit empty
peripherals or imports CMSIS-SVD into an unreviewed native model. A source
review supplies canonical physical identities, evidence, applicability and hardware
semantics in reviewed packs. Validation composes those with the selected model,
memory/ownership and PAC policies, then generates all four outputs. There is no
automatic Blobray-to-hardware acceptance or binary-derived write-semantics fallback.
See the [source-authoring commands](../../../registers/generate/README.md) and
[library register accesses](../../cli/reference/registers-data/README.md#library-register-accesses).
