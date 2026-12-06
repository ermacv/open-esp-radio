# Resources and limits

Bound an operation's work and the tool's heap, and read their failures.

[Choose a task](../../README.md#choose-a-task) · [All command references](../../README.md#reference-navigation).

## Cooperative control and failure diagnostics

Every operation runs in its caller's process and charges the one
`oer_tools_analysis_riscv_model::Work` the caller supplies, made by
`Work::new(max_work_units)`: it counts work units against their limit on
every checkpoint and keeps the run position a failure reports. A function's
local allowance is taken from it and charges it too; its refusal names the
allowance's limit and scope. It reads no clock: a
caller that gives up after a time ends the process. The CLI exposes
`--max-work-units` (default 1,000,000,000). `--analysis-profile` selects
`blobray-cli` (the default) or `signature-corpus` (1,000,000,000 work
units). Defaults come from `AnalysisProfile::limits` in
`oer-tools-analysis-riscv-model`; each explicit limit flag overrides that profile.
JSON records the selected profile and effective values in `analysis_resources`. Reaching the work limit fails the operation with
`resource-limited` (exit 4); no automatic limit increase or reduced scope occurs.

Work policy 1 charges one unit per visited structural record and one per block of
up to 4096 bytes for each read, hash, copy or delimiter scan. Repeated processing
is charged again. Constant-time borrowed-range access performs a zero-cost
checkpoint. Charges are admission costs before work, not CPU instruction counts.
Repeated execution with the same inputs and policy has the same work cost. ELF
string scans, explicit table loops and hashing have cooperative checkpoints.
Opaque third-party calls, allocator operations and filesystem calls are not
interruptible inside the call.

The run position records the phase and the physical input/member/table/entry
ordinals and artifact digest reached. The phases include starting,
read-captured, members, elf, analyze-function and analyze-values. The position
is the last observation, not a claim about the exact failing instruction.

## The heap's limit

Blobray, `oer-tools-vendor`, `registers`, `fw` and the image linker lower
their own soft `RLIMIT_DATA` to 4 GiB first in `main`
(`oer_tools_os_process::heap`); no option changes it. At the limit an
allocation fails: Rust prints `memory allocation of N bytes failed` and the
process aborts, with no document written. A program the tool starts (a
build, a linker) runs without the limit: the stub that starts it lifts its
soft limit to the hard one first.

## Reading inputs

`MemberCursor` reads archive headers and names through positional `ByteSource`
reads; it does not retain all member descriptors. GNU/BSD/COFF names and the
finite AIX member index are read on demand. ELF inspection reads one
contiguous object buffer for borrowed object-crate views.
Sections, symbols, relocations and diagnostics are emitted to synchronous
sinks; a sink failure aborts the operation and cannot become malformed-ELF
coverage.

Error prose is limited to
1024 UTF-8 bytes plus a truncation marker.
