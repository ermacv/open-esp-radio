# Chip facts

`oer-build-chip-facts` resolves the facts of an Espressif chip from TOML
layers into one checked model, [`Facts`](src/lib.rs). It touches no hardware
and no file system (a `Source` reads the files) and builds for the chip
targets; `oer-build-chip-profile` adds the image registry and is what the host
tools load.

## Layers

| Layer | File | Holds |
| --- | --- | --- |
| family | `soc/espressif/family/facts/layers/family.toml` | the CLIC's lines, its control bits and the alignments of its vectors, the MMU's page and the image headers that the staged boot meets, the PMA's registers |
| chip | `soc/<vendor>/<id>/facts/chip.toml` | the bare-metal Rust target of its firmware (`rust-target`), the ISA of its harts and their non-standard extensions (`vendor-extensions`), each with its sources, the chip's properties, address map (internal SRAM, flash window, retained memory) with each region's attributes, the windows beside it (`[windows]`), harts, reset cause |
| ROM | `soc/<vendor>/<id>/facts/rom-<revision>.toml` | the mask ROM of one chip revision: its pinned ELF, what it uses of the internal SRAM (`[rom] sram`), where it keeps the program counter each hart had at its last reset (`[rom] stood`, a word a hart, absent where it keeps none) and how it loads the first image as the first-stage loader (`[rom.boot]`: the flash offset of the first image, its header, how the chip starts an image written through its download mode) |
| part | `soc/<vendor>/<id>/facts/parts/<part>.toml` | the part of the chip, by its ordering code (`[part] name`): what its package holds beside the SoC, its PSRAM (`[[part.devices]]`) |
| module | `soc/<vendor>/<id>/facts/modules/<module>.toml` | the module that carries the part: its flash (`[[module.devices]]`), its antenna's gain (`[module.antenna]`) |
| board | `soc/<vendor>/<id>/facts/boards/<board>.toml` | the board that carries the module, and the devices it fits beside it (`[[board.devices]]`) |

What we decided, and no source could say, lies in files of its own, for the
family and for a chip, each a layer without parents:

| File | Holds |
| --- | --- |
| `soc/espressif/family/decisions/layers/boot.toml` | the boot flow, the bootstrap's entries and the page it probes, the stage-two header |
| `…/family/decisions/layers/interrupts.toml` | the interrupt table's layout and symbols, the bits of a line's control that are its level |
| `…/family/decisions/layers/link.toml` | the sections of both images and their links, the placement contract, the reachability report's observed functions |
| `soc/<vendor>/<id>/decisions/layers/boot.toml` | the source of the fast low-power clock, the read mode of the first image, the span of the flash's tuning, how a secondary hart is started |
| `…/<id>/decisions/layers/memory.toml` | the regions of the task stacks and of the standard sections by default, the chain of memory attributes (`[pma-chain]`) |
| `…/<id>/decisions/stack.toml` | the stack policy, which is no layer (`oer-build-chip-profile`) |

They resolve beside the facts into the same table: a key is a fact or a
decision, and one that both set is refused. A table may have rows of both
(`[interrupts]`, `[staged]`, `[memory]`, `[rom.boot]`).

A device beside the SoC has one form at every layer, an entry of its
layer's `devices`: its `role` (`psram`, `flash`), its unit (`device`, the
directory `ip/<vendor>/<unit>`, absent while it has none), a memory's
`size-mib`, the voltages it runs at where our code sets its supply (`supply-mv`, `least` and
`most`) and its `attach` (`port`, the memory controller's instance as
the chip's register model names it, which that model checks is a command
port, and `chip-select`, 0 or 1). The layer that fixes a device's presence
names it; a role is named by one layer alone, and a port's chip select
holds one device: two devices may share a port at its two selects.
`Facts::devices` is the one reader of the lists.

A chip resolves from its board (at most one per chip until images name
theirs), down through its module, the module's part, the ROM of the part's
chip revision and the chip layer to the family. A part is written when a
module names it.

## Rules

- `extends` names a layer's parents, one path
  or a list, relative to the file; the chip layer extends the family, a ROM layer its chip, a part the ROM of its chip's revision, a
  module its part, a board its module.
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
- `vendor-extensions` names the non-standard extensions that every hart has, as the
  vendor's toolchain does: `x` and lowercase letters or digits.
- `misaligned-access` is what the harts do with a load or a store of a half or a word off its
  alignment: `fast`, or `avoided`, which a chip has that states nothing.

## Derived facts

- `[memory] sram`, the image's SRAM, is the chip's whole `internal-sram`:
  the image calls no ROM function. The bootstrap's SRAM and the boot's
  stage word are functions of this memory and the vendor SDK's second
  stage, computed by
  [`oer-build-chip-boot-chain`](../boot-chain/README.md).
- `[memory] psram` is the part's PSRAM at the start of the chip's
  `psram-window`, which it must fit (a part whose PSRAM does not is
  refused);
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
- `[rom] stood` is words of one `[rom] sram` range that is kept until the
  bootstrap ends. The bootstrap's link has it as a region of its own.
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
naming `isr-stack-guard-bytes` is refused. The chip states its debug
triggers per hart (`debug-triggers`, generated as the platform port's
`DEBUG_TRIGGERS`), which the runtime's guard triggers are checked against at
compile time, the most octets that one watches (`debug-trigger-octets`, the port's
`DEBUG_TRIGGER_OCTETS`), and the exception entries that stand at once on a hart's interrupt stack
(`exception-frames`, the port's `EXCEPTION_FRAMES`), which the runtime exports to the
stack analysis.

## Queries and renders

The model answers what the sources are generated from: `Vectors` (a chip's
CPU lines, vector tables and harts, narrowed by `Vectors::used_by` to the
harts an image runs), the roots and bounds an image declares (`roots`,
`layout_bounds`, `entry_symbols`), the secondary harts' PMA chain (`Pma`:
every entry disabled, then the ascending top-of-range chain),
the stack policy's analysis placeholders
(`stacks::analysis_stack_bytes`, `stacks::analysis_isr_stack_bytes`), the
hart's widths (`Widths`: the ISA's word, which the entries' loops step by
and the stage-two header's words are, and the pointer, from `isa`), the
stage-two header's offsets (`StageTwo::derived`, from the order of
`[staged.stage-two] words`) and the tracked facts
of a chip with the files they resolve from (`tracked::facts`). The text
generated from them is `oer-build-chip-render`'s
([its README](../render/README.md)).

`lp-fast-source` is a typed chip/profile startup policy, rather than a
register code or a property of the board. Its supported value is `xtal`;
`rc-fast` is refused because no RC_FAST power/readiness policy is supported.

`tracked` holds the tracked layer files and each chip's stack policy as the
build compiled them in, for host tests, the generating build scripts and
tools that detect a tree newer than themselves; a test holds the list to the
files in the tree.

No key of the chip facts names the second-stage bootloader or a
partition: they are the vendor SDK's
([`oer-build-chip-boot-chain`](../boot-chain/README.md)), and
the ROM, the first stage, is the one link of the boot chain the chip states.

For an interrupt-bearing chip, `properties.cores` is derived from
`[interrupts] harts`; a supplied count must agree. The hart list is contiguous
from zero and its guards cover it exactly once. `boot-hart` selects primary
initialization. The render `hart_geometry` gives the PAC's checked identities
and const-admitted indices, and the same identities of the platform port; vector generation derives its cardinality from the
same list. Unknown architectural IDs remain errors carrying their full raw word.
