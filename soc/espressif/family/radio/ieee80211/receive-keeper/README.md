# The keeper of a receive walk

What is done with each unit a receive walk offers, where its spares rest, the
queue the units cross on and the long places it lends. The walk is a receive list's
service, given by its order (`Walk` of `oer-ip-espressif-wifi-mac-receive-order`)
over any chip's atoms; the keeper names no chip.

Its policy, unit by unit in the walk's order:

- a single unit is rebound for a spare and its buffer goes down; with no
  spare it is left, and the service stops;
- a chain is joined into a long place, which goes down; a chain longer than
  a place is discarded and counted; with no place it is left, and the
  service stops.

Down goes one sum, `Down`: a rebound buffer with its frame's bytes, or a long
place with the chain's unit from its first octet, its header included, so that
a reader finds the header at the head of both. A long place is lent with its way
home (`Lending`), so whoever read the unit gives it back and is never refused, itself or through the
port's round, which hears of it (`Lent::hand_in`). The queue's ends are `oer-portable-memory-hand-over`'s affine SPSC ends, held in the
keeper's owner's place (`Ends`); their other ends belong to the consumer. Spares have
no order and any number of givers, so they rest in a set (`Spares`,
`oer-portable-memory-dma`'s `HandleSet`), which has room for each: none is refused.

An entry keeps one order, so that nothing is taken before the
step that could still refuse has answered: the slot down reserved; the unit
asked for the proof of its exchange or its fit; the spare or the place
taken; the walk's atom; the send. A service answers what it gave and why it
stopped (`Served`).

The walk's end is not the keeper's: what the hardware must not do is
answered by the order to its caller, after the keeper is done. The crate is
sans-IO: no `unsafe`, no panic path. Its tests run over the order and its
walker that follows links (`oer-ip-espressif-wifi-mac-model`), never a script of units.
