# Espressif's caches (block)

`oer-ip-espressif-cache-block`: the L1 caches of two cores, an instruction cache each and one data cache, with the
engines they share and their access counters. The unit names no chip: it stands on `portable/` alone, and its registers
come from its own facts. Its name is the vendor's, of the header `cache_reg.h`; of the 664 fields of the ESP32-S31 the
header of the ESP32-P4 has 406 where they are here, and that of the ESP32-H4 has 262, all of its own.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `CACHE` |
| `../facts/unit.toml` | the clocks and the resets it asks for, its divisions and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `L1Cache`: the arbitration and the autoload, a core's fetch suspended, the sync engine's works |
| `src/counters.rs` | `CacheCounters`: the access counters, and what each of them counts |
| `../model` | the host model: the engines' flags, a freeze, and the sync engine's commands to their end |

The device knows no memory window. A work that drops lines of the data cache takes the memory itself (`Discarded`), or
writes back what is dirty before it drops (`WriteBackAndDrop`), and so loses nothing whatever lies there.

## What a chip adds

- **Its instance**, a type with a base, its clocks and its resets.
- **What lies behind the caches** and where, and the order of a start (on the ESP32-S31 `drivers/cache`).
