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

Every table and storage is published by its DMA addresses in a
[`DmaSpace`](space.rs): `ChipDma` on the chip, where a field's address is its
DMA address, and the host models' `HostDma` (test support), where it is
`HOST_ARENA_BASE` plus the field's offset. Every storage is placed
([`Placed`](../../dma_static.rs)): the receive ring's table is projected once
(`RxTable::place`), its buffers are an arena over a placed static, and a TX
storage takes its space when its placed binding is built (`pin::<S>`). The
link keeps every placed static in the DMA window and off an address with zero
low DMA address bits (the rendered `runtime.x`), so no published address is checked
against the window at run time; what the walker reports back (NEXT, LAST) is
resolved against the ring. Test support supplies models of the hardware (the
host space, the ring's model walker, the MAC's reading of a published chain,
`CommitTxDma::read_chain`), never bypasses of these checks.

## The receive ring over the arena

`receive::RxRing` is the receive ring over 5.1's arena (`oer_portable_memory::arena`):
`N` descriptors, every one always holding a buffer lent to the walker, and
the walker's registers. `publish_cold` arms and links the ring and writes
BASE = d0, its head, in its place (`HW_RX_BASE_HEAD_20261122`): no
descriptor is outside the rotation, so the first frame is the ring's first
unit; `enable_walker` starts the walker.
The ring's order is `oer-chips-family-drivers-receive-list`'s: the ring holds
its state (`ReceiveList`: the oldest descriptor not consumed and the tail) and
lends it with its atoms for one service (`service(clock).walk()`). The walk
reads the cursor once and offers the completed units up to that `LAST`, in
the ring's order; a single unit answers whether it may be exchanged for a
spare (`exchange`, the proof the rebind atom takes, or what blocks it); a
chain answers whether it fits a place of `L` bytes (`fit`, whose `join`
cannot refuse, or what refuses), or is discarded (`discard`); a unit let go
stays, ending the walk. The order's walk is the walk the keeper
(`oer-portable-receive-keeper`) serves. The walker writes the tail too, with frames
nobody acknowledges (`HW_RX_UNACKNOWLEDGED_TAIL_WRITTEN_20261127`), and then
stands at LAST with NEXT zero; LAST's unit is given only after a cursor read
of the service showed NEXT off zero (`HW_RX_WITHHELD_LAST_LEAVES_ZERO_20261127`).
The walk's end rings the doorbell for what was re-armed, and again when NEXT
stayed zero short of the tail, each wait within `RELOAD_SETTLE`; a length the
walker must not write and a doorbell it does not accept are its anomalies,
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
layouts; bytes 48 to 52 of the prefix, which the MAC writes late, hold no
field of `WifiRxControlPrefix`.

## The ring's start and stop

The walker's registers leave the Wi-Fi client at the partition's split
(`WifiCold::from_partition`) and live in the ring's parts (`RxRingParts`),
which the cold preparation borrows for its two `RX_CONTROL` writes. The
proofs chain one atom to the next, each made by one HAL operation:

| Step | Takes | Gives |
|---|---|---|
| `WifiPowered::enable_clocks` | | `MacFirstReset`, one per clocking |
| `RadioDomain::reset_wifi_mac_block` | `MacFirstReset` | `MacBlockReset` |
| `initialize_wifi_mac` | `MacBlockReset` | `MacPrepared`, one per preparation |
| `WifiMacHal::open_core` | `MacPrepared` | `MacCoreOpen`, the four queues' `TxIdle` (`TxQueues`) |
| `RxRing::publish_cold` | `RxRingParts`, `MacCoreOpen` | the ring, `WalkerStart` |
| `RxRing::enable_walker` | `WalkerStart` | `WalkerEnabled` |
| `WifiMacHal::start_receive` | `&WalkerEnabled` | |
| `RxRing::stop_walker` | `WalkerEnabled` | `WalkerEdge` |
| `WifiMacHal::request_stop` | `WalkerEdge` | `StopRequested` |
| `RadioDomain::reset_stopped_wifi_mac_block` | `StopRequested` | `MacBlockReset`, `MacStopReset` (its `receive` and `transmit` parts) |
| `RxRing::release` | the ring, `MacStopReset::receive` | `RxRingParts`, every buffer's handle |
| `TxStopReset::split` | `MacStopReset::transmit` | one `TxReset` a queue, which takes the queue's right (`TxReset::retire`, `TxChain::reclaim`) |

So a pulse of `RST_WIFIMAC` follows a clocking or a stop request, and a
reset under a running MAC cannot be written. A stop ends in the block's
reset; the next start is cold, from the preparation, with the stop's
`MacBlockReset`.

On the stand (`esp32s31-rx-ring`): 50 stops in this order each ended with
every handle back and receive alive after the next cold start
(`HW_RX_RING_STOP_RELEASE_RESTART_20261120`); chains of 3 to 7 descriptors
were copied in place with every byte as sent
(`HW_RX_RING_CHAINS_COPIED_IN_PLACE_20261120`); a chain's continuation is
left with `OWNER` set, no `RX_DONE` and `LENGTH` equal to `SIZE`
(`HW_RX_CHAIN_CONTINUATION_WORD_20261120`), so the ring reads no length of
a continuation and takes its bytes as `SIZE`. The records are in
[`hw-rx-radio.toml`](../../../../../registers/evidence/hw-rx-radio.toml).

## A transmit chain over the arena

`transmit::TxChain<K, B, SIZE, N>` is the chain `K`: `N` seats, one
descriptor each, over the arena `B`, started on any of the four queues.
Its key `K` is declared by `tx_chain!` with the chain's one descriptor
table, a `dma_static!` place; `TxTable::<K, N>::claim` gives that table
and the chain's idle (`TxChainIdle<K>`) once, so one chain is built with
a key. The arena is the caller's, lent to each step that touches a
buffer. A queue's right is a value (`tx_queue`): `TxIdle<Q>`, the proof
it holds no chain, or `TxBusy<Q, K>`, the chain `K` on it. The chain's
idle is the proof that it lends no seat. No queue register and no seat is
read to learn whether it is free.

Every right is passed by value: a start takes the queue's idle right and
the chain's idle, an end takes the busy right and gives its successors,
and an end that releases nothing gives the busy right back. So one right
of a queue and one of a chain exist at a time.

| Step | Takes | Gives |
|---|---|---|
| `TxTable::claim` | the key | the table and `TxChainIdle<K>`, the first time |
| `TxChain::build` | its place, the table | the chain, every seat empty |
| `TxChain::hold` | the arena, a handle, where its MPDU lies | `TxHeld<K, N>`, the frame's proof, the frame laid out (entry, MIC and FCS room) |
| `TxChain::start` | the arena, `TxIdle<Q>`, `TxChainIdle<K>`, `&TxHeld` of the first frame, the program | `TxBusy<Q, K>`: that frame and every frame held after it lent in seat order, linked, the last link zero, the queue published |
| `TxChain::completion` | `&TxBusy<Q, K>` | the observation, `TxCompleted<Q, K>` |
| `TxChain::detach` | the arena, `TxBusy<Q, K>`, `TxCompleted<Q, K>` | `TxIdle<Q>` and `TxChainIdle<K>`, every frame held again (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`); stuck: `TxDetachStuck`, the busy right back |
| `TxChain::abort` | the arena, `TxBusy<Q, K>` | VALID set: `TxIdle<Q>` and `TxChainIdle<K>`, every frame held again (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`); clear or no edge: the busy right back |
| `TxChain::reclaim` | the arena, `&TxStopReset` before its split, `TxBusy<Q, K>` | `TxIdle<Q>` and `TxChainIdle<K>`, every frame held again (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`, `HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220`) |
| `TxChain::give_back` | `&TxChainIdle<K>`, `TxHeld` | its handle; the proof back where the seat holds no frame of the CPU's, which the chain's own steps exclude |

A proof and a busy right name their chain by its key, claimed once: a
proof or a right of another chain does not build. The reset's release
asks for no pairing: the MAC block's reset ends the chain of every queue,
so a lent seat lies on a chain it ended whichever queue it went on.

A buffer is lent from its entry, which lies eight bytes before the MPDU
wherever the MPDU begins in the buffer (`Arena::lend_at`, the entry's
byte by its index in the buffer): the MPDU's
front is written flush against its body. A frame held after an end stays
laid out for another start. The seats' order is the order on the air: a
hold takes the seat after the last frame held, and a seat given back in
the middle is a hole the links pass over until the seats after it empty. The detach and abort records were taken with chains of one descriptor on
queue 0; the stop and reset with a chain of three, also on queue 0.

## Source and test boundary

SOURCE: `BLOB_LIBPP_ORDINARY_TX_OWNERSHIP_EDGES` in
[the catalog](../../../../../registers/evidence/vendor-libpp.toml) names the
publication, acknowledgement and disable bodies. The operations have no native
compiled vendor comparison and do not establish physical DMA quiescence or
memory-ordering sufficiency on silicon.

The [storage tests](tx_storage/tests.rs) exercise publication authority and
its release. The chain's [tests](transmit/tests.rs) run over the MAC's
registers on a journal, the transmit queues a device model
(`registers::tx::model`). The old backend's MAC ownership tests
(`chips/esp32s31/radio/ieee80211/backend/tests/cases/tx_ownership.rs` at the
tag `legacy-wifi-2026-11-20`) exercised repeated generations, retained payload, stale release
and failed detach.
