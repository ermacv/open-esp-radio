# Espressif's ECC accelerator (block)

`oer-ip-espressif-ecc-block`: one calculation at a time on the curve P-256.
The unit names no chip: it stands on `portable/` alone, and its registers come
from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `ECC`: its registers, its six memories, its interrupt output, the curves and the work modes by name |
| `../facts/unit.toml` | the gate, the reset and the power it asks for, its three divisions and the word no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `Ecc`: the block behind its gate and its memories' power; `Clocked`: the atoms of a calculation, by the proof of both; `Raising` and `Polling`, the two ways to run one; `Done`, the interrupt handler's |
| `../driver/` | the block as an engine of the curve (`oer-ip-espressif-ecc-driver`) |
| `../model/` | the block's host model over the journal of register accesses (`oer-ip-espressif-ecc-model`) |

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`); a
  division stands at `At<I>`, and `registers::Outputs` asks it for the source
  of the interrupt.
- **The gate, the reset and the memories' power**, bound by role in the chip's register model. What
  else holds or feeds the block there, a parent's reset, a common gate, a
  source of the clock, is the chip's: it gives them all as one `Supply`,
  by which the driver switches the block on, and whose guard lends the proof that it is.
  The handler's half asks for none: its line is open as long as a `Raising` lives, and that
  borrows the proof.
- **The owners.** `Engine` and `Operands` are the driver's: the memories stand on the clock and on
  their own power, and are a division for that. `Status` is `shared`: the driver
  and the interrupt's handler reach it, and `split` gives each its half over
  the one place the chip's composition puts it in.

## Where a calculation reads and answers

SOURCE: `TRM_S31_V02_ECC`, 14.4.2.

| Work mode | Reads | Answers |
|---|---|---|
| `PointMultiply` | `K`, `Px`, `Py` | `Px`, `Py` |
| `PointVerify` | `Px`, `Py` | the verdict |
| `PointAdd` | `Px`, `Py` and the Jacobian `Qx`, `Qy`, `Qz` | `Px`, `Py` |
| `ModAdd`, `ModSubtract` | `Px`, `Py` | `Px` |
| `ModMultiply`, `ModDivide` | `Px`, `Py` | `Py` |

The configuration word holds the start and a reset beside its fields, and the
hardware clears the start. So no read-modify-write may write it back: its
facts say `stored-whole`, and each of the block's stores says what the start
and the reset are.
