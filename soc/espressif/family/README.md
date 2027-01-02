# The Espressif family

What every chip of the family shares. The code here names no chip and depends
on no chip crate: it works over a contract the chip's HAL implements or over
values. Where a build needs one chip's geometry, that chip's HAL says which by
a feature of `contracts/platform`, whose recipe renders it and gives the id to
the recipes of the family. A directory exists here only for code proved
neutral, so a chip may hold a directory the family lacks.

| Directory | Holds |
| --- | --- |
| `facts/` | The layered chip facts and their family and Rust-target layers |
| `decisions/` | What we chose for every chip of the family, by the same layers: the rows of its links |
| `contracts/` | What a chip's HAL and the platform agree on: the platform's side of a chip, the staged layout |
| `interrupt-table/` | The bindings of an image's interrupts, with the router that makes their proofs |
| `platform/` | Startup and execution: bootstrap, runtime, the executor |
| `boot/` | Cold-start sequences and runtime adoption |
| `memory-map/`, `stage-two/`, `starts/` | Values alone: the staged boot's address map, the header of the second stage's image, and the words by which one start tells the next |
| `drivers/` | The PMU's sleep and the USB Serial/JTAG |
| `radio/` | Coexistence, and what the chips share of a protocol: Wi-Fi's choice of a rate |

The words are defined in [repository layout](../../../docs/repository-layout.md#chip-crates).
