# Espressif's controller by which the cache reaches the flash (block)

`oer-ip-espressif-spi-mem-c-block`: the way of the cache to the flash, its input timing, its interface that closes, and the
flash MMU. The unit names no chip: it stands on `portable/` alone, and its
registers come from its own facts. Its name is the vendor's, of the header `spi_mem_c_reg.h`.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SPI_MEM_C` |
| `../facts/unit.toml` | the clocks and the resets it asks for, its divisions and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `FlashController`, the guard `Closed` of its interface, and `Drained`, what only a controller at rest takes |

## What a chip adds

- **Its instance**, a type with a base, and the clocks and the resets by role. On the ESP32-S31 one word gates and
  resets this controller and the command port beside it together, so who resets one resets both.
- **The window of the MMU**: its first address and the bytes that an entry maps.
- **The memory behind it**: the reads by which the cache reaches it are the memory's own unit's.
