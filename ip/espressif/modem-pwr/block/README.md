# The modem's power block

`MODEM_PWR` stays up while the modem's other blocks sleep. It has two halves, with a clock and a
reset each: Wi-Fi's timers (the four TSFs, their targets and intervals, the slow clock's
calibration, the sleep's words, the coexistence's priorities) with their interrupt bank, and the
low-power timer, which is Bluetooth's.

`registers` is rendered from the unit's facts (`../facts/`). The unit names no chip: a chip's
register model makes the instance a type, binds the two clocks, the two resets and the two
interrupt outputs, and says which divisions have an owner. No vendor header describes the block.

## Shared TSF snapshot words

`TSF_LOAD_CONTROL` publishes separate station and SoftAP snapshot
selectors, but both domains read the same `SNAPSHOT_LOW/HIGH` pair: one
owner serializes selector assertion, both reads and selector release.
Separate owners for those selectors would not provide independent
snapshots. The SoftAP selector is TSF-1; its sources are in
[`sources.toml`](../facts/sources.toml).

The vendor's pre-transmit beacon buffer contains MAC local time, while a
probe-response buffer initially contains zero. Snapshot publication does
not prove that hardware replaces either timestamp in flight, nor which
timer such a replacement uses. That property requires an on-air check.
