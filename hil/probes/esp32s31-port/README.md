# esp32s31-port

The ESP32-S31's Wi-Fi port (`oer-soc-espressif-esp32s31-drivers-radio-ieee80211`) with the data
engine over it, driven by the runtime's pump (`oer_protocols_ieee80211_runtime::data`). The scenario is
[`wifi-port`](../../scenarios/wifi-port/README.md), the service `oer-hil-services-wifi-port`.

Built with `access-point` the board is an access point with places for 15 clients, of which the host names four at the most, with `both` a
station of one network and the access point of another on one radio, without either a
station (`src/role.rs`): a station's frames go to the DS, and no station takes such a frame, so a frame
each way needs both roles. What the host asks of an interface is written once (`src/role/commands.rs`)
and expanded over the station's and the access point's part of the engine. Of a radio that is both, peer
zero is its own access point and its clients come behind it. There is no controller: the host's commands link the peers and give the keys.

## The levels

| Level | What runs |
|---|---|
| the application's | four roots: the radio's session, whole; the console with its commands; the one that ends the program; and the network of the board's interfaces |
| the radio's | one task: the port's parts, built once in their place, the ring's server among them; and over them one installation behind the other, a port and an engine each |
| above it | the MAC's handler, which latches and pends; the timer's handler |

The ring is served by the port's own task (`server::Serving` of the driver): each entry
of the task serves the ring and then the port. Its deadline is the ring's 32 buffers, and no work of
the task between two waits comes near it.

**A port that asks for its stop has it behind the same pass**, as in the product: whatever the host asked for ends
there, and the radio stops. The probe answers nothing else until the host's `Stop`, which is told that the port was
first (`StoppedBy::Port`); the next `BringUp` is a start like any other.

## Beside the engine

`src/ends.rs`: the radio's end of the bridge to the network
(`oer-protocols-bridges-ieee80211-ethernet`; for `both`, the two interfaces' as one), who is linked, and
one rate and one transmission a frame; no backoff.

`src/network.rs` stands in a network's place at the bridge's other end, a port an interface. It writes
the frames that the host asked for, each into a buffer that it is lent, and reads those that came where
they lie, or in a place of its own where the engine copied one. It answers every buffer, with a frame or
unused: a buffer without an answer holds its category for every peer of the radio. A relay's frames it
keeps, sixteen of a peer at the most, and copies on; it counts the most that waited. The first six wait
where the hardware wrote them, the others in memory of its own, all in the order in which they came.

A command of the host's is asked in parts (`src/owner.rs`): what of it is the radio's and what the
network's (`src/ask.rs`, `network::Order`). The answers are put together on the console's root.

## Away between two beacons

With the feature `naps` a station leaves the air from behind a beacon until ahead of a later one (`Nap`), and RF is closed
meanwhile. Nothing of the product does that yet. The session is then the probe's own (`src/nap.rs`): the product's order over
the product's `Run`, with one question more, which lies beside the channel's of a retune to the same channel. So RF is closed
and woken where the port has its MAC quiet, and the channel is answered behind. Every other build runs the product's session.

## What is counted

The MAC's handler is the port's own over events that the probe counts as they are read
(`image.rs`): each sample with a chain's end adds one. A run's chains go one behind another from one
hardware queue, so a chain settled behind its own interrupt when the handler had counted as many ends
as there were chains. The product holds no counter for it.

The probe starts and stops the radio by the port's contract alone (`RadioPort`), its pump running
meanwhile. It shares with the pair's probes the split of the radio between the session and the
port, and what a cold start asks of the platform (`src/radio.rs`).

## How it ends

The host may ask the program to end behind so many frames more: the network counts them, and
a third root of the application's level restarts the chip or traps, 50 ms behind the answer. The
radio is told nothing. A start answers how it found the modem's clocks, read before anything of its
own touches the radio.

## Memory

Every place is taken by a right of the program, the DMA memory among them, all before the
data's level starts. The engine lies in a `Ground`, since its type names an
installation, and so does what each queue carries; the port's parts name none, and outlive each. So
does everybody beside the engine, made once on the port's task and begun anew by each installation. The
host asks for the next installation of a stopped radio (`Reinstall`): the last is retired and
released, and the next is made over the same memory. It moves a running radio to another channel
(`Move`) by the engine's own gate and the port's retune. A link has the QoS Control field where the
host asks for it (`Join`), and a relay then goes by two queues at once (`Relay`). `MoveUnder` leaves the channel and
comes back while frames of its own wait. The receive ring is the product's: 32 descriptors and 24 buffers
beside them, 1 664 octets each. With `long-aggregates` 67 buffers are
beside them, 72 more send, and an agreement's window is 59 frames: a port has 64 staging places at the most, a
controller holds four units, and the ring has to find one free.
