# esp32s31-port

The ESP32-S31's Wi-Fi port (`oer-soc-espressif-esp32s31-drivers-radio-ieee80211`) with the data
engine over it, driven by the runtime's pump (`oer_protocols_ieee80211_runtime::data`). The scenario is
[`wifi-port`](../../scenarios/wifi-port/README.md), the service `oer-hil-services-wifi-port`.

Built with `access-point` the board is an access point with places for four clients, with `both` a
station of one network and the access point of another on one radio, without either a
station (`src/role.rs`): a station's frames go to the DS, and no station takes such a frame, so a frame
each way needs both roles. What the host asks of an interface is written once (`src/role/commands.rs`)
and expanded over the station's and the access point's part of the engine. Of a radio that is both, peer
zero is its own access point and its clients come behind it. There is no controller: the host's commands link the peers and give the keys.
Of a station's controller there is one thing: it asks for an agreement for what it sends when the host says so, reads the
answer by the product's own session (`TxBlockAckSession`), and ends the agreement when its access point sends a DELBA.

## The levels

| Level | What runs |
|---|---|
| the application's | three roots: the radio's session, whole, the console with its commands, and the one that ends the program |
| the radio's | one task: the engine and the port, each built once in its place, and the ring's server within the port |
| above it | the MAC's handler, which latches and pends; the timer's handler |

The ring is served by the port's own task (`TaskServer`), the simpler of the two servers: each entry
of the task serves the ring and then the port. Its deadline is the ring's 32 buffers, and no work of
the task between two waits comes near it.

## Beside the engine

`src/ends.rs`: a network on the engine's own task, which writes a frame into each buffer it is granted
and reads each received one where it is lent; one rate at a time, which the host names, with one transmission a frame, or four
behind an RTS, and at HT aggregates where there is an agreement.

## What is counted

The MAC's handler is the port's own over events that the probe counts as they are read
(`image.rs`): each sample with a chain's end adds one. A run's chains go one behind another from one
hardware queue, so a chain settled behind its own interrupt when the handler had counted as many ends
as there were chains. The product holds no counter for it.

The start and the stop of the PHY and the MAC beside the port are the pair probes' stand-in
(`../esp32s31-case-c-sender/src/radio.rs`), until the port has its own.

## How it ends

The host may ask the program to end behind so many frames more: the radio's level counts them, and
a third root of the application's level restarts the chip or traps, 50 ms behind the answer. The
radio is told nothing. A start answers how it found the modem's clocks, read before anything of its
own touches the radio.

## Memory

Every place is taken by a right of the program, the DMA memory among them, all before the
radio's level starts. The engine lies in a `Ground`, since its type names an
installation. The receive ring is the product's: 32 descriptors and 24 buffers
beside them, 1 664 octets each.
