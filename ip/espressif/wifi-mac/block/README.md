# Espressif's Wi-Fi MAC (block)

`oer-ip-espressif-wifi-mac-block`: the MAC's registers, the divisions of its
words, its structures in RAM, and its owner with the operations on them. The
unit names no chip: it stands on `portable/` alone, and its registers come from
its own facts.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `WIFI_MAC`: its registers, its two interrupt outputs, the pairs of a status and its clear, and its dictionaries |
| `../facts/unit.toml` | the clocks and the reset it asks for, its divisions, the interrupt output the events' division serves, the words no division holds, and the accesses no field's accessor expresses |
| `../facts/layouts/` | the receive and transmit descriptors, the receive control's prefix and tail, the entry of the transmit metadata, the TXOP lists and the beacon's descriptor |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |

## Operations

`Mac<P>` owns the MAC's words but the receive walker's, the two interrupt banks'
and the three it shares with the PHY's owner. Its operations are its methods, one
file each under `src/mac/`:

| File | Operations |
|---|---|
| `cold_start.rs` | the cold handshake's request and its answer |
| `enable.rs` | `hold` through the configuration, `open_core` |
| `stop.rs` | the stop request without power save and its release |
| `txrx_init.rs` | `mac_txrx_init`: its direct prefix, its three callbacks, its direct suffix |
| `he_init.rs`, `he_init_suffix.rs` | `hal_he_init` before and after its power table; the Buffer Status Report's leaf; whether an answer may go in the extended range |
| `last_rx_buffer.rs` | `mac_last_rxbuf_init` |
| `antenna_init.rs` | `hal_attenna_init` |
| `tail.rs` | the MAC's edges of `hal_init`'s tail |
| `coex_init.rs` | the cold priorities, and the three that a reader asks for |
| `interface_address.rs` | an interface's receive address |

The chip's other operations of the MAC reach its divisions by name.

A test runs an operation and the generated accessors with literal values over two
journals, from words of zeros and of ones, and compares every access and fence.
What the literals mean is the vendor's: the pair `mac-start` of
[the vendor's runs](../../../../tools/vendor/run/README.md) runs `hal_init` whole
against the preparation made of them.

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`).
- **The memory its addresses lie in** (`oer_portable_machine_mmio::Addresses`):
  a window of `oer_portable_memory_dma`. A descriptor and a register's address
  name it in their types, and the prefix the walker's cursors share is a
  constant of its range.
- **The interrupts.** `registers::Outputs` asks the instance for the source of
  each output; `InterruptEvents` serves `PRIMARY`. A bank divides by kind of
  access: its enable is its owner's alone; its raw, status and clear words are
  one shared division, the owner's and the handler's. The second bank serves no
  output: its source is not known.
- **The clocks and the reset**, bound by role in the chip's register model.
- **The owners.** The chip's policy names a division for each part it gives an
  owner.

## Three words of two blocks

`ChannelOffset`, `I2cTxRate` and `RadioInit` lie in the MAC's aperture and are
written while no MAC is up, by the PHY's registration and the channel's change.
A reset of the block clears fields of the first two, so their owner, which
outlives the MAC's runs, writes them back. Each is a division of its own for
that.
