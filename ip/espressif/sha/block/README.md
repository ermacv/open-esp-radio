# Espressif's SHA accelerator (block)

`oer-ip-espressif-sha-block`: the Typical mode, one block of a message at a time by the
CPU. The unit names no chip: it stands on `portable/` alone, and its registers
come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `SHA`: its registers, its memories, its hashes by name, its interrupt output |
| `../facts/unit.toml` | the gate and the reset it asks for, its two divisions and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `ShutEngine`: the driver's registers behind the block's gate; `Accelerator`: the atoms of a calculation, over the registers that the proof of the clock opens; `Supply`: what a chip gives |

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`); a
  division stands at `At<I>`, and `registers::Outputs` asks it for the source
  of the interrupt.
- **The gate and the reset**, bound by role in the chip's register model. What
  else holds or feeds the block there, a parent's reset, a common gate, a
  source of the clock, is the chip's.
- **What it runs on**, one `Supply` for the driver (`../driver`): the instance's place, its gate and
  its reset line.
- **The proof that its gate is open**, which the guard of its `Supply` lends and nobody else has: a
  chip says of it that it is this instance's (`StandsOn<clocks::Block, _>`).
- **The owners.** `Engine` is the driver's, with the interrupt's enable;
  `Interrupt`, the clear, is the driver's and the handler's (`shared`). An owner that polls keeps `Interrupt` unbound: the interrupt tells
  the end of a transfer by DMA, and the Typical mode raises none.

The words of the mode a DMA channel feeds, of SHA-512/t and of SHA-3 are in the facts
and in no division. SHA-384 and what else the mode word names has no atom until it has a
reader.
