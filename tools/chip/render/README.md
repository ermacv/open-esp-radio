# oer-tools-chip-render

The sources generated from the chip facts (`oer-tools-chip-facts`). The
model answers what they are generated from; this crate writes their text.
It depends on the model, never the reverse: the readers of the model alone
(the image checks, the lab, the pins, Blobray) do not build the renders.
Its readers are the build scripts of the chip crates and probes, the image
pipeline (`oer-tools-image-build`, for the links) and `cargo registers
generate`.

This crate turns the facts into the sources a person writing them could get
wrong, each a pure function of the facts. Build scripts call it for what
stays in their build directory; `cargo registers generate` calls it for the
committed files named below (the linker scripts, the zeroed regions, the
bootstrap's entry and the stack coverage). It is a host tool: a product crate's
build script calls it in one line, and no product crate's code depends on
it.

- `StagedLayout`: a chip's staged-boot layout as its facts give it, the one
  place its values and the regions derived from them are computed: the
  bootstrap's Flash text (`flash_xip` after the segment header) here, the
  runtime's PSRAM as the model's `Memory::runtime_psram`. `LAYOUT` is
  rendered from it, and the links read it;
- `script`: a chip's committed linker scripts, each stage's entry
  (`chips/<chip>/platform/layout/linker/runtime.x`, `bootstrap.x`) and its
  module's part (`modules/<module>/module.x`: the module's PSRAM and the
  ROM functions of its revision, `[[rom.functions]]`, each with its pinned
  `SOURCE:`), from the facts' regions and the family's link rows (`[link]`
  of `chips/family/facts/layers/family.toml`), rendered by the engine
  (`oer-tools-link-script`). Every line names the fact and the file it
  comes from; what follows from the rows (a span's bounds, a copy's step,
  each stack's place and checks, the DMA storage's low address bits from
  the register model) is derived here, and the engine checks the entries
  with the parts an image may add;
- `parts`: an image's two parts of the runtime's link, which the runtime's
  entry includes before its own sections: `image.x` (the hot levels the
  image takes, the same in every link of it) and `link.x` (each hart's
  stack sizes and guards, the sections the first link's analysis found
  strict, each selected from its file), both from the family's
  `[[link.inserts]]` rows. The image linker writes them before each link;
- `link`: the links of a chip's staged images. `configure_runtime` and
  `configure_bootstrap` are the one line of a build script that links a
  binary: they hand the linker the stage's committed entry and the
  module's part (no `--defsym`), refuse orphan sections
  (`--orphan-handling=error`), keep the link's relocations
  (`--emit-relocs`) for the stack analysis and print Cargo's directives.
  `runtime_link_arguments` gives the image pipeline the same arguments
  for an image on the application entry, and `first_link_stacks` the
  stacks of an image's first link;

- `tracked_layout`: a chip's `LAYOUT` (`oer-chips-family-platform-layout`), from
  its facts and its stack policy's analysis placeholders
  `analysis_stack_bytes` and `analysis_isr_stack_bytes`
  (`chips/<id>/facts/stack.toml`), which its layout crate's build writes;
- `vectors`, over the model's `Vectors`: the staged runtime's typed Rust vector-table rows and opaque
  entry-address declarations, every used hart's assembly line entries
  (`RUNTIME_ISR_ENTRIES` around the hand-written entry and exit of `vectors.s`),
  every secondary hart's entry instantiation (`SECONDARY_ENTRY`, after the
  `[hart-entry] pma` program `pma::assembly` renders from the model's `Pma`) and its minted `SecondaryEntry` (the root it tail-calls is the
  image's, `secondary_entry!`), every line's default handler (the linker
  fragment `oer-staged-runtime-vectors.x`, which the runtime's build writes
  and its entry script includes) and the interrupt table's
  `LINES`, from the chip's harts and CLIC lines; `Vectors::used_by` narrows
  the entries, the tables and the secondaries to the harts an image runs
  (`USED_HARTS`).
- `stacks`: from the same geometry, the runtime's marker tables and exact vector coverage
  (`platform/layout/stack-coverage.toml`, written by `cargo registers
  generate`); handwritten ABI reviews live in
  `platform/layout/stack-coverage-reviews.toml`. Every name of a hart's
  runtime stacks and of their sizes is the model's `stacks`: this crate, the
  runtime's entry, the chip profile and the image checks take it from there.
- ROM functions: a host test scans our S31, shared chip and firmware
  foreign function declarations and requires exactly the export set of
  `[[rom.functions]]`, which the module's part declares. Radio ROM and
  vendor libc/compiler-intrinsic script provenance and forbidden ROM
  addresses are refused before rendering. The pinned compiler_builtins
  enables its `mem` routines for bare-metal `-none` targets, including
  S31's `riscv32imafc-unknown-none-elf`.
- `sections`: from the family's `[[sections]]`, the runtime's declarations
  of the section bounds and its entry's copies and clears, the bootstrap's
  entry (`chips/family/platform/bootstrap/src/generated/entry.s`) and the
  layout crate's zeroed regions
  (`chips/family/platform/layout/src/generated/zeroed-regions.rs`); from
  the link rows, the layout crate's `section!`
  (`chips/family/platform/layout/src/generated/sections.rs`): an arm for
  each input section name an output places, `section!(".name")` or
  `section!(".name", "tail")` where the row takes `.name.*`, so that the
  code writes no name a row does not place. A test keeps the three
  committed files equal to the rows'.
- `hart_geometry` and `debug_triggers`: the PAC's and the platform port's
  checked hart identities and the debug triggers each hart has.
- `lp_fast_source`: the chip's `lp-fast-source` as a typed constant for
  `oer-chips-esp32s31-platform-bootstrap`, in the HAL port's named source
  type; the encodings remain the register model's.
- `interrupt_table`: the image's interrupt table template with the chip's
  `[interrupt-layout]`.
