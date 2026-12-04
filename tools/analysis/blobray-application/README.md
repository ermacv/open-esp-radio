# Blobray application

`oer-tools-analysis-blobray-application` owns the operations Blobray performs over executables
its caller gives as bytes, inside the caller's process. Its internal
dependencies are [domain](../blobray-domain/README.md),
[artifacts](../blobray-artifacts/README.md), [analysis](../blobray-analysis/README.md)
and [ELF classification](../elf/src/classify.rs). It does not depend on a
concrete ISA decoder: it is injected.

Every operation takes `in_process::Executable` values, a `WorkingMemory` and a
`RunControl`, and returns or streams its result; nothing is retained after it
returns. A request names executables by content, and `in_process::find` fails
with `invalid-request` when it names content that was not given.
`in_process::Limits` is the work-unit, deadline and run-position control the
CLI uses. See
[cooperative control](../cli/reference/resources/README.md#cooperative-control-and-failure-diagnostics)
for policy and working-memory boundaries.

## Captured executables

`captured` enumerates an executable's container members in order and inspects
each object once: `inventory` returns the `ArtifactInventory`, and the other
operations visit members through the same cursor. A thin archive member and a
malformed member payload are members with a diagnostic; broken framing ends
enumeration and marks the membership incomplete. See
[inventory](../cli/reference/inventory/README.md#inventory).

## Library analysis and register accesses

`library::analyze_library` selects every function symbol of an executable
section in every object, prepares each object once, and runs the analysis
engine with an injected `FunctionSemantics` for each function. Missing extents
and unsupported functions become blocked outcomes; code no function covers
becomes a gap; resource and integrity failures fail the call.
`library::register_accesses` filters the analyzed memory accesses by optional
ranges and streams `RegisterAccess` records with a summary. `Assumptions.call_results`
selects named calls whose result words join the same read-use flow; their records
include the transfer, callee, argument values and per-word `ReadUses`. Observed access
widths and masks are never promoted to hardware declarations; source
publication remains with the independent register tool. See
[function analysis](../cli/reference/analysis/README.md#function-analysis-contract).

`library::field_accesses`, `library::call_arguments` and `library::callers`
take the same inputs, assumptions, injected decoder, memory and control,
plus query parameters and an emission callback. They return summaries;
`library::queries` counts analyzed, partial and blocked functions and gaps
once for all three operations. Selected function payloads and blocked outcomes
are streamed through `FunctionResult`; `CallerResult` also emits candidate
pointer storage. The `field`, `call_arguments` and `references` modules own
the projections and their result types. None of them depends on CLI wire types.

`access_groups` owns `AccessFilter`, `GroupBy` and typed register-access groups.
Filters and groups do not change the whole-analysis summary. CLI owns their
human rendering and the JSON document envelopes; `register_accesses` and its
summary contract are unchanged.

## Inventory queries

`symbols` owns symbol rows, read-only string rows, string sections and the
local-label strings referenced by function records. `image_symbols` returns
sized function entries for listing renderers. These queries use the captured
inventory and data exporter with the caller's memory and control; raw ELF
symbol, section, flag and header classification comes from
`oer_tools_analysis_elf::{SymbolKind, SectionKind}` and `classify`. Both captured
queries and parsed ELF views use the same type and flag classifications;
`classify::is_riscv32_little_endian` owns their shared machine/header profile.

## Data export

`data::export` resolves one exact object and borrows every selected range from
one prepared object; it returns the bytes with per-span provenance and
relocation counts and never applies a relocation. See
[captured data](../cli/reference/registers-data/README.md#captured-data-tables-and-coefficients).
