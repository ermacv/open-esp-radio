# Espressif's analog I2C master (block)

`oer-ip-espressif-i2c-ana-mst-block`: the way of the CPU to the byte registers of the analog blocks, two hosts that each
publish one command at a time. The unit names no chip: it stands on `portable/` alone, and its registers come from its
own facts. Its name is the vendor's, of the header `i2c_ana_mst_reg.h`; of the 33 fields of the ESP32-S31 the header of the
ESP32-H4 has all where they are here, those of the C5, C6, C61 and H21 27, that of the H2 26.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `I2C_ANA_MST` |
| `../facts/unit.toml` | the clock and the reset it asks for, its one division and the write of the read mask |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | the transactions of a byte and of a field, the parallel pairs, and the atoms of the master's set-up |
| `src/space.rs` | the addresses of the analog register space, the two hosts, a block's route and a routed byte |
| `../model` | the host model: the hosts, the registers behind them as they are written, and the bus's view of a record |

## What a chip adds

- **Its instance**, a type with a base, the clock the master runs on and its reset.
- **The routes**: which host serves which analog block, with the selection of its command. A route is a value
  (`space::Route`), and a transaction takes a byte with its route (`space::Request`); no code here knows a block.
- **The dictionary of the analog blocks' fields**, over `oer-portable-bus-byte-registers`.
- **What answers behind the bus otherwise than as written**, in its tests' models.
- On the ESP32-S31, the memory of the commands that the hardware sends by itself (`I2C_ANA_MST_MEM`), which its headers
  alone have.
