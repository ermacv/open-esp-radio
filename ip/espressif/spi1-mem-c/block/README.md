# Espressif's command port to the flash (block)

`oer-ip-espressif-spi1-mem-c-block`: the flash's user transactions, the clock that the port runs at and its half of the input
timing. The unit names no chip: it stands on `portable/` alone, and its
registers come from its own facts. Its name is the vendor's, of the header `spi1_mem_c_reg.h`.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SPI1_MEM_C` |
| `../facts/unit.toml` | the clocks and the resets it asks for, its one division and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | the port and its three views: at rest, running, ended |
| `../model` | the port's host model, for the journal of a test: `spi1-mem-s`'s words that it reads lie alike, so it stands for both |

## What a chip adds

- **Its instance**, a type with a base, and the clocks and the resets by role. On the ESP32-S31 one word gates and
  resets this port and the controller beside it together.
- **The flash behind it**, and on which chip select.
- **How long a transaction may last**: the views refuse and give back what was lent, and the wait is the driver's.
