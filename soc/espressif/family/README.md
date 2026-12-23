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
| `contracts/` | What a chip's HAL and the platform agree on: the platform's side of a chip, the staged layout |
| `interrupt-table/` | The bindings of an image's interrupts, with the router that makes their proofs |
| `platform/` | Startup and execution: bootstrap, runtime, the executor |
| `boot/` | Cold-start sequences and runtime adoption |
| `drivers/` | One block each: eFuse, PMU sleep, system timer, USB Serial/JTAG |
| `registers/` | The analog register space: its codes, addresses and routes |
| `radio/` | Radio power and clocks, PHY operations, coexistence, and under each protocol what its chips share: Wi-Fi's receive list and its keeper, the transmit's book, the choice of a rate |
| `entry/` | What the application entry shares across chips |

The words are defined in [repository layout](../../../docs/repository-layout.md#chip-crates).
