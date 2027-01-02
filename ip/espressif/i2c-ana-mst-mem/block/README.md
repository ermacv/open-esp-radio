# The command memory of Espressif's analog I2C master (block)

`oer-ip-espressif-i2c-ana-mst-mem-block`: the memory beside the master
([i2c-ana-mst](../../i2c-ana-mst/block/README.md)) whose commands the hardware sends to the analog blocks by itself. The unit names no
chip: it stands on `portable/` alone, and its registers come from its own facts. No header says what its words are: its place is
the header's, and the layout of a word and the number of slots are the vendor's library's.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `I2C_ANA_MST_MEM` |
| `../facts/unit.toml` | its one division |
| `../facts/sources.toml` | what they and the code cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `load` and `store`, over `Command` |

## What a chip adds

- **Its instance.** What clocks it no source says.
- **The commands**, which are of its analog blocks and their routes, and when the hardware sends them.
