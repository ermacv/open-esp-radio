# Espressif's Wi-Fi MAC (block)

`oer-ip-espressif-wifi-mac-block`: the MAC's registers, the divisions of its
words and its structures in RAM. The unit names no chip: it stands on
`portable/` alone, and its registers come from its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `WIFI_MAC`: its registers, its two interrupt outputs, the pairs of a status and its clear, and its dictionaries |
| `../facts/unit.toml` | the clocks and the reset it asks for, its divisions, the interrupt output the events' division serves, the words no division holds, and the accesses no field's accessor expresses |
| `../facts/layouts/` | the receive and transmit descriptors, the receive control's prefix and tail, the entry of the transmit metadata, the TXOP lists and the beacon's descriptor |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |

The crate has no operation of its own.

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`).
- **The memory its addresses lie in** (`oer_portable_machine_mmio::Addresses`):
  a window of `oer_portable_memory_dma`. A descriptor and a register's address
  name it in their types, and the prefix the walker's cursors share is a
  constant of its range.
- **The interrupts.** `registers::Outputs` asks the instance for the source of
  each output; `InterruptEvents` serves `PRIMARY`. A bank divides by kind of
  access: its enable and raw words are its owner's, which zeroes the raw one; its
  status and clear words are one shared division that reads the raw. The second bank serves no output: its source is not known.
- **The clocks and the reset**, bound by role in the chip's register model.
- **The owners.** The chip's policy names a division for each part it gives an
  owner.

## Three words of two blocks

`ChannelOffset`, `I2cTxRate` and `RadioInit` lie in the MAC's aperture and are
written while no MAC is up, by the PHY's registration and the channel's change.
A reset of the block clears fields of the first two, so their owner, which
outlives the MAC's runs, writes them back. Each is a division of its own for
that.
