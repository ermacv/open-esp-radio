# HIL scenario: a station by night

[`hil-station`](../../images/station/README.md) in the network of the stand's router, 20 MHz wide, linked for 85 minutes:
a word of microseconds wraps behind 71.6. It is a scenario of its own, for it holds the stand longer than any other. The
library is that of [`station`](../station/README.md).

Ten datagrams a second go to the device and come back, in 17 parts of five minutes. The router renews its group key every
30 s, and the device its lease of 15 minutes. The case `eighty-five-minutes` checks:

- behind each part, that the link never fell and that no more than one datagram of a hundred is missing;
- at the end, that the device's clock went past a word of microseconds since the link;
- 64 KiB over TCP and back, whole, and nine of ten pings of the router;
- the radio's end within 5 s, which it has once every buffer is home;
- a second join behind it, with an address and pings.

The harness holds the stacks against their bounds and asks for interrupts that nobody serves, as at the end of every case.
Read out for each part: what was missing and what the radio refused.

```console
cargo hil run station-by-night --board <id>
```
