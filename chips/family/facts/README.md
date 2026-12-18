# Chip facts

`oer-chips-family-facts` resolves the facts of an Espressif chip from TOML
layers into one checked model, [`Facts`](src/lib.rs). It touches no hardware
and no file system (a `Source` reads the files) and builds for the chip
targets; `oer-tools-chip-profile` adds the image registry and is what the host
tools load.

## Layers

| Layer | File | Holds |
| --- | --- | --- |
| family | `chips/family/facts/layers/family.toml` | the boot flow, the CLIC's lines and levels, the interrupt-table layout and symbols, the placement contract, the staged boot's host contract (MMU page, image headers, probe page), the reachability report's observed functions |
| chip | `chips/<id>/facts/chip.toml` | the bare-metal Rust target of its firmware (`rust-target`), the ISA of its harts and their non-standard extensions (`vendor-extensions`), each with its sources, the chip's properties, flash map, address map (internal SRAM, flash window, retained memory) with each region's attributes, what the boot chain keeps and requires (`[boot-chain]`), harts, core start, reset cause, the application entry's interrupt layout (`[interrupt-layout]`: each context's level, each entry's line and hart) |
| ROM | `chips/<id>/facts/rom-<revision>.toml` | the mask ROM of one chip revision: its pinned ELF, symbol script, sourced entry points (`[[rom.functions]]`), function summaries, forbidden code and what it uses of the internal SRAM (`[rom] sram`) |
| module | `chips/<id>/facts/modules/<module>.toml` | the module that carries the chip: its flash and PSRAM |
| board | `chips/<id>/facts/boards/<board>.toml` | the board that carries the module |

A chip resolves from its board (at most one per chip until images name
theirs), down through its module, the ROM of the module's chip revision and
the chip layer to the family.

## Rules

- Every layer file has `schema = 2`. `extends` names its parents, one path
  or a list, relative to the file; the chip layer extends the family, a ROM layer its chip, a module the ROM of its chip's revision, a
  board its module.
- Parents share no key, and no layer is reached twice or in a cycle.
- A layer adds keys to its parents. A key a parent already sets is an
  override, and the layer names each one with its source:
  `[override] "dotted.key" = "SOURCE: ..."`. An override of a key no parent
  sets is refused.
- Tables merge key by key; any other value, an array included, is one fact.
- A required key missing after resolution and a key the model does not know
  are refused by name.

## Checked facts

- `isa` is in the standard's naming: `rv32`, the base `i` and single-letter
  extensions, then multi-letter extensions after `_`. The Rust target is a
  bare-metal RV32 target whose single-letter extensions `isa` holds: the
  firmware may build for less than the harts run.
- `vendor-extensions` names the harts' non-standard extensions as the
  vendor's toolchain does: `x` and lowercase letters or digits.

## Derived facts

- `[flash] application-encoding.size-mib` is the module's flash size.
- `[memory] sram`, the image's SRAM, is the chip's whole `internal-sram`:
  the image calls no ROM function. `bootstrap-sram`, the bootstrap's, is the
  internal SRAM below the boot chain's reserve, `[boot-chain]
  application-sram-end` (the whole internal SRAM on a chip without a boot
  chain).
- `[memory] psram` is the module's PSRAM at the chip's `psram-origin`;
  `runtime-psram` is the PSRAM after the family's
  `[staged] bootstrap-psram-bytes`.
- A family `[placement]` rule with `per-hart = true` stands once for each
  hart of the chip's `[interrupts] harts`, `{hart}` replaced by its number;
  `bytes-per-hart` gives a rule `bytes` of that many per hart.
- A rule with `per-line = true` numbers `{n}` by every vector-entry line, 1
  to `[interrupts] lines` less one.
- `rust-target` lies within `isa` (above); `[core-start]` is named by exactly
  the chips with more than one core; SRAM lies below PSRAM, and the boot
  chain's loader and retained tail in the bootstrap's SRAM and the retained
  memory.
- `[memory.attributes]` names exactly the regions the chip maps (`sram`,
  `flash-xip`, and `psram` and `retained` where mapped), each its `access`
  (`rx` or `rwx`) and its `kind`: `dma` (in the radio's DMA window),
  `retained` (no reset entry initializes it) or `cached`; `runtime-psram` has
  the PSRAM's. A list a chip has nothing in is stated empty. The host
  checks classify memory by these, never by a region's name.
- The ROM's `[rom] sram` ranges lie in the internal SRAM in address order,
  each `kept` during `download` mode only, until the `boot` chain hands over,
  or until stage two starts (`bootstrap`); a `bootstrap` range (the ROM's
  `.data` and `.bss`) inside the bootstrap's SRAM is refused. `[rom] revision` is one
  of the chip's `revisions`.

`Region::new` admits only ranges whose exclusive end fits `u32`; deserialization
uses the same check. The origin, length and cached end are private, so all range
queries use a checked range. Invalid ranges return `RegionOverflow` with both
input values. Stack capacity and vector generation return the existing `Error`
for missing guards, invalid alignment or arithmetic overflow. IRQ allocation
returns both storage and the physical guard size for the bytes a stack must
hold (its bound with the stack policy's or the image's margin, or the size
the image declares); the guard is the stack policy's, written into the
image's profile, and zero where the image declines it (no guard bytes and no
rounding to it). No maximum applies. A chip states no guard: a chip file
naming `irq-stack-guard-bytes` is refused. The chip states its debug
triggers per hart (`debug-triggers`, generated as the platform port's
`DEBUG_TRIGGERS`), which the runtime's guard triggers are checked against at
compile time.

## Generated

`lp-fast-source` is a typed chip/profile startup policy, rather than a
register code or a property of the board. Its supported value is `xtal`;
`rc-fast` is refused because no RC_FAST power/readiness policy is supported.
`generate::lp_fast_source` requires this key and renders a typed constant for
`oer-chips-esp32s31-platform-bootstrap`, using the HAL port's named source type. Encodings remain solely in the register model.

`generate` turns the facts into the sources a person writing them could get
wrong, each a pure function of the facts; build scripts call it, and nothing
it writes is in git:

- `tracked_layout`: a chip's `LAYOUT` (`oer-chips-family-platform-layout`), from
  its facts and its stack policy's analysis placeholders
  `analysis_task_stack_bytes` and `analysis_irq_stack_bytes`
  (`chips/<id>/facts/stack.toml`), which its layout crate's build writes
  and every `--defsym` of the linker scripts comes from;
- `Vectors`: the staged runtime's typed Rust vector-table rows and opaque
  entry-address declarations, every used hart's assembly line entries
  (`RUNTIME_IRQ_ENTRIES` around the hand-written entry and exit of `vectors.s`),
  every secondary hart's entry instantiation (`SECONDARY_ENTRY`, after the
  `[hart-entry] pma` program `Pma` renders over the family's `[pma]` CSRs:
  every entry disabled, then the ascending top-of-range chain, each write read
  back) and its minted `SecondaryEntry` (the root it tail-calls is the
  image's, `secondary_entry!`), the used-hart word `__runtime_used_harts` of the
  stack fragment, every line's default handler (the linker
  fragment `oer-staged-runtime-vectors.x`) and the interrupt table's
  `LINES`, from the chip's harts and CLIC lines; `Vectors::used_by` narrows
  the entries, the tables and the secondaries to the harts an image runs
  (`USED_HARTS`). The same geometry generates
  `oer-staged-runtime-stacks.x`, runtime marker tables and exact vector coverage
  (`platform/layout/stack-coverage.toml`, written by `cargo registers
  generate`); handwritten ABI reviews live in
  `platform/layout/stack-coverage-reviews.toml`. Every name of a hart's
  runtime stacks and of their sizes is `stacks`'s: the generator, the
  runtime's entry, the chip profile and the image checks take it from there.
- `rom_script`: the ROM linker assignments from `[[rom.functions]]`, each
  with a `name`, `address` and pinned `SOURCE:` citation in `source`. The
  S31 layout build writes `[rom] linker-script` under its `OUT_DIR` and
  stages the register-model-generated DMA window beside it for the shared
  linker binding. A host test scans our S31, shared chip and firmware
  foreign function declarations and requires exactly the same export set;
  the provenance test restricts S31 exports to the pinned nonradio script.
  Radio ROM and vendor libc/compiler-intrinsic script provenance and
  forbidden ROM addresses are refused before generation. The pinned
  compiler_builtins enables its `mem` routines for bare-metal `-none`
  targets, including S31's `riscv32imafc-unknown-none-elf`.

`tracked` holds the tracked layer files and each chip's stack policy as the
build compiled them in, for host tests, the generating build scripts and
tools that detect a tree newer than themselves; a test holds the list to the
files in the tree.

A chip's `[boot-chain] mapped-segments`, when specified, is the nonzero
number of mapped ESP application image records its pinned loader requires.
It counts encoded records in the flash window, not ELF sections or MMU pages.
The staged builder checks it after encoding, alongside the independent SRAM
code/constant placement audit. Its SOURCE identifies the bundled loader
revision; the shared D/I S31 loader does not require executable flash code.

For an interrupt-bearing chip, `properties.cores` is derived from
`[interrupts] harts`; a supplied count must agree. The hart list is contiguous
from zero and its guards cover it exactly once. `boot-hart` selects primary
initialization. `generate::hart_geometry` renders the PAC's checked identities
and const-admitted indices, and the same identities of the platform port; vector generation derives its cardinality from the
same list. Unknown architectural IDs remain errors carrying their full raw word.
