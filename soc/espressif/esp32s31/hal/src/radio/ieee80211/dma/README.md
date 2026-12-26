# Wi-Fi DMA ownership

This HAL module owns stable descriptors and packet backing. MAC owners select queues,
prepare transmission parameters and interpret completion; the runtime drives
their interrupt and deadline transitions. Ordinary TX uses internal DMA SRAM.
The diagnostic PSRAM and aggregate paths have separate admission contracts.

## Ordinary TX handoff and reuse

Every ordinary and aggregate publication carries the caller's explicit
protection exchange: none, CTS-to-self or RTS/CTS, together with the caller's
legacy control-frame rate. Upper-MAC and the family policy make those choices;
the driver supplies calibrated power for that rate. Each retry or retained
aggregate republication uses its supplied attempt decisions. Direct
`ManagementTxPlan` execution keeps its selected data rate and uses no protection.
The MAC generates the RTS or CTS frame and its Duration from the queue request
and the programmed PPDU.

The reviewed queue control has separate software RTS and CTS requests. Ordinary
descriptor-bound preparation replaces both requests with the PPDU's explicit
mode while the queue is idle. The RTS helper preserves CTS and spacing; cold HE
initialization clears CTS and retains RTS and spacing. The RTS request, optional
HE byte-threshold publication, threshold disable and cold-init reset follow the
reviewed [queue argument provenance](../../../../../registers/evidence/vendor-libpp.toml);
they have no native compiled vendor comparison. The pinned vendor never
requests CTS-to-self, so that request has no vendor oracle; its on-air contract
comes from hardware captures.

A CTS timeout means the data PPDU was not transmitted. A single-attempt owner
reports that failure; the caller's retry plan decides whether to send again.
Fixed-rate management retries within its supplied budget. A CTS timeout or
collision never sets the MPDU Retry bit; an ACK timeout sets it before the next
publication, and later retries preserve it. Aggregate retries likewise follow
the caller's plan. Republication after protection failure retains every MPDU
unchanged, including its Retry bit.

Every storage is placed ([`Placed`, and `SharedPlaced` where the hardware writes
too](../../../../../../../../portable/memory/dma/src/placed.rs)): the receive
ring's table (`RxTable::new`), the buffers of both sides, an arena over a placed
static, and a transmit installation's descriptors (`TxInstallation::claim`). A placed value comes with
its address, and what is published is that address or a part's, made of the
value's type; a host model's value has a synthetic one. The
render gives every placed static a region of the DMA window, and the script keeps
it off an address with zero low DMA address bits (`runtime.x`), so no published address is checked
against the window at run time; what the walker reports back (NEXT, LAST) is
resolved against the ring. Test support supplies models of the hardware (a synthetic
address, the ring's model walker), never bypasses of these checks.

## The receive ring over the arena

`receive::RxRing` is the receive ring over 5.1's arena (`oer_portable_memory_dma::arena`):
`N` descriptors, every one always holding a buffer lent to the walker, and
the walker's registers. `publish_cold` arms and links the ring and writes
BASE = d0, its head, in its place (`HW_RX_BASE_HEAD_20261122`): no
descriptor is outside the rotation, so the first frame is the ring's first
unit; `enable_walker` starts the walker.
The ring's order is `oer-soc-espressif-family-radio-ieee80211-receive-list`'s: the ring holds
its state (`ReceiveList`: the oldest descriptor not consumed and the tail) and
lends it with its atoms for one service (`service(clock).walk()`). The walk
reads the cursor once and offers the completed units up to that `LAST`, in
the ring's order; a single unit answers whether it may be exchanged for a
spare (`exchange`, the proof the rebind atom takes, or what blocks it); a
chain answers whether it fits a place of `L` bytes (`fit`, whose `join`
cannot refuse, or what refuses), or is discarded (`discard`); a unit let go
stays, ending the walk. The order's walk is the walk the keeper
(`oer-soc-espressif-family-radio-ieee80211-receive-keeper`) serves. The walker writes the tail too, with frames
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
it is not stored (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`). The HAL's atoms decide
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

The walker's registers leave the Wi-Fi client at the partition's split
(`WifiOff::from_partition`) and live in the ring's parts (`RxRingParts`),
which the cold preparation borrows for its `RX_CONTROL` writes. The ring
holds them as a value that offers nothing (`Walker`): what moves the walker is
the ring's alone, so safe code points it at no memory of its own. The MAC's
states and the walker's proofs chain one atom to the next, each made by one HAL
operation; none of them is copied, cloned or made by default:

| Step | Takes | Gives |
|---|---|---|
| `WifiOff::on` | Wi-Fi off, the registered PHY | `UnresetMac`, one per clocking |
| `WifiOn::first_reset` | `UnresetMac` | `ResetMac` |
| `ResetMac::begin_cold_start` | itself, the walker's registers lent | `StartingMac` |
| `StartingMac::look` | itself | `ReadyMac`, or itself again |
| `ReadyMac::configure` | itself, the walker's registers lent | `PreparedMac` |
| `StartingMac::give_up`, `PreparedMac::give_up` | itself | `HaltedMac` |
| `PreparedMac::open` | itself, the tuned channel's powers | `OpenMac`, which holds the right to the four queues |
| `RxRing::publish_cold` | `RxRingParts`, `&mut OpenMac` | the ring, `WalkerStart` |
| `RxRing::enable_walker` | `WalkerStart` | `WalkerEnabled` |
| `OpenMac::start_receive` | `&WalkerEnabled` | |
| `RxRing::stop_walker` | `WalkerEnabled` | `WalkerEdge` |
| `HaltedMac::halt` | `OpenMac`, `WalkerEdge` | `HaltedMac` |
| `WifiOn::reset_halted` | `HaltedMac` | `ResetMac` |
| `RxRing::release` | the ring, `&ResetMac` | `RxRingParts`, every buffer's handle |
| `ResetMac::retiring` | `&mut` itself | the queues, for the retirement of what the reset ended |

So a pulse of `RST_WIFIMAC` follows a clocking or a stop request, and a
reset under a running MAC cannot be written. A stop ends in the block's
reset; the next start is cold, from the preparation, with the `ResetMac` the
stop gave. The body of `WifiOff::on` gives the MAC back at rest (`MacAtRest`),
which a MAC that was asked to start becomes only through its block's reset.

On the stand (`esp32s31-rx-ring`): 50 stops in this order each ended with
every handle back and receive alive after the next cold start
(`HW_RX_RING_STOP_RELEASE_RESTART_20261120`); chains of 3 to 7 descriptors
were copied in place with every byte as sent
(`HW_RX_RING_CHAINS_COPIED_IN_PLACE_20261120`); a chain's continuation is
left with `OWNER` set, no `RX_DONE` and `LENGTH` equal to `SIZE`
(`HW_RX_CHAIN_CONTINUATION_WORD_20261120`), so the ring reads no length of
a continuation and takes its bytes as `SIZE`. The records are in
[`hw-rx-radio.toml`](../../../../../registers/evidence/hw-rx-radio.toml).

## Transmit atoms

The HAL gives a transmit queue its atoms on `MacTransmit`, and no chain:
`start_chain_tx` (the program and the installation's first descriptor, then the
queue published), `tx_ends` (what ended on the four queues, each of the MAC's two
words read once), `take_tx_completion`, `detach_completed_tx` after a taken
completion (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`) and `abort_tx_queue`
(`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`). The right to
the queues lies in the open MAC, which lends them (`OpenMac::transmit`); a MAC
at its reset lends them for the retirement of what the reset ended
(`ResetMac::retiring`), and an opening that sends nothing gives the right up
(`OpenMac::without_transmit`). A frame's room (`TxRoom`) is a buffer of the arena
held whole, and any room serves any place: a lay writes where its entry lies into
the place's descriptor. The longest MPDU of a buffer is one number whichever way
the frame goes (`longest_mpdu`). The MAC only reads a transmit buffer, so nothing
is lent for a send: the room stays its owner's, and the port's device, which lays a
frame and starts its queue, keeps it from being written meanwhile.

## Source and test boundary

SOURCE: `BLOB_LIBPP_ORDINARY_TX_OWNERSHIP_EDGES` in
[the catalog](../../../../../registers/evidence/vendor-libpp.toml) names the
publication, acknowledgement and disable bodies. The operations have no native
compiled vendor comparison and do not establish physical DMA quiescence or
memory-ordering sufficiency on silicon.

The transmit installation's [tests](transmit/tests.rs) run over its memory
alone. The queues with their device model (`registers::tx_model`) are under the
tests of the port's driver. The old backend's MAC ownership tests
(`chips/esp32s31/radio/ieee80211/backend/tests/cases/tx_ownership.rs` at the
tag `legacy-wifi-2026-11-20`) exercised repeated generations, retained payload, stale release
and failed detach.
