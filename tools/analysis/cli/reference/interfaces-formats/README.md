# Interfaces, identities and formats

Reference application owners, content identities, result assessment and native formats.

[Choose a task](../../README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Owners and interfaces

| Crate | Responsibility |
| --- | --- |
| [domain](../../../blobray-domain/README.md) | Identities, records, limits and portable control/stream ports |
| [artifacts](../../../blobray-artifacts/README.md) | ELF/AR inventory over borrowed captured bytes |
| [analysis](../../../blobray-analysis/README.md) | Register-access recognition and navigation over the shared function analysis |
| [application](../../../blobray-application/README.md) | Operations over given executables: inventory, library analysis and data |
| [cli](../../src/main.rs) | CLI rendering and host composition |

Which crate may depend on which, the `oer-riscv-*` crates of the
[shared RV32 layer](../../../riscv-README.md) included, is the enforced table
of [Blobray's architecture](../../../blobray-docs/design/architecture.md#crates-and-modules).

Every operation is a function call over `oer_tools_analysis_blobray_application::in_process::Executable`
values and a `Work`; the
[contracts](../../../blobray-docs/design/contracts.md#operations-in-process) list them.
Libraries do not discover executables, install signal handlers or change
process-global state. The host supplies the decoder.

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
unsupported. Inventory never chooses linker definitions.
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
| `register-accesses` | `REGISTER_ACCESSES_SCHEMA` 14 | `{schema, analysis_resources, inputs, abi, call_summaries, read_only, symbolic_stores?, pointer_chains?, analyzed_functions?, call_results?, records, groups?, summary}`, records streamed; `groups` only with `--group-by`; a store observation carries `stored`, a load its typed bit classes in `reads` (`uses`, `unknown`, `preserved`, `unused`); a `call-argument` sink carries nullable `callee: {address, function, name}`; a `blocked` record carries `{function, reason}`; an unresolved observation carries its `indexed` progression when it has one; `summary` (its own `schema` 4) carries `partial_causes`, `indexed_addresses` both `contract_narrowed_bits` / `contract_may_narrowed_bits`, all `signature_conflicts` and `signature_audit_incomplete` |
| `function-records` | `FUNCTION_RECORDS_SCHEMA` 14 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, functions}`; a blocked function carries `{function, reason}`; an analyzed function carries every record of its analysis (an instruction of several steps, such as a Zcmp push or pop, has one `value` record a register it writes and one `memory-access` record a word, together and in the order of its steps) (a table dispatch as a `dispatch` record: `{offset, base, index, scale, displacement}`) and `jump_tables` it followed: tagged `table` with ordered `entries`/`first_case`, or `target-set` with `targets` and no index mapping |
| `mmio-diff` | `MMIO_DIFF_SCHEMA` 8 | `{schema, analysis_resources, old, new, abi, call_summaries, pointer_chains?, read_only, ranges, functions, changes, uncertain, ambiguous, blocked, gaps}`, each gap `{input, object, reason}`; a function `{input, member, symbol, name}` by its place, `symbol` its `{object, table, table_section, index}` and `name` its symbol name; `evidence` tagged `kind` `same-name`, `same-member-name`, `same-demangled-name`, `exact-body`, `call-graph`, `similar` (`ppm`), `dominant` (`ppm`, `runner_up_ppm`) or `neighbourhood` (`support`, `ppm`); each uncertain pair `{old, new, evidence, state, complete}`; each change `{counterparts, state, complete, removed, added, unresolved}`, `counterparts` tagged `kind` `pair` (`{old, new, evidence}`), `old` or `new` (`{function}`); each ambiguous function `{function, build, state, complete, accesses, unresolved, candidates}`; `state` the old and new build's `analyzed`, `blocked` or `absent`, an access `{location, operation, width?, mask?, reads?, stored?}`, a load's `reads` masks `{used, preserved, unknown, unused}` omit sinks and limit reasons; a stored run `{low, width, source}` with `source` `constant` (`{value, symbol?: {name, offset}}`), `entry-register`, `load` or `unknown` |
| `field-accesses` | `FIELD_ACCESSES_SCHEMA` 7 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, offset, width, functions, blocked, partial, partial_causes, gaps, unknown_addresses}` |
| `callers` | `CALLERS_SCHEMA` 7 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, symbols, callers, stored, scan, functions, blocked, partial, partial_causes, gaps}`; references carry `kind`, `destination`, `relocation_kind`, `alternatives`, `offset` and `site`; `stored` carries candidate `stored-word` / `materialized` records, never call proof |
| `parameter-origins` | `PARAMETER_ORIGINS_SCHEMA` 4 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, declarations, symbol, parameter, origins, shared, stores?, blocked, partial, partial_causes, gaps, scan}`; `declarations` gives each declaration (`declared`: `word` with `address`, `value`, or `bytes` with `start`, `length`; `source`) with its `agreeing` stores (`function`, `offset`) and its `unchecked` ones (`function`, `offset`, `value` as an address term); an origin is `value` (`value`, `chain`) or `unknown` (`chain`, `stop`); a chain's site carries `caller`, `offset`, `kind`, `argument` and, when its caller's analysis read any, `declarations` (their indexes); `shared` names each joined name with its several `definitions`; `stores` (with `--stores`) gives each store's `function`, `offset`, `width` and `address` term |
| `call-arguments` | `CALL_ARGUMENTS_SCHEMA` 8 | `{schema, analysis_resources, inputs, abi, call_summaries, pointer_chains?, read_only, symbols, callers, blocked, partial, partial_causes, gaps}`; each site carries `kind`, `destination` and `alternatives` alongside `offset`, `target`, `arguments`; an `unknown` argument carries its `cause` (`no-value`, `load`, `call-result` with its `callsite`, `arithmetic`) |
| `symbols` | `SYMBOLS_SCHEMA` 2 | `{schema, analysis_resources, inputs, symbols}` |
| `strings` | `STRINGS_SCHEMA` 2 | `{schema, analysis_resources, inputs, strings}` |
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
A command writes its document only once it has succeeded: a failure after the
first record leaves stdout empty, in both formats.

### Names and exit status

A name a command takes as a query must be held by some input, or the command
refuses it with `not-found` before the analysis, naming every absent name by
its option. `--function` (`register-accesses`, `function-records`) needs a
function symbol defined in a nonempty executable section; `--symbol`
(`callers`, `call-arguments`) and `--call-results` need any symbol table
entry, defined or referenced; `strings --object` needs an archive member of
that name. `symbols --match` is a search, and its empty answer is an answer;
the names of a `--signatures` file are a dictionary, not a query.

| Exit | Meaning | Error codes |
| --- | --- | --- |
| 0 | The answer, partial research included | |
| 1 | The request cannot be answered as asked | `invalid-request`, `not-found`, `incompatible`, `unavailable`, `needs-extent`, `conflict` |
| 2 | The command line does not parse | (clap) |
| 3 | An input is not what it claims, or the file system failed | `integrity`, `io`, `disk-full` |
| 4 | The work units are spent | `resource-limited`, `local-budget-exceeded` |
| 70 | The tool's own invariant broke | `invariant` |

`--width` takes 1, 2 or 4, the widths of a load or store, and
`--min-length` at least 1.

```console
cargo test --manifest-path tools/analysis/cli/Cargo.toml --workspace
cargo clippy --manifest-path tools/analysis/cli/Cargo.toml --workspace --all-targets
```

Tests use synthetic binaries.

Every CLI analysis document carries `analysis_resources` from the shared RV32
model: the analysis's name (`blobray-cli` unless `--analysis-profile` gives
another), the effective operation limits, local-budget formulas, the value-alternative capacity, charged work,
typed-limit event counts, distinct affected functions and
output records carrying a limit reason. `events_by_reason` also separates those
three counts per reason. Filtering changes output counts, not analysis events.
`unaccounted` lists limits without typed local provenance. An operation failure
is an error on stderr, with no successful resource document.
