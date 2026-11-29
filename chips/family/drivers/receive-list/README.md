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
- the lengths the walker must not write, and a doorbell it does not take,
  answered by the walk's end to its caller (`Anomaly`); the walk offers
  nothing after one.

A single unit's exchange for a spare is a value: `SingleUnit::exchange`
answers, changing nothing, with the proof the HAL's rebind atom takes
(`Exchangeable`) or with what blocks it (`RebindBlocked`). A chain's join is
one too: `ChainUnit::fit::<L>` answers with the proof whose join into a place
of `L` bytes cannot refuse, or with what refuses (`CopyRefused`), the unit
back. The order's walk implements the walk of `oer-portable-receive-keeper`,
which decides what is done with each unit.

The state between services is two positions (`ReceiveList`), held by the
ring in its place. The crate is sans-IO: no `unsafe`, no panic path. Its
tests drive a walker that follows links by the recorded facts
(`src/model.rs`), never a script of cursor values.

## The zero link is the list's fence

The walker follows links and writes over a descriptor whose word reads
completed: a ring closed by a link from its last descriptor to its first is
written round over frames not yet served (`HW_RX_CLOSED_RING_LAPS_20261129`).
So the list is not closed. What stops the walker is the zero link of its
tail, and that is what makes the release proofs of the HAL's atoms true.

What reaches the zero link:

- **A frame longer than what is armed ahead of it** is not stored: the list,
  the cursor and the words stay as they were, and an addressed one is not
  acknowledged (`HW_RX_UNFIT_FRAME_LEAVES_LIST_20261129`). The order has
  nothing to do.
- **An addressed frame** is not written into the tail; **a frame nobody
  acknowledges** is, when it ends there (`HW_RX_TAIL_BOUNDARY_20261129`).
- **One chain over the whole list**, its last descriptor the tail, leaves the
  walker standing at the zero link with nothing that can be linked behind it,
  and receive stops (`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`). The order
  recognises it from one cursor read (`WholeList`) and offers it as any chain.
  Its consumption, a join or a discard, is the list published anew in place:
  every descriptor re-armed with its own buffer, linked as published, the
  walker's start written to the head, the doorbell (`Port::republish`,
  `HW_RX_REPUBLISHED_RESTARTS_20261129`). No buffer leaves the list, and the
  order's state is the publication's again.

