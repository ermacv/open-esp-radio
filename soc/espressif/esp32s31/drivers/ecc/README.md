# The S31's curve engine

`oer-soc-espressif-esp32s31-drivers-ecc` runs the operations of
`oer_portable_crypto_contracts_engine::curve` on the ECC accelerator (`ip/espressif/ecc`).

```text
EccCurve::new(accelerator, clock, memories, waits, counter)   on; its destructor: off
    .start(operation) -> Running      the acceptance point: refuses nothing
        .ended().await -> Completion  or its destructor: stopped and erased
```

| Operation | Runs as | Its end |
|---|---|---|
| a product, in the constant-time mode | one calculation | the interrupt |
| a check, a sum | one calculation | the interrupt |
| a map, a decompression | the contract's procedures: 286 and 268 multiplications modulo p in 37 and 35 turns | each multiplication's by its raw status, in a settle of 20 us |

- **What it is lent.** The accelerator, its memories' power, and ECC's view of
  the crypto clocks, which say their source. So the clocks do not change while
  the engine is on, and off and on again is as the first time.
- **What it waits with** is `Waits`, one port of its executor: the time, the
  word of the interrupt's handler, and the turn it gives the executor's other
  tasks after each turn of a procedure. `platform/runtime`'s `EccWaits` is
  the form for an executor, on an `IrqSignal`. A level between the handlers
  and the application would need its own; none has this engine.
- **The limit** of a calculation that raises the interrupt is 15 ms from the
  240 MHz reference and 90 ms from the crystal, twice a product.
- **A stop** ends the one operation. Its asker sees `EngineStopped`; what the
  block showed is the driver's record (`EccCurve::last_stop`), and the next
  operation begins as the first did.
- **Every way out** of an operation resets the block by its clock's word, as
  nothing else ends a calculation, and writes zero into every memory: the
  reset leaves the scalar.

## Times

On `s31-c` at 320 MHz, 64 of each, from before the start to after the end on
the awaiting task, in microseconds (`cargo hil run ecc-facts --case driver`,
2026-12-22):

| | From the reference | From the crystal |
|---|---|---|
| product | 7 517 | 44 749 |
| check | 71 | 162 |
| sum | 642 | 3 434 |
| map | 8 132 | 13 307 |
| decompression | 7 402 | 12 272 |

A turn of a procedure holds its task for some 0.22 ms from the reference and
0.36 ms from the crystal, the map's time over its turns. The block's own part
of a map is 1.0 ms from the reference; the rest is the hart's: the numbers'
loads and conversions and the field's arithmetic on octets.

## Tests

The driver runs over a journal of register accesses, answered by the unit's
model behind its clock's word and its memories' power: every answer beside
the software engine's (`portable/crypto/software/curve`), from both sources; an
operation let go at several places; a block that never ends; an interrupt that
does not run; and the engine off and on again.
