# Espressif's command port to the PSRAM (block)

`oer-ip-espressif-spi1-mem-s-block`: the PSRAM's user transactions on eight lines and both edges, and the clock that the port
runs at. The unit names no chip: it stands on `portable/` alone, and its
registers come from its own facts. Its name is the vendor's, of the header `spi1_mem_s_reg.h`.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SPI1_MEM_S` |
| `../facts/unit.toml` | the clocks and the resets it asks for, its one division and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | the port and its three views: at rest, running, ended |

## What a chip adds

- **Its instance**, a type with a base, and the clocks and the resets by role. On the ESP32-S31 one word gates and
  resets this port and the controller beside it together.
- **The memory behind it**, and on which chip select.
- **How long a transaction may last**: the views refuse and give back what was lent, and the wait is the driver's.

Its tests put the model of `spi1-mem-c`'s port over its words: what the model reads lies alike in both.
