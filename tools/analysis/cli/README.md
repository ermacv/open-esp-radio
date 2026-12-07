# Blobray CLI: in-process operations over captured executables

`oer-tools-analysis-cli` is Blobray's command line, its grammar, run and
rendering in `oer_tools_analysis_cli::door`, and the JSON wire types in
`oer_tools_analysis_cli::wire`. The grammar is generic over what one
`--input` names (`door::Binding`). The package is a library: the general
command, `blobray` ([`oer-tools-analysis-blobray`](../blobray/README.md)),
reads `ROLE=PATH` alone and knows no project. `cargo blobray` runs the repository's
command, [`oer-tools-vendor-blobray`](../../vendor/blobray/README.md), which
gives the same grammar a pinned input. Every operation runs
in the calling process over executables given as bytes and identified by
content: inventory, whole-library analysis and register accesses, exact data
export and final-image target audits. Nothing is imported, stored or
published.

The CLI owns arguments, file reads, JSON envelopes and human rendering.
Whole-library field, call-argument and reference queries, inventory symbol
and string queries, and register-access filtering/grouping belong to
[`blobray-application`](../blobray-application/README.md). Their result types
are serialized directly inside the CLI envelopes. Raw ELF classification
belongs to [`oer-tools-analysis-elf::classify`](../elf/src/classify.rs); listing
rendering stays here.

The [architecture](../blobray-docs/design/architecture.md) owns module authority;
[contracts](../blobray-docs/design/contracts.md) owns identities, assessment and
resource rules; [workflows](../blobray-docs/design/workflows.md) lists the supported
scenarios. This page indexes the current references.

An operation's success is separate from its research coverage: a returned
result can describe partial research. See [result assessment](../blobray-docs/design/contracts.md#result-assessment).
Unsupported ISA semantics remain explicit gaps. There is no general
equivalence proof, TUI or allocation-free core.

## Reference navigation

Choose a question in the [task map](../../README.md#choose-a-task), then use the
relevant reference. CLI syntax is also available through `cargo blobray --help`
and each command's `--help`.

`blobray __command-tree` prints every visible command with its long flags as
JSON, tracked in [`command-tree.json`](command-tree.json) so documentation
checks need not build Blobray. `cargo test -p oer-tools-analysis-cli` fails when the
tracked tree differs from the command line
(`the_tracked_tree_is_the_command_line_s`); rewrite the file with
`cargo run -q -p oer-tools-analysis-blobray -- __command-tree > tools/analysis/cli/command-tree.json`.

| Reference | Use it to |
| --- | --- |
| [Inventory](reference/inventory/README.md) | Inventory captured executables and list their symbols and strings. |
| [Function and library analysis](reference/analysis/README.md) | Analyze captured code and inspect coverage, symbolic values and explicit gaps; audit final images. |
| [Registers and captured data](reference/registers-data/README.md) | Report library register accesses and export exact captured data. |
| [Resources and limits](reference/resources/README.md) | Bound an operation's work and the tool's heap, and read their failures. |
| [Interfaces, identities and formats](reference/interfaces-formats/README.md) | Reference application owners, content identities and native formats. |
