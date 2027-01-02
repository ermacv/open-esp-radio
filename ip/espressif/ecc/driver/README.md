# Espressif's curve engine

`oer-ip-espressif-ecc-driver` runs the operations of
`oer_portable_crypto_contracts_engine::curve` on the ECC accelerator (`../block`). It names no
chip.

```text
EccCurve::new(accelerator, supply, waits, counter)   on; its destructor: off
    .start(operation) -> Running      the acceptance point: refuses nothing
        .ended().await -> Completion  or its destructor: stopped and erased
```

| Operation | Runs as | Its end |
|---|---|---|
| a product, in the constant-time mode | one calculation | the interrupt |
| a check, a sum | one calculation | the interrupt |
| a map, a decompression | the contract's procedures: 286 and 268 multiplications modulo p in 37 and 35 turns | each multiplication's by its raw status, in up to five looks of 20 us |

- **What it is given.** The accelerator, lent, and its `Supply`: the interface
  by which the block asks its chip for the memories' power, the gate, the reset's
  line and the clock's rate. On the S31 it is the root's `EccSupply`, over ECC's view of the
  crypto clocks and the power of its memories, so the clocks do not change while the
  engine is on, and off and on again is as the first time.
- **The accelerator holds the right to its handler** (`Ecc<P, L: Right>`), the
  composition's `EccRight` over the line the image's table gave: one without it
  makes no engine. The line is open as long as a calculation that raises runs.
- **What it waits with** is `Waits`, one port of its executor: the
  word of the interrupt's handler or the limit's end, and the turn it gives the executor's other
  tasks after each turn of a procedure. The composition's `EccWaits` is
  the form for an executor, on a `WakingLatch`. A level between the handlers
  and the application would need its own; none has this engine.
- **The limit** of a calculation that raises the interrupt is 10 million steps
  of the block's clock, 42 ms from 240 MHz and 250 ms from 40 MHz, and that of a multiplication
  modulo p 100 us. Each is about twice the longest that was measured, at the highest level by which
  a chip may protect this clock (on one board at one temperature); the driver does not ask for the
  level. The multiplication was measured from 40 MHz up, and a chip that says it runs
  the block slower does not build. A turn of eight multiplications then holds its executor for
  0.4 ms from the crystal at that level, 0.14 ms without a protection, and 0.8 ms at the limit.
- **A product's time tells a little of its scalar**, in the constant-time mode too: up to some 3 us of 7.4 ms
  from 240 MHz, the same each time for the same scalar (`HW730_S31_ECC_SCALARS_20261228`). It told nothing of the
  point, of 76 that were tried (`HW730_S31_ECC_POINTS_20261228`). So an asker does not multiply again and again by one
  secret scalar where somebody can time it.
- **The mode is not for a signature by ECDSA** as it stands. A number drawn for one signature is no help there: a few
  known bits of the numbers of many signatures give the key away. SAE has no such relation between its numbers and what lasts.
- **A stop** ends the one operation. Its asker sees `EngineStopped`; what the
  block showed is the driver's record (`EccCurve::last_stop`), and the next
  operation begins as the first did.
- **Every way out** of an operation closes the handler's line, turns the
  interrupt off and clears it, resets the block by its clock's word, as
  nothing else ends a calculation, and writes zero into every memory: the
  reset leaves the scalar.

## Times

On the board `s31-c`, an ESP32-S31 at 320 MHz, 64 of each, from before the start to after the end on
the awaiting task, in microseconds (`cargo hil run ecc-facts --case driver`,
2026-12-25):

| | From the reference | From the crystal |
|---|---|---|
| product | 7 503 | 44 737 |
| check | 58 | 154 |
| sum | 629 | 3 422 |
| map | 7 099 | 12 274 |
| decompression | 6 486 | 11 347 |

A turn of a procedure holds its task for some 0.19 ms from the reference and
0.33 ms from the crystal, the map's time over its turns. The block's own part
of a map is 1.0 ms from the reference; the rest is the hart's: the numbers'
loads and conversions and the field's arithmetic on octets.

## Tests

The driver runs over a journal of register accesses, answered by the unit's
model behind a plain supply: every answer beside
the software engine's (`portable/crypto/software/curve`), from both sources; an
operation let go at several places; a block that never ends; an interrupt that
does not run; and the engine off and on again. The handler of the tests runs
only while its line is open.
