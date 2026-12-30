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

`Mac<P>` owns the MAC's words but the receive walker's (`receive::ReceiveWalker`), the two interrupt banks'
and the three it shares with the PHY's owner. Its operations are its methods, one
file each under `src/mac/`:

| File | Operations |
|---|---|
| `beacon_filter.rs` | the hardware's beacon filter of the station switched off |
| `cold_start.rs` | the cold handshake's request and its answer, of the start alone |
| `enable.rs` | `hold` through the configuration, `open_core` |
| `stop.rs` | the stop request without power save and its release, the MAC's activity, the queues' block for power save |
| `taken_back.rs` | the words that `hal_deinit` takes back, as they read |
| `txrx_init.rs` | `mac_txrx_init`: its direct prefix, its three callbacks, its direct suffix |
| `he_init.rs`, `he_init_suffix.rs` | `hal_he_init` before and after its power table; the Buffer Status Report's leaf; whether an answer may go in the extended range |
| `he_association.rs` | a BSS with HE before its association, the association installed and removed |
| `trigger.rs` | what the MAC does about a Trigger by itself: the uplink's two switches, the traffic identifiers it counts, whether an answer minds the channel, the narrow units; its counters and its last answer |
| `trigger_queue.rs` | a queue whose chain goes as the answer to a Trigger, and the end of that |
| `beamforming_report.rs` | the rate of a beamforming report and of the extended-range answers with it |
| `last_rx_buffer.rs` | `mac_last_rxbuf_init`: the data frames that the ring's last buffer is kept for, a table that the caller has |
| `transmit.rs`, `transmit/` | an ordinary queue: a PPDU's program in each format and its start, what ended, a completion with the BlockAck it captured, an abort, a queue's snapshot |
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

No other code writes a word of the MAC: its words are given away as it is put together
(`Mac::of`), all in one division, `MacWords`, since one owner has them. `src/events.rs` is its handler's part of the first interrupt bank: a sample of what stands,
its causes by their names, and its acknowledgement. `Open::quiet` (`src/state.rs`) asks an open MAC to
stop and waits until it is idle, for a channel's tune.

## The clocks

The block switches no clock on and does not say that it is on. It names the two that it asks for
(`registers::clocks::Mac`, `Bus`), and the owner of their words gives a value that lives as long as they
run; a chip says which value that is of its instance (`StandsOn`). A MAC whose clocks are off (`Off`)
offers no operation, so a write into a closed bus, which is lost without a word, is not written. The proof
is the state from there on: nothing is carried beside the MAC. What no type holds is that the clocks
stay on under a MAC that was handed on: the owner of the level awaits its return.

## The start

`src/state.rs` has the MAC's life, a state a type: `Off`, `Unreset`, `AtReset`, `Starting`, `Ready`,
`Prepared`, `Open`, `Halted`. The start is three steps of it. `AtReset::start` switches the walker off
and asks the MAC to start; `Starting::look` reads its answer once, and how often and how long is its
caller's; `Ready::configure` makes the whole of `hal_init`'s configuration, in the vendor's order, in one
stretch. In the middle of that the vendor writes two words of other blocks and asks its system twice. The
unit names neither: it asks its caller there (`Beside`), so the order is written in one place. The pieces
that only a start makes are the unit's own; a MAC that starts or is ready lends no other operation.

A test runs an operation and the generated accessors with literal values over two
journals, from words of zeros and of ones, and compares every access and fence.
What the literals mean is the vendor's: the pairs of
[the vendor's runs](../../../../tools/vendor/run/README.md) run `hal_init`,
`hal_deinit`, `hal_mac_deinit` and `hal_mac_tx_set_ppdu` whole against what is
made of them. A chain of these tests lies in a window of memory of their own:
the unit knows no chip, and so no chip's window.

## The receive ring over the arena

`receive::RxRing` is the receive ring over an arena (`oer_portable_memory_dma::arena`):
`N` descriptors, every one always holding a buffer lent to the walker, and
the walker's registers. `publish_cold` arms and links the ring and writes
BASE = d0, its head, in its place (`HW_RX_BASE_HEAD_20261122`): no
descriptor is outside the rotation, so the first frame is the ring's first
unit; `enable_walker` starts the walker.
It holds the MAC to the image's DMA memory by the MAC's two limits: a descriptor or a buffer
that starts outside is not taken, and nothing outside is sent; it may do so without a word (`HW_WIFIMAC_RX_LIMITS_HOLD_THE_WALKER_20261225`,
`HW_WIFIMAC_LIMITS_HOLD_THE_TRANSMISSION_20261226`). The memory comes from the link, once, with
the walker's registers (`Limits`); the vendor's limits are the whole SRAM.
The ring's order is `oer-ip-espressif-wifi-mac-receive-order`'s: the ring holds
its state (`ReceiveList`: the oldest descriptor not consumed and the tail) and
lends it with its atoms for one service (`service(clock).walk()`). The walk
reads the cursor once and offers the completed units up to that `LAST`, in
the ring's order; a single unit answers whether it may be exchanged for a
spare (`exchange`, the proof the rebind atom takes, or what blocks it); a
chain answers whether it fits a place of `L` bytes (`fit`, whose `join`
cannot refuse, or what refuses), or is discarded (`discard`); a unit let go
stays, ending the walk. The order's walk is the walk that the driver
(`oer-soc-espressif-esp32s31-drivers-radio-ieee80211`, `walk`) serves. The walker writes the tail too, with frames
nobody acknowledges (`HW_RX_UNACKNOWLEDGED_TAIL_WRITTEN_20261127`), and then
stands at LAST with NEXT zero; LAST's unit is given only after a cursor read
of the service showed NEXT off zero (`HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).
The walk's end rings the doorbell for what was re-armed, and again when NEXT
stayed zero short of the tail, each wait within `RELOAD_SETTLE`; a length the
walker must not write, a doorbell it does not accept and a cursor (LAST, or NEXT)
outside the ring are its anomalies,
which the walk's end answers to the order's caller. The zero link of the tail is the list's fence: a
ring closed by a link from its last descriptor to its first is written round
over completed descriptors (`HW_RX_CLOSED_RING_LAPS_20261129`), so the ring is
never closed. The cold publication links `N − 1` descriptors and arms the last
one unlinked: the order holds it, and appends it behind the tail when the
walker stands there (`HW_RX_EXHAUSTED_TAIL_APPEND_EXIT_20261119`). BASE is
written once, at the publication. A frame longer than what is armed ahead of
it is not stored (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`). The ring's atoms decide
nothing: each does the write it names, and the rebind and the re-arm take the
order's proofs of their limits.
A unit's header is read from the
floor of the `Handle` its holder has (`Arena::floor`), by the PAC's
layouts; a chain is joined from its unit's first octet, so its header lies at
the head of the place it is joined into. The arena's floor is 56 (`FLOOR`) and a
frame begins at 64 (`FRAME_AT`): bytes 48 to 55 of the prefix, which the MAC writes late, lie below
the floor and hold no field of `WifiRxControlPrefix`; the two words between hold the header's tail
of a received unit, and the transmit entry of a frame to be sent.

## The ring's start and stop

The walker's registers (`ReceiveWalker`) live in the ring's parts (`RxRingParts`),
which the cold preparation borrows for its `RX_CONTROL` writes. They are shut there: a MAC with its clocks on opens
them, for one of those writes or, as a ring is published over it, until the ring's release. They offer nothing
that moves the walker: that is the ring's alone, so safe code points it at no memory
of its own. The MAC's states and the walker's proofs chain one operation to the next;
none of them is copied, cloned or made by default, and each names the placement of
its MAC, so an edge of one halts no other:

| Step | Takes | Gives |
|---|---|---|
| `Off::clocked` | itself, shut (`mmio`'s `Shut`), the proof of its two clocks (`StandsOn`, and `StandsByStates` for the bus: the states behind it hold no borrow of the proof) | `Unreset` |
| `Unreset::off`, `AtReset::off` | itself, before its clocks go | `Off` |
| `Unreset::first_reset` | itself, the line that holds this block | `AtReset` |
| `AtReset::start` | itself, the walker's registers lent, whose enable it clears | `Starting` |
| `Starting::look` | itself | `Look`: `Ready`, or `Starting` again |
| `Ready::configure` | itself, the walker's registers lent, what lies beside it (`Beside`), the two addresses | `Prepared` |
| `Starting::give_up`, `Prepared::give_up` | itself | `Halted` |
| `Prepared::open` | itself, the tuned channel's powers | `Open` |
| `RxRing::publish_cold` | `RxRingParts`, `&mut Open` | the ring, `WalkerStart` |
| `RxRing::enable_walker` | `WalkerStart` | `WalkerEnabled` |
| `RxRing::stop_walker` | `WalkerEnabled` | `WalkerEdge` |
| `Open::halt` | itself, `WalkerEdge` | `Halted` |
| `Halted::reset` | itself, the line that holds this block | `AtReset` |
| `Unreset::off`, `AtReset::off` | itself, before its clocks go | `Off` |
| `RxRing::release` | the ring, `&AtReset` | `RxRingParts`, every buffer's handle |
| `Open::silent` | itself | `Open`, without the queues |

The chip's code holds these states with what lies outside the block: on the ESP32-S31 the
MAC's timers and the baseband's gate (`OpenMac` and its
neighbours of the HAL), and it writes back after a pulse what the block's other owners
keep in it.

So a pulse of `RST_WIFIMAC` follows a clocking or a stop request, and a
reset under a running MAC cannot be written. A stop ends in the block's
reset; the next start is cold, from the preparation, with the `ResetMac` the
stop gave. The body of `WifiOff::on` gives the MAC back at rest (`MacAtRest`),
which a MAC that was asked to start becomes only through its block's reset.

On the stand: 50 stops in this order each ended with
every handle back and receive alive after the next cold start
(`HW_RX_RING_STOP_RELEASE_RESTART_20261120`); chains of 3 to 7 descriptors
were copied in place with every byte as sent
(`HW_RX_RING_CHAINS_COPIED_IN_PLACE_20261120`); a chain's continuation is
left with `OWNER` set, no `RX_DONE` and `LENGTH` equal to `SIZE`
(`HW_RX_CHAIN_CONTINUATION_WORD_20261120`), so the ring reads no length of
a continuation and takes its bytes as `SIZE`. The records are in
[`hw-rx-radio.toml`](../../../../soc/espressif/esp32s31/registers/evidence/hw-rx-radio.toml).

## The transmit half

`transmit` holds the descriptors of the frames to be sent, the rooms they lie in and the right
to the queues. It gives atoms and no chain: which frames go together, and when, is the
port's.

- **The installation** (`TxInstallation`) is made over a placed table of descriptors
  (`TxTable`), one a place. A frame's room (`TxRoom`) is a buffer of the arena held whole, and
  any room serves any place: a lay writes where its entry lies into the place's descriptor. The
  longest MPDU of a buffer is one number whichever way the frame goes (`longest_mpdu`).
- **Nothing is lent for a send.** The MAC only reads a transmit buffer
  (`HW_WIFIMAC_TX_BUFFER_UNCHANGED_20261223`): the room stays its owner's, and the port's
  device, which lays a frame and starts its queue, keeps it from being written meanwhile.
- **The right to the queues lies in the MAC's state.** `Open` lends them (`Open::transmit`,
  `TxQueues`) until its halt; an opening that sends nothing gives the right up (`Open::silent`);
  a MAC at its reset lends them for the retirement of what the reset ended
  (`AtReset::retiring`). The operations on a chain are no other's: nothing outside the unit has
  them on a `Mac`.
- **The queues' atoms**: `start_chain_tx` (the program with the chain's first descriptor, then
  the queue published), `tx_ends` (what ended on the queues, each of the MAC's two words
  read once), `take_tx_completion` and `take_block_ack_completion`, behind which the MAC has let
  the chain go (`HW_WIFIMAC_TX_COMPLETION_RELEASES_20261227`), `take_collided_tx`, `take_back_tx`
  and `abort_tx_queue` (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`).

The queue's control has separate requests for an RTS and for a CTS-to-self by software. A
start replaces both with the PPDU's explicit mode while the queue is idle. The helper for the RTS
keeps the CTS and the spacing; the HE part of the cold start clears the CTS and keeps the RTS and
the spacing. The arguments, those of the HE threshold in octets, of its disable and of the cold
start's reset among them, are those of
[the vendor's calls](../../../../soc/espressif/esp32s31/registers/evidence/vendor-libpp.toml). The
pinned vendor never asks for a CTS-to-self, so that request has no vendor to compare with: what it
does on the air comes from captures. `BLOB_LIBPP_ORDINARY_TX_OWNERSHIP_EDGES` names the vendor's
bodies of the publication, the acknowledgement and the disable. They do not establish that the DMA
is quiet, nor that the order of memory suffices on the chip. That the MAC lets a chain go the
stand's records above show; of the order of memory there is no record.

The tests run the installation over its memory alone. The queues as a device
(`oer-ip-espressif-wifi-mac-model`'s `transmit`) are under the tests of the port's driver, and so is
the receive walker (its `walker`), which follows the descriptors of the driver's own ring and writes
into the buffers that are lent to it.

## A queue's identity

The hardware has eight transmit queues. Those that a chain of ours goes on have names,
`MacTxQueueIndex::Zero` to `Four`, and no operation takes a number for one. Each word of a queue is
an array of eight, in reverse: a queue's bank is seven less its number (`MacTxQueueIndex::bank`).
The vendor sends on the first four alone, one an access category (`MacTxQueueIndex::CATEGORIES`), and
what his start writes for each queue it writes for those. They alone answer a Trigger
(`MacHeTbQueue`). What goes on which queue is the driver's to say.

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
  owner. A division is what one owner has: the MAC's words, the walker's, the events of each interrupt
  bank, and the three below.

## Three words of two blocks

`ChannelOffset`, `I2cTxRate` and `RadioInit` lie in the MAC's aperture and are
written while no MAC is up, by the PHY's registration and the channel's change.
A reset of the block clears fields of the first two, so their owner, which
outlives the MAC's runs, writes them back. Each is a division of its own for
that.
