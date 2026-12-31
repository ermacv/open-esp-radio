# Espressif's LP analog peripheral (block)

`oer-ip-espressif-lp-ana-block`: the brownout detector, two modes that watch the supply. The unit names no chip: it
stands on `portable/` alone, and its registers come from its own facts. Its name is the vendor's, of the header
`lp_analog_peri_reg.h`; of the 22 fields of the ESP32-S31 the headers of the ESP32-P4, H2, H21 and H4 have 20 where they are
here, those of the C5, C6 and C61 15.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `LP_ANA` |
| `../facts/unit.toml` | its one division and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `BrownoutDetector` and `BrownoutOn`, the atoms of mode 0's configuration and of its event |

## What a chip adds

- **Its instance**, a type with a base.
- **The threshold**, the supply's voltage below which the detector trips: a field of the analog register space, which the
  chip's analog I2C master reaches.
- **The clock of the detector's waits.** They are counts (`Cycles`) and no times: the header of the ESP32-C5 alone names
  the clock.
