# Linker script engine

`oer-build-link-script` holds a linker script as typed rows and renders
its text. It names no chip, family or vendor: the renders of
`build/chip/render` give it their rows from the facts.

| Row | What it holds |
| --- | --- |
| `Region` | Bounds, access (`R`, `RW`, `RX`, `RWX`) and the properties its facts give it (`dma`, `cached`, …) |
| `Output` | An output section: its region, place, contents, its owners' alignments, its statements and its consumer's `Requirement` |
| `Requirement` | The access and the properties a section's region must have and must not have |
| `Symbol`, `Assert`, `Directive` | A symbol's definition, a linker assertion, `OUTPUT_ARCH`, `ENTRY`, `EXTERN`, `INCLUDE` |

Every row carries its `Source`, the fact and the file; the text names it
in a comment before the row.

## Checks

`render` checks one script: sources that cannot end a comment, nonempty
regions, every name defined once, every input pattern placed once, and
each section's place and load allowed by its order. `check` checks a
link's scripts together: names across them, every region and section a
row names defined, every section's region meeting its requirement (the
refusal names both facts), and every inserted block inside a copied range
of its anchor's script. Compatibility is derived from the region's
attributes; no pair of a section and a region is listed.

## Addresses

The engine writes each address from the section's place and contents:

- `Origin` and `At` are the address itself, with no alignment;
- a section that follows takes `ALIGN(end, MAX(its alignments, ALIGNOF(it)))`,
  where `end` is the end of the latest section the script put in its
  region, or the load end of the latest one loaded into it, or the
  region's origin;
- a copied range's first member (`Copied`) loads at
  `ALIGN(load end of its load region, step)`; a zeroed range opens with a
  `Zeroed` section; a later member of either (`Continues`) takes the
  location counter, and the linker keeps the range's load offset;
- a section loaded in place or zeroed after a range's member of its region
  names its own address as its load address, so the linker does not carry
  the range's offset into it.

A block the linker inserts into another script (`INSERT AFTER`/`BEFORE`)
holds later members only, between an opening and a closing member of the
other script's order.

An entry script (`Kind::Entry`) ends with the fixed part (`fixed`): the
dropped `.debug_aranges`, the toolchain's metadata (`INFO`), the DWARF
sections and the symbol tables, so that `--orphan-handling=error` refuses
every other unplaced input section.
