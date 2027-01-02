# Espressif's voltage monitor (block)

`oer-ip-espressif-pvt-block`: monitors that count the delay cells a clock's edge passes, fewer on a slow die or at a low
voltage; a loop that moves the codes of the regulators by that count; a charge pump with a limit of its own. The unit
names no chip: it stands on `portable/` alone, and its registers come from its own facts. 98 % of the fields of the
ESP32-S31 lie at their places in the header of another chip of the family.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `PVT`, the words that our code reaches |
| `../facts/unit.toml` | its one division, its clocks and its resets |
| `../facts/sources.toml` | what they and the code cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `VoltageMonitor`, one register sequence an atom, and `LoopDistance` |

The limits, the channels, the filters and the steps are the vendor's for the ESP32-S31, constants of the block with their
`SOURCE:`. A second chip that has others makes them the chip's to give.

## What a chip adds

- **Its instance**, with a clock and a reset for each group of monitors beside the block's own.
- **Whom the loop moves**: which regulators follow its codes, and when, is a select of the chip's power unit.
- **The order**: the start, the stop and the settles between are the driver's.
