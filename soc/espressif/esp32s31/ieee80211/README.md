# Wi-Fi on the ESP32-S31, put together

A radio with one station: the port of the chip's MAC under the protocol's
[runtime](../../../../protocols/ieee80211/runtime/README.md), with the memory that both have, the way from
one to the other and the network's port behind the
[bridge](../../../../protocols/bridges/ieee80211-ethernet/README.md). An application takes it by the
capability `station` of [`oer`](../../../../oer/README.md); this package names neither an application nor a
line of an interrupt.

## The tasks

| Task | Level | What it does |
| --- | --- | --- |
| `radio_level` | the radio's own, below the handlers | one installation of the port behind the other: the MAC's end, the lanes to the network, the frames of the station |
| `Session::run` | the application's | the PHY, the temperature sensor's use, Wi-Fi's power and clocks: all of it off until the port asks for its MAC |
| `Controller::run` | the application's | the station's machine, its joins and its policy, the answers to what the application asks (`Asks`), and the secret of a network made of its password (`Asker`), by 16 rounds of a pre-shared key a turn |
| `curve` | the application's | the engine of P-256 that SAE asks, a handshake before a password's token |

`place` makes all of them of the image's places, once, and touches no register. Each of the image's sources
has its row in the [interrupt table](../interrupt-table/README.md), which this package knows as `Table`: how
the radio's level is told, and the closed line of the MAC's handler.

## An installation

The port, the engine of data and the machine of the radio live from one start of the station to its end. Making
them reads and writes no register, so the next one is made while the PHY and the MAC's clocks of the last one
are still taken down: a register is reached only behind the MAC, which the session lends once that is over.

## Memory

| What | Where it lies |
| --- | --- |
| the buffers of 1 664 octets and the two tables of descriptors | in the window of the DMA (`arena!`, `dma_static!`) |
| the order of the ring, the staging places, what lies between the ring's server and the port, the port's parts, the lanes of the bridge to the network, the way home of a received unit | uncached (`uncached_static!`): `Uncached`, from the table, and `Lent` |
| the engine, the frames on the air, the station's machine, the lanes of its controller | the image's one static of `Places` |

**The image chooses how much of it there is**, and the highest format of the radio, in its manifest
([`build/image/radio`](../../../../build/image/radio/src/lib.rs)), which this package's recipe renders as
constants. There is no other value for an image that names none: it does not build.

| Number | What follows |
| --- | --- |
| `receive-window` | a staging place for each frame of it, for each unit that the network and the controller hold, and one; at 1 the station has no receive agreement |
| `longest-chain` | the transmit side's buffers: a chain on the air, and one frame each of the engine and of the station; what the network fills at once, a chain and four; at 1 it sends no aggregate |
| `gathers` | `beside-the-air`, the buffers of a second chain, gathered while the first is on the air; `behind-the-air`, none |
| `ring` | the descriptors, each with its buffer, and with the window how many units come for one interrupt |
| `highest-format` | `ht`, or `he`: with it the station is an HE one at 20 MHz, says so and asks for HE first. **No image but the stand's says `he`** until a run has shown what an HE station owes |
| `units-over-buffers` | the places where a received A-MSDU over several buffers is joined, 4 992 octets each of the memory behind the cache: the network has all but one, so two at the least |

The network holds as many units as come for one interrupt, four at the least, and the controller four. The
receive side has three spares beside the ring's buffers and the staging places. A set that cannot work does
not compile, with a text that says what is short.

**Sets that ran**, each `beside-the-air`. Another one builds as well, and nothing is known of it until it has run.

| Window, chain, ring | Buffers to receive, to send | Their SRAM | Harts | HT20: sent, received | HT40: sent, received |
| --- | ---: | ---: | ---: | ---: | ---: |
| 32, 32, 32 | 80, 66 | 243 KB | 2 | 63, 58 | 117 to 123, 119 |
| | | | 1 | 64, 59 | 75, 75 |
| 16, 16, 16 | 44, 34 | 130 KB | 2 | 61, 58 | 108, 110 |
| | | | 1 | 62, 58 | 58, 59 |
| 4, 4, 8 | 24, 10 | 57 KB | 1 | 34, 47 | 34, 73 |

Megabits of UDP's text a second, datagrams of 1 472 octets for ten seconds, the network behind the station the HIL
image's: channel 13, busy by 1 to 6 % before each, the router heard at -30 to -34 dBm, WPA3
(`HW_S31_STATION_BY_ITS_MEMORY_20261230`). At 10 Mbit/s offered, and with that while the device sent as fast as it
could, no set refused a frame that it had acknowledged. **One hart is slower than the air at HT40** and then refuses what it has no place for,
whatever the set.

The two sizes that hang on the image's table, the engine's and the port's, are constants of its own
(`engine_octets`, `parts_octets`).

## What it does not do

- HE: the port's set is HT at 20 and 40 MHz (`Caps`).
- A frame that is not lent to the network is copied on the radio's level into one of four places of the
  network's: an A-MSDU joined in the last of the long places, an MSDU of fragments, and any frame while
  the network holds as many units as it is lent. Of an A-MSDU of more MSDUs than places are free the rest
  follows as they come back, and what of it did not go in 20 ms is lost.
