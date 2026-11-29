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
