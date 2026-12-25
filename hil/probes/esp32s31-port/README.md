# esp32s31-port

The ESP32-S31's Wi-Fi port (`oer-soc-espressif-esp32s31-drivers-radio-ieee80211`) with nothing above
it: the direct calls of its contract stand where an engine will. The scenario is
[`wifi-port`](../../scenarios/wifi-port/README.md), the service `oer-hil-services-wifi-port`.

## The levels

| Level | What runs |
|---|---|
| the application's | two roots: the radio's session, whole, and the console with its commands |
| the radio's | one task: the port, built once in its place, and the ring's server within it |
| above it | the MAC's handler, which latches and pends; the timer's handler |

The ring is served by the port's own task (`TaskServer`), the simpler of the two servers: each entry
of the task serves the ring and then the port. Its deadline is the ring's 32 buffers, and no work of
the task between two waits comes near it.

## What is counted

The MAC's handler is the port's own over events that the probe counts as they are read
(`image.rs`): each sample with a chain's end adds one. The task compares that count from before the
chain's publication with that at its settling, so the product holds no counter for it. One chain is
on its way at a time.

The start and the stop of the PHY and the MAC beside the port are the pair probes' stand-in
(`../esp32s31-case-c-sender/src/radio.rs`), until the port has its own.

## Memory

Every place is taken by a right of the program (`Place`), the DMA memory by its own claims, all
before the radio's level starts. The receive ring is the product's: 32 descriptors and 24 buffers
beside them, 1 664 octets each.
