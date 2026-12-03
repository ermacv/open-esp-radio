# Interfaces, identities and formats

Reference application owners, content identities, result assessment and native formats.

[Choose a task](../../README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Owners and interfaces

| Crate | Responsibility |
| --- | --- |
| [domain](../../../blobray-domain/README.md) | Identities, records, limits and portable control/stream ports |
| [artifacts](../../../blobray-artifacts/README.md) | ELF/AR inventory over borrowed captured bytes |
| [verification](../../../blobray-verification/README.md) | Concrete observation comparison and verdicts |
| [analysis](../../../blobray-analysis/README.md) | Code closure and register navigation over the shared function analysis |
| [riscv](../../../blobray-riscv/README.md) | Concrete RV32 execution over the shared decoder and lifter |
| [application](../../../blobray-application/README.md) | Operations over given executables: inventory, library analysis, linking, data and in-process comparison |
| [linker](../../../blobray-linker/src/lib.rs) | Linux adapters of the external ELF linkers behind `LinkerHost` |
| [cli](../../src/main.rs) | CLI rendering and host composition |

Which crate may depend on which, the `oer-riscv-*` crates of the
[shared RV32 layer](../../../riscv-README.md) included, is the enforced table
of [Blobray's architecture](../../../blobray-docs/design/architecture.md#crates-and-modules).

Every operation is a function call over `oer_tools_analysis_blobray_application::in_process::Executable`
values, a `WorkingMemory` and a `RunControl`; the
[contracts](../../../blobray-docs/design/contracts.md#operations-in-process) list them.
Libraries do not discover executables, install signal handlers or change
process-global state. The host supplies the decoder/executor and the linker
adapter.

## Identity and schema 1

[Domain records](../../../blobray-domain/src/lib.rs) define identities:

- `ArtifactId` hashes exact bytes with SHA-256.
- `ObjectId` combines the container artifact with standalone or zero-based archive
  payload ordinal. Archive index/name-table metadata does not consume ordinals.
- `SymbolId` includes object, table kind, table section and entry index.

Inventory retains sections, static/dynamic symbols including null/local/weak/
common/undefined entries, raw metadata and REL/RELA references. Malformed names,
invalid references, unreadable members and unknown remaining membership are
explicit diagnostics. Packed RELR decoding and nested archive expansion are
unsupported. Inventory never chooses linker definitions or proves equivalence.
The initial interpretation target is `riscv32-ilp32`; structural ELF32/64 reading
is independent of target execution support.

## JSON and checks

Typed clients decode `--format json` output with the host library's
`oer_tools_analysis_cli::wire` module. The renderer emits the same types, and their
payloads are the application and domain records, so clients never copy a
schema.

### Current formats

| Document | Schema | Shape |
| --- | --- | --- |
| `register-accesses` | `REGISTER_ACCESSES_SCHEMA` 13 | `{schema, analysis_resources, inputs, abi, call_summaries, read_only, symbolic_stores?, pointer_chains?, analyzed_functions?, call_results?, records, groups?, summary}`, records streamed; `groups` only with `--group-by`; a store observation carries `stored`, a load its typed bit classes in `reads` (`uses`, `unknown`, `preserved`, `unused`); a `call-argument` sink carries nullable `callee: {address, function, name}`; an unresolved observation carries its `indexed` progression when it has one; `summary` (its own `schema` 4) carries `partial_causes`, `indexed_addresses` both `contract_narrowed_bits` / `contract_may_narrowed_bits`, all `signature_conflicts` and `signature_audit_incomplete` |
| `function-records` | `FUNCTION_RECORDS_SCHEMA` 11 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, functions, missing}`; an analyzed function carries every record of its analysis (a table dispatch as a `dispatch` record: `{offset, base, index, scale, displacement}`) and `jump_tables` it followed: tagged `table` with ordered `entries`/`first_case`, or `target-set` with `targets` and no index mapping |
| `mmio-diff` | `MMIO_DIFF_SCHEMA` 6 | `{schema, analysis_resources, old, new, abi, call_summaries, pointer_chains?, read_only, ranges, functions, changes, uncertain, blocked, gaps}`, each gap `{input, object, reason}`; each uncertain function `{function, state, complete}`; each change `{function, state, complete, removed, added, unresolved}`, `state` the old and new build's `analyzed`, `blocked` or `absent`, an access `{location, operation, width?, mask?, reads?, stored?}`, a load's `reads` masks `{used, preserved, unknown, unused}` omit sinks and limit reasons; a stored run `{low, width, source}` with `source` `constant` (`{value, symbol?: {name, offset}}`), `entry-register`, `load` or `unknown` |
| `field-accesses` | `FIELD_ACCESSES_SCHEMA` 7 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, offset, width, functions, blocked, partial, partial_causes, gaps, unknown_addresses}` |
| `callers` | `CALLERS_SCHEMA` 6 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, symbols, callers, stored, scan, functions, blocked, partial, partial_causes, gaps}`; references carry `kind`, `destination`, `relocation_kind`, `alternatives`, `offset` and `site`; `stored` carries candidate `stored-word` / `materialized` records, never call proof |
| `call-arguments` | `CALL_ARGUMENTS_SCHEMA` 7 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, symbols, callers, blocked, partial, partial_causes, gaps}`; each site carries `kind`, `destination` and `alternatives` alongside `offset`, `target`, `arguments` |
| `symbols` | `SYMBOLS_SCHEMA` 2 | `{schema, analysis_resources, inputs, symbols}` |
| `strings` | `STRINGS_SCHEMA` 2 | `{schema, analysis_resources, inputs, strings}` |
| Linked image manifest | 4 | `ImageManifest` |
| Execution request | `EXECUTION_SCHEMA` 25 | `ExecutionRequest` |
| Errors | 1 | `{schema:1, error:{code, message, memory}}` on stderr |

`partial_causes` is `{decoding, control_flow, references, opaque_calls,
value_limits, expression_limits?, other}`: `expression_limits` is omitted when
zero and defaults to zero on input. Each field is the number of partial
functions with that cause
(an undecodable instruction; an unexpanded indirect jump, conflicting
boundaries or an instruction with an unknown relocation; an unresolved
relocation; a call whose callee is not analyzed; a value whose alternatives
exceeded their bound; an exhausted function expression pool; none of these).
A function with several causes counts
under each, so the causes can sum to more than `partial`, and every partial
function counts under at least one. The human summaries list the nonzero
causes as `(by cause: …)`.

Partial research exits 0. Failures print the error document and exit nonzero.
Error codes are machine interfaces; descriptive prose is not a parsing key.

```console
cargo test --manifest-path tools/analysis/cli/Cargo.toml --workspace
cargo clippy --manifest-path tools/analysis/cli/Cargo.toml --workspace --all-targets
```

Tests use synthetic binaries.

Every CLI analysis document carries `analysis_resources` from the shared RV32
model: the `blobray-cli` profile, effective operation limits (including CLI
overrides), local-budget formulas, the value-alternative capacity, charged work,
peak admitted bytes, typed-limit event counts, distinct affected functions and
output records carrying a limit reason. `events_by_reason` also separates those
three counts per reason. Filtering changes output counts, not analysis events.
`unaccounted` lists limits without typed local provenance. An operation failure
is an error on stderr, with no successful resource document.
