# Espressif's bus monitor (block)

`oer-ip-espressif-bus-monitor-block`: what the block that ESP-IDF calls `ASSIST_DEBUG` tells of two cores: the recorder of
a core's program counter, the two exceptions of its lock-up, kept over a reset, and whether a debugger is at it. The
unit names no chip: it stands on `portable/` alone, and its registers come from its own facts. 97 % of the fields of
the ESP32-S31 lie at their places in the header of another chip of the family.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `BUS_MONITOR`, the words that our code reaches |
| `../facts/unit.toml` | its three divisions, its clocks and its resets |
| `../facts/sources.toml` | what they and the code cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `BusMonitor`, `Counters`, `Debugger` and `Lockup` |

The type has two cores, as the chip that it was read on. A core is an index (`Core`); a chip gives its harts'.

## What a chip adds

- **Its instance**, with a gate and a reset for each core.
- **What its ROM does with the counters** before a program runs.
