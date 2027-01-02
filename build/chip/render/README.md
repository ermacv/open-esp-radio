# oer-build-chip-render

The sources generated from the chip facts (`oer-build-chip-facts`). The
model answers what they are generated from; this crate writes their text.
It depends on the model, never the reverse: the readers of the model alone
(the pins, the boot chain, the chip profile, Blobray) do not build the renders.
Its readers are the recipes of the chip crates and probes, the image pipeline
with its checks and its stack analysis, and the register model.

This crate turns the facts into the sources a person writing them could get
wrong, each a pure function of the facts. Build scripts and the image pipeline
call it for what stays in their build directories, and `cargo registers
generate --print` prints the same for a review. It is a host tool: a product crate's
build script calls it in one line, and no product crate's code depends on
it.

- `StagedLayout`: a chip's staged-boot layout as its facts give it, the one
  place its values and the regions derived from them are computed: the
  bootstrap's Flash text (`flash_xip` after the segment header) here, the
  runtime's PSRAM as the model's `Memory::runtime_psram`. `LAYOUT` is
  rendered from it, and the links read it;
- `script`: a chip's linker scripts, each stage's entry (`runtime.x`,
  `bootstrap.x`) and its module's part (`module.x`: the PSRAM of the part it carries, and
  no ROM symbol), from the facts' regions and the family's link rows (`[link]`
  of `soc/espressif/family/decisions/layers/link.toml`), rendered by the engine
  (`oer-build-link-script`). Every line names the fact and the file it
  comes from; what follows from the rows (a span's bounds, a copy's step,
  each stack's place and checks, the DMA storage off its region's origin) is
  derived here, and the engine checks the entries
  with the part that a link adds;
- `parts`: a link's part of the runtime's script, which the runtime's
  entry includes before its own sections: `link.x` (each hart's
  stack sizes and guards, the sections the first link's analysis found
  strict, each selected from its file, from the family's
  `[[link.inserts]]` rows), and the two lists of the path of an image's role,
  `path-in-sram.x` and `path-in-order.x`, which the script includes among the inputs
  of `.path.text` and `.text`. The image linker writes them before each link;
- `link`: the links of a chip's staged images. `configure_runtime` and
  `configure_bootstrap` are the one line of a build script that links a
  binary: they hand the linker the stage's rendered entry and the
  module's part (no `--defsym`), refuse orphan sections
  (`--orphan-handling=error`), keep the link's relocations
  (`--emit-relocs`) for the stack analysis and print Cargo's directives.
  `runtime_link_arguments` gives the image pipeline the same arguments
  for an image on `oer`, and `first_link_stacks` the
  stacks of an image's first link;

- `tracked_layout`: a chip's `LAYOUT` (`oer-soc-espressif-family-contracts-layout`), from
  its facts and its stack policy's analysis placeholders
  `analysis_stack_bytes` and `analysis_isr_stack_bytes`
  (`soc/<vendor>/<id>/decisions/stack.toml`), which its layout crate's build writes;
- `vectors`, over the model's `Vectors`: the staged runtime's typed Rust vector-table rows and opaque
  entry-address declarations, every used hart's assembly line entries
  (`RUNTIME_ISR_ENTRIES` around the hand-written entry and exit of `vectors.s`),
  every secondary hart's entry instantiation (`SECONDARY_ENTRY`, after the
  `[pma-chain] ranges` program `pma::assembly` renders from the model's `Pma`) and its minted `SecondaryEntry` (the root it tail-calls is the
  image's, `secondary_entry!`), the constructor of an image's vector tables, which gives a
  line its own entry where the image's interrupt table has a row for it and the one entry
  `_runtime_isr_unserved` where it has none, and the interrupt table's
  `LINES`, from the chip's harts and CLIC lines; `Vectors::used_by` narrows
  the entries, the tables and the secondaries to the harts an image runs.
- `refused`: the constants of the registers in which a hart keeps the instructions of the accesses
  that the bus refused (`[refused-access]`), which the chip's platform reads as it ends.
- `stacks`: from the same geometry, the runtime's marker tables and exact vector coverage
  (the image checks' reviews, rendered in memory); handwritten ABI reviews live in
  `soc/espressif/family/contracts/layout/stack-coverage-reviews.toml`. Every name of a hart's
  runtime stacks and of their sizes is the model's `stacks`: this crate, the
  runtime's entry, the chip profile and the image checks take it from there.
- No ROM function: a host test (`oer-tools-test-layers`) scans our S31,
  shared chip and firmware foreign function declarations and requires none
  that our own assembly does not define, as the link provides no ROM
  symbol. The pinned compiler_builtins
  enables its `mem` routines for bare-metal `-none` targets, including
  S31's `riscv32imafc-unknown-none-elf`.
- `sections`: from the family's `[[sections]]`, the runtime's declarations
  of the section bounds and its entry's copies and clears, the bootstrap's
  entry (`entry.s`) and the layout crate's zeroed regions
  (`zeroed-regions.rs`), which those crates' recipes render into their
  build directories; from the link rows, the layout crate's `section!`
  (`sections.rs`, by the same recipe): an arm for
  each input section name an output places, `section!(".name")` or
  `section!(".name", "tail")` where the row takes `.name.*`, so that the
  code writes no name a row does not place.
- `hart_geometry`, `debug_triggers` and `exception_frames`: the PAC's and the platform
  port's checked hart identities, the debug triggers each hart has and the exception entries
  that stand on its interrupt stack at once.
- `lp_fast_source`: the chip's `lp-fast-source` as a typed constant for
  `oer-soc-espressif-esp32s31-bootstrap`, in the platform's named source
  type; the encodings remain the register model's.
