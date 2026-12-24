# The order of a receive list

A walker that writes descriptors by their links and stops at a zero link
(the ESP32-S31's Wi-Fi receive DMA is one) leaves its driver a list to keep
in ring order. This crate decides that order, over a `Port` of the chip
HAL's atoms, and nothing about what is done with a frame:

- which units the walker completed since the last service, single or chain,
  from one cursor read (`Walk`);
- the unit at `LAST` with `NEXT` zero is given only after a doorbell sent the
  walker on, and waits while `LAST` is still the tail;
- the tail re-armed descriptors are linked behind, and the doorbell after a
  service, rung again when the walker stayed with `NEXT` zero short of it;
- what the walker must not do (a length it must not write, a doorbell it does
  not take, a `LAST` or a `NEXT` outside the list), answered by the walk's end to
  its caller (`Anomaly`), of two the first seen; the walk offers nothing after
  one. A zero `LAST` is lawful until a service has read `LAST` at a descriptor of
  the publication (`HW_RST_WIFIMAC_AFTER_STOP_20261119`), and an anomaly after it.

The cursor is two reads, `LAST` and then `NEXT`, so the two may be of two moments.
Where one chain can fill the walker's whole list it may end between them: `LAST`
one before `start` with `NEXT` zero reads as `N` completed. With a descriptor held
the walker's list has `N − 1`, so nothing is taken as completed, and the service
that the chain's completion pends reads the pair of one moment.

A single unit's exchange for a spare is a value: `SingleUnit::exchange`
answers, changing nothing, with the proof the HAL's rebind atom takes
(`Exchangeable`) or with what blocks it (`RebindBlocked`). A chain's join is
one too: `ChainUnit::fit::<L>` answers with the proof whose join into a place
of `L` bytes cannot refuse, or with what refuses (`CopyRefused`), the unit
back. A chain is joined from its unit's first octet, its header included, so a
joined unit is read as a rebound one is. The order's walk implements the walk of `oer-soc-espressif-family-radio-ieee80211-receive-keeper`,
which decides what is done with each unit.

The state between services has three parts, `start`, the tail and what the walker
has shown since the publication (`ReceiveList`), held by the ring in its place. The crate is sans-IO: no `unsafe`, no panic path. Its
tests drive a walker that follows links by the recorded facts
(`src/model.rs`), never a script of cursor values.

## The zero link is the list's fence

The walker follows links and writes over a descriptor whose word reads
completed: a ring closed by a link from its last descriptor to its first is
written round over frames not yet served (`HW_RX_CLOSED_RING_LAPS_20261129`).
So the list is not closed. What stops the walker is the zero link of its
tail, and that is what makes the release proofs of the HAL's atoms true.

## One descriptor held back

Of the ring's `N` descriptors the walker's list has `N − 1`; one, armed, is
held by the order and linked by none. Its place is a fact of the two
positions: it is `tail + 1`, held exactly when `start` is `tail + 2`.

- **A unit consumed** (rebound, joined, discarded), `first..last`: everything
  from `tail + 1` to `last − 1` is linked behind the tail in ring order, the
  held descriptor first when there is one; `last` is then held. One rule for
  a single and a chain.
- **The unit at `LAST` with `NEXT` zero:** when something is linked behind
  `LAST`, the doorbell until the walker has left; when `LAST` is the tail,
  the held descriptor is appended behind it first
  (`HW_RX_EXHAUSTED_TAIL_APPEND_EXIT_20261119`).

So the walker never stands at a zero link with a consumable unit and nothing
to append. One chain over the walker's whole list, its last the tail
(`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`), is an ordinary unit: the held
descriptor is appended, the walker leaves, the chain is joined or discarded.
A frame longer than what is armed ahead of it is not stored
(`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`): the order has nothing to do. An
addressed frame is not written into the tail; a frame nobody acknowledges is,
when it ends there (`HW_RX_TAIL_BOUNDARY_20261129`). The relation of the ring
and the image's longest unit is `(N − 2) × BUFFER_BYTES ≥ LONGEST`, both
counted from the first octet of a buffer and of a unit.
