# oer-tools-vendor-provenance

Vendor function provenance. A recovered fact names the vendor function it
came from in a `SOURCE(<chip>):` block, and the citation is registered with
that function's fingerprint in `soc/<vendor>/<soc>/vendor/facts/provenance.toml`
(see the [vendor evidence rules](../../../docs/source-policy.md#recovered-tables-and-coefficients)).

The fingerprint is the one of
[`oer-analysis-function-identity`](../../../analysis/function-identity/README.md),
which [`oer-analysis-lineage`](../../../analysis/lineage/README.md) uses too.

The other modules are the provenance check itself; `cargo vendor-check check
provenance`, `cargo vendor-check provenance` and `cargo vendor-check diff`
([the vendor command line](../cli/README.md)) only parse arguments and call
them:

- `citation`: the one recogniser and parser of the `SOURCE` grammar
  (`marker`, `is_marker_line`, `blocks_in`, chip attribution);
- `registry`: the chip's registry (`soc/<vendor>/<soc>/vendor/facts/provenance.toml`),
  the survey of every citation — production `SOURCE` blocks, the register
  model's descriptions (read through `oer_build_registers_model::descriptions`)
  and vendor documents — and `check`, `violations`,
  `registered` and `update`;
- `registry/names`: the files that a text names. A cited function that several pinned
  artifacts define is the one of the file its own text names: by the artifact's id, by
  its file (`libpp.a`) or by a SHA-256 that a pin of it has or had (the history of
  `artifacts.toml` in the checkout, so the check wants a whole clone). A text that
  names no file is read by the records of evidence that it cites by their ids or that
  stand in its `sources`. `artifact[member]::symbol`, `libpp.a[member]::symbol` and
  `<SHA-256>::symbol` cite one copy outright. A name that all this leaves with two
  copies, or with none, is a violation: there is no list of exceptions. A data object
  is cited as a function is, without the number the compiler gave a static one where
  nothing else of the artifact differs by it;
- `diff`: function-by-function classification of two archive revisions,
  paired by the correspondence of `oer-analysis-function-identity`
  over symbol names, the statics of one name each by its member. A pair is `unchanged`, `references-renamed` (the same
  code, other external target names), `renamed` (the same code under
  another name), `changed` (its name, other code, with the body similarity)
  or `renamed-changed`. A function no pair holds is `removed` or `added`
  where the other revision has no candidate for it, and `ambiguous` or
  `added-ambiguous` with its candidates (`member::name`) where it has: a tie
  is never settled by choice or by place. Then the data objects, each a line with
  `object` before its status: a function's fingerprint holds no constant that it reads
  from a table, so a table that changed is told by itself (`changed`, with its sizes),
  by member and name, and one whose name is gone or was numbered by the compiler by its
  contents. With `--baseline`, each pinned archive or ELF
  is compared with its namesake there; one the baseline lacks prints
  `# <id>: absent from the baseline`, and an artifact or namesake that
  cannot be read fails the run, naming it.

The fingerprint's test pins one function's fingerprint and
`oer-analysis-elf` pins the relocation table: changing either changes
registered fingerprints, which are then regenerated with
`cargo vendor-check provenance --chip <chip> --rebuild` after
`cargo vendor-check check provenance` passed with the previous fingerprints.
