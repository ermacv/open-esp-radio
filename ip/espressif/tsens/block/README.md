# Espressif's temperature sensor (block)

`oer-ip-espressif-tsens-block`: the sensor's power, its code, its five ranges and how long a
reading waits. The unit names no chip: it stands on `portable/` alone, and its registers come
from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `TSENS` |
| `../facts/unit.toml` | the clock and the reset it asks for, its one division and the words no division holds |
| `../facts/sources.toml` | what they cite, and the vendor's waits |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `ShutSensor`: the words behind the clock's gate; `Sensor`: the atoms, by the proof of the clock; `Range`: the vendor's table; the two waits; `Reader`: the view of a powered sensor; `Supply`: what a chip gives for it |

## What a chip adds

- **Its instance**, a type with a base, and the clock and the reset by role.
- **What it stands on**, as one `Supply`, by which `../driver/` switches the sensor on, and whose guard
  lends the proof that its clock is open and switches it off.
- **The analog side** that the sensor stands on, with its power, and **the byte that holds the
  range**, which lies on the chip's analog bus. The unit says which number a range is; who
  writes it, and that he writes the field and not the byte, is the chip's.
- **How a code becomes a `Temperature`.** The code is a number of its range. The PHY has the
  ROM's formula, and the vendor's driver another, which differs from it by a degree in some
  places. Neither holds the part's correction of the eFuse.
