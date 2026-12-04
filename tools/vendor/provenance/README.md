# oer-tools-vendor-provenance

Vendor function provenance. A recovered fact names the vendor function it
came from in a `SOURCE(<chip>):` block, and the citation is registered with
that function's fingerprint in `chips/<chip>/vendor/facts/provenance.toml`
(see the [vendor evidence rules](../../../docs/source-policy.md#recovered-tables-and-coefficients)).

The fingerprint is the one of
[`oer-tools-analysis-function-identity`](../../analysis/function-identity/README.md),
which [`oer-tools-vendor-lineage`](../lineage/README.md) uses too.

The other modules are the provenance check itself; `cargo vendor-check check
provenance`, `cargo vendor-check provenance` and `cargo vendor-check diff`
([the vendor command line](../cli/README.md)) only parse arguments and call
them:

- `citation`: the one recogniser and parser of the `SOURCE` grammar
  (`marker`, `is_marker_line`, `blocks_in`, chip attribution);
- `registry`: the chip's registry (`chips/<chip>/vendor/facts/provenance.toml`),
  the survey of every citation — production `SOURCE` blocks, the register
  model's descriptions (read through `oer_tools_registers_model::descriptions`),
  ROM summaries and vendor documents — and `check`, `violations`,
  `registered` and `update`;
- `diff`: function-by-function classification of two archive revisions,
  paired by the correspondence of `oer-tools-analysis-function-identity`
  over symbol names, the statics of one name each by its member. A pair is `unchanged`, `references-renamed` (the same
  code, other external target names), `renamed` (the same code under
  another name), `changed` (its name, other code, with the body similarity)
  or `renamed-changed`. A function no pair holds is `removed` or `added`
  where the other revision has no candidate for it, and `ambiguous` or
  `added-ambiguous` with its candidates (`member::name`) where it has: a tie
  is never settled by choice or by place. With `--baseline`, each pinned archive or ELF
  is compared with its namesake there; one the baseline lacks prints
  `# <id>: absent from the baseline`, and an artifact or namesake that
  cannot be read fails the run, naming it.

The fingerprint's test pins one function's fingerprint and
`oer-tools-analysis-elf` pins the relocation table: changing either changes
registered fingerprints, which are then regenerated with
`cargo vendor-check provenance --chip <chip> --rebuild` after
`cargo vendor-check check provenance` passed with the previous fingerprints.
