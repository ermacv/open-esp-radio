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
| `he_association.rs` | a BSS with HE before its association, the association installed and removed |
| `trigger.rs` | what the MAC does about a Trigger by itself: the uplink's two switches, the traffic identifiers it counts, whether an answer minds the channel, the narrow units; its counters and its last answer |
| `trigger_queue.rs` | a queue whose chain goes as the answer to a Trigger, and the end of that |
| `beamforming_report.rs` | the rate of a beamforming report and of the extended-range answers with it |
| `last_rx_buffer.rs` | `mac_last_rxbuf_init` |
| `transmit.rs`, `transmit/` | an ordinary queue: a PPDU's program in each format and its start, what ended, a completion with the BlockAck it captured, an abort, a detach, a queue's snapshot |
| `transmit/quantities.rs` | a program's values, each its field's type |
| `transmit_power.rs` | the power table a queue's powers come from; the powers of the answers to a Trigger, by rate and by RU, and of the immediate responses |
| `transmit_statistics.rs` | the transmit counters, and their differences |
| `antenna_init.rs` | `hal_attenna_init` |
| `tail.rs` | the MAC's edges of `hal_init`'s tail |
| `coex_init.rs` | the cold priorities, and the three that a reader asks for |
| `interface_address.rs` | an interface's receive address |
| `receive_policy.rs` | what each interface receives: the cold policies, a BSSID, a station's policy, its scan's, an access point's, both at once, and their ends |
| `keys.rs` | a CCMP key written into an entry of the key table and taken out of it, the whole table erased, an interface's cipher and its end |
| `receive_agreements.rs` | a receive Block Ack agreement added and ended in each of the two banks, moved in the second, an entry read back; the last Block Ack the MAC sent by itself |
| `promiscuous.rs` | promiscuous reception and its end |
| `receive_statistics.rs` | the receive and hang counters, and their differences |

The chip's other operations of the MAC reach its divisions by name.

A test runs an operation and the generated accessors with literal values over two
journals, from words of zeros and of ones, and compares every access and fence.
What the literals mean is the vendor's: the pairs of
[the vendor's runs](../../../../tools/vendor/run/README.md) run `hal_init`,
`hal_deinit`, `hal_mac_deinit` and `hal_mac_tx_set_ppdu` whole against what is
made of them. A chain of these tests lies in a window of memory of their own:
the unit knows no chip, and so no chip's window.

## A queue's identity

The four ordinary transmit queues have names, `MacTxQueueIndex::Zero` to `Three`,
and no operation takes a number for one. The arrays of four words a queue has lie
in reverse: a queue's bank is three less its number (`MacTxQueueIndex::bank`). Of
the eight HE control words the ordinary queues have the upper four, in reverse too.
Which access category goes on which queue is the driver's to say.

## Interface contexts

What the MAC has once and what it has for each interface, as the lower MAC's
contract reads it
([the contract's interfaces](../../../../protocols/ieee80211/contracts/lower-mac/README.md#interfaces)).

| Thing | How many | Per what | `SOURCE(esp32s31):` |
|---|---|---|---|
| Interface contexts | three: Station, AccessPoint, Context2 | the selector (`dictionaries::Interface`) | complete pinned `libpp.a[hal_mac.o]::hal_init` and `hal_mac_rx_set_policy` |
| Receive policies (queues) | four | queues zero to two are also interface contexts; queue three has none | as above |
| An address pair with its receive-policy enable | one a context | context | (esp32s31, esp32c5) complete pinned `libpp.a[hal_mac.o]::hal_mac_set_addr` |
| A crypto control word (the SPP mode, the profile) | three | context; selector three has none | complete `libpp[hal_crypto.o]::hal_crypto_enable`; `BLOB_MAC_CRYPTO_INTERFACE_PROFILES_20261104` |
| Key entries | a table | each records its context | complete `wDev_Insert_KeyEntry` (interface one for the access point's keys) |
| Receive Block Ack entries | a table, with extra ones for the access point | each records its context | complete `libpp[hal_ampdu.o]::hal_agreement_add_rx_ba` and `hal_agreement_add_extra_softap_rx_ba` |
| The transmit descriptor | one a frame | carries the selector | complete `libpp[hal_mac_tx.o]::mac_tx_set_plcp0` |
| Promiscuous reception | receive policy three | the radio | `OPEN_DRIVER_PROMISCUOUS_RX_FRONTIER`, complete `BLOB_LIBPP_HAL_SNIFFER_ENABLE` |

Not established: what the vendor programs for context two beyond its key
profile; the note that the vendor's NAN key profile uses it rests on
`BLOB_MAC_CRYPTO_INTERFACE_PROFILES_20261104` alone.

## What a chip adds

- **Its instance**, a type with a base (`oer_portable_machine_mmio::Instance`).
- **The memory its addresses lie in** (`oer_portable_machine_mmio::Addresses`):
  a window of `oer_portable_memory_dma`. A descriptor and a register's address
  name it in their types, and the prefix the walker's cursors share is a
  constant of its range.
- **The interrupts.** `registers::Outputs` asks the instance for the source of
  each output; `InterruptEvents` serves `PRIMARY`. A bank divides by kind of
  access: its enable is its owner's alone; its raw, status and clear words are
  one shared division, the owner's and the handler's. The second bank raises
  `PRIMARY` too and has no handler: its enable stays zero.
- **The clocks and the reset**, bound by role in the chip's register model.
- **The owners.** The chip's policy names a division for each part it gives an
  owner.

## Three words of two blocks

`ChannelOffset`, `I2cTxRate` and `RadioInit` lie in the MAC's aperture and are
written while no MAC is up, by the PHY's registration and the channel's change.
A reset of the block clears fields of the first two, so their owner, which
outlives the MAC's runs, writes them back. Each is a division of its own for
that.
