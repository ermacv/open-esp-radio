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
three committed files named below. It is a host tool: a product crate's
build script calls it in one line, and no product crate's code depends on
it.

- `StagedLayout`: a chip's staged-boot layout as its facts give it, the one
  place its values and the regions derived from them are computed: the
  bootstrap's Flash text (`flash_xip` after the segment header) here, the
  runtime's PSRAM as the model's `Memory::runtime_psram`. `LAYOUT` is
  rendered from it, and the links read it;
- `link`: the links of a chip's staged images. `configure_runtime` and
  `configure_bootstrap` are the one line of a build script that links a
  binary: they write the chip's own scripts (its ROM symbols, its stacks'
  sections, its DMA window) into the build's `OUT_DIR`, define every layout
  value as a `--defsym` symbol for the shared scripts under
  `chips/family/platform/layout/linker`, keep the link's relocations
  (`--emit-relocs`) for the stack analysis and print Cargo's directives.
  `runtime_link_arguments` gives the image pipeline the same arguments
  for an image on the application entry;

- `tracked_layout`: a chip's `LAYOUT` (`oer-chips-family-platform-layout`), from
  its facts and its stack policy's analysis placeholders
  `analysis_stack_bytes` and `analysis_isr_stack_bytes`
  (`chips/<id>/facts/stack.toml`), which its layout crate's build writes
  and every `--defsym` of the linker scripts comes from;
- `vectors`, over the model's `Vectors`: the staged runtime's typed Rust vector-table rows and opaque
  entry-address declarations, every used hart's assembly line entries
  (`RUNTIME_ISR_ENTRIES` around the hand-written entry and exit of `vectors.s`),
  every secondary hart's entry instantiation (`SECONDARY_ENTRY`, after the
  `[hart-entry] pma` program `pma::assembly` renders from the model's `Pma`) and its minted `SecondaryEntry` (the root it tail-calls is the
  image's, `secondary_entry!`), the used-hart word `__runtime_used_harts` of the
  stack fragment, every line's default handler (the linker
  fragment `oer-staged-runtime-vectors.x`) and the interrupt table's
  `LINES`, from the chip's harts and CLIC lines; `Vectors::used_by` narrows
  the entries, the tables and the secondaries to the harts an image runs
  (`USED_HARTS`).
- `stacks`: from the same geometry, `oer-staged-runtime-stacks.x`, runtime marker tables and exact vector coverage
  (`platform/layout/stack-coverage.toml`, written by `cargo registers
  generate`); handwritten ABI reviews live in
  `platform/layout/stack-coverage-reviews.toml`. Every name of a hart's
  runtime stacks and of their sizes is the model's `stacks`: this crate, the
  runtime's entry, the chip profile and the image checks take it from there.
- `rom_script`: the ROM linker assignments from `[[rom.functions]]`, each
  with a `name`, `address` and pinned `SOURCE:` citation in `source`. The
  link writes `[rom] linker-script` into the directory it searches and
  stages the register-model-generated DMA window beside it. A host test scans our S31, shared chip and firmware
  foreign function declarations and requires exactly the same export set;
  the provenance test restricts S31 exports to the pinned nonradio script.
  Radio ROM and vendor libc/compiler-intrinsic script provenance and
  forbidden ROM addresses are refused before generation. The pinned
  compiler_builtins enables its `mem` routines for bare-metal `-none`
  targets, including S31's `riscv32imafc-unknown-none-elf`.
- `sections`: from the family's `[[sections]]`, the runtime's declarations
  of the section bounds and its entry's copies and clears, the bootstrap's
  entry (`chips/family/platform/bootstrap/src/generated/entry.s`) and the
  layout crate's zeroed regions
  (`chips/family/platform/layout/src/generated/zeroed-regions.rs`). A test
  keeps the two committed files equal to the table's.
- `hart_geometry` and `debug_triggers`: the PAC's and the platform port's
  checked hart identities and the debug triggers each hart has.
- `lp_fast_source`: the chip's `lp-fast-source` as a typed constant for
  `oer-chips-esp32s31-platform-bootstrap`, in the HAL port's named source
  type; the encodings remain the register model's.
- `interrupt_table`: the image's interrupt table template with the chip's
  `[interrupt-layout]`.
