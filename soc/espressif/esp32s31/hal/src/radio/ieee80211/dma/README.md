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

## The receive ring

The ring, its start and its stop, and the states of the MAC they are made over are the
MAC's unit's ([its page](../../../../../../../../ip/espressif/wifi-mac/block/README.md)).
The HAL's `OpenMac::publish_ring` and `ResetMac::release_ring` lend it the MAC.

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
