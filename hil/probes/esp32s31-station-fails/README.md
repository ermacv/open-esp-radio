# The station whose radio is made to fail

The image of [`hil-station`](../../images/station/README.md), by its own start, settings and services, and one service more
([`station-fails`](../../services/station-fails/src/lib.rs)): the host asks for a cause for which the radio asks for its own
stop, and the probe makes it by a write or two (`src/provoke.rs`). Nothing of it is in a product.

| Cause | The write |
| --- | --- |
| `Fatal` | bit 21 into the RAW word of the MAC's first bank, which takes it and raises the line (`HW_WIFIMAC_INTERRUPT_RAW_IS_WRITTEN_20261225`) |
| `Nothing` | the second bank's collision of BSS colors, its enable and its RAW word: it raises the first bank's line, whose STATUS says nothing (`HW_WIFIMAC_SECOND_BANK_RAISES_THE_FIRST_S_SOURCE_20261225`) |
| `Walker` | the links of the descriptor that the walker is at and of the next seven, turned to four descriptors of the probe's own |
| `NoEnd` | 2 in bits 15:14 of `CCA_CONTROL`, by which a chain has no end |
| `Completion` | status 3 into the completion word of the next chain that ends, before the port reads it: no interrupt is taken from the chain's end to the store (`HW_WIFIMAC_TX_COMPLETION_IS_WRITTEN_20270101`) |

What the radio saw is read by the link service's `ReadOwnStops`. The scenario is
[`station-fails`](../../scenarios/station-fails/README.md).
