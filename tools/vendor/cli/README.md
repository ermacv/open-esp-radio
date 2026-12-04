# oer-tools-vendor-cli

`cargo vendor-check`: the vendor checks on a chip's pinned artifacts. Its
commands are `diff`, `copies`, `lineage`, `provenance`, `check provenance`
and `phy-archive` ([PHY archive audit](PHY_ARCHIVE.md)). The pins come from
[`oer-tools-pins-artifacts`](../../pins/artifacts/README.md).

## Copies

`cargo vendor-check copies --chip <chip>` writes schema 3
`target/verification/<chip>/copies.json`. Its `analysis_resources` lists the
`vendor-copies` resources and input identities of each MMIO comparison or
gap inventory; repeated ROM comparisons stay separate. The defaults are
8192 MiB, 1,000,000,000,000 work units and 1200 seconds, and
`--working-memory-mib`, `--max-work-units` and `--timeout-secs` override
them. The typed counts come from each `mmio_diff` result. A comparison that
exhausts its budget fails the run, and no report is written.

A function's ROM copy is found in a comparison by its symbol name, the way
`mmio-diff` reports each function by its place. Where a side holds several
copies of the name, or the comparison pairs the copy with a function of
another name or leaves it ambiguous, the verdict is `several-copies`, and
the accesses shown are those of every comparison of a copy of the name.
