# Wi-Fi on the ESP32-S31, put together

A radio with one role, a station or an access point: the port of the chip's MAC under the protocol's
[runtime](../../../../protocols/ieee80211/runtime/README.md), with the memory that both have, the way from
one to the other and the network's port behind the
[bridge](../../../../protocols/bridges/ieee80211-ethernet/README.md). An application takes it by the
capability `station` or `access-point` of [`oer`](../../../../oer/README.md); this package names neither an application nor a
line of an interrupt.

## The tasks

| Task | Level | What it does |
| --- | --- | --- |
| `data_level` | the data's own, below the handlers | one installation of the port behind the other: the MAC's end, the lanes to the network, the frames of the role |
| `Session::run` | the application's | the PHY, the temperature sensor's use, Wi-Fi's power and clocks: all of it off until the port asks for its MAC |
| `Controller::run` | the application's | the role's machine: a station's joins, or an access point's clients; its policy, the answers to the application's handles of the role (`Handles`) and of the radio (`Radio`), and the secret of a network made of its password (`Asker`), by 16 rounds of a pre-shared key a turn |
| `curve` | the application's | the engine of P-256 that SAE asks, a handshake before a password's token |

`place` makes all of them of the image's places, once, and touches no register. Each of the image's sources
has its row in the [interrupt table](../interrupt-table/README.md), which this package knows as `Table`: how
the data's level is told, and the closed line of the MAC's handler.

## What the roles share

| Module | Holds |
| --- | --- |
| `memory`, `numbers` | what follows from the image's choice of its radio's memory, whoever uses it, and `Table` |
| `parts`, `session` | what the start has of the chip, the radio's session, and who asks the curve's engine. `Settings`: the numbers of the radio, said once, and those of its role or of each (`Numbers`) |
| `port` | the radio of a role over its numbers, which are constant parameters: the types of the port, the way to the network, the laying of all of it, and what the data's level begins with. `radio_of_a_role!` has what no parameter says: a role's statics, the names of those types over its numbers, and the data's level |
| `station` | what is a station's alone: its numbers in one call of that macro, its engine and its machine's places, the application's settings, the task of its controller |
| `access_point` (`access-point`) | the same of an access point: its clients, and what it announces, one constant made of what the port does |
| `station_and_access_point` (`station-and-access-point`) | both on one radio: one engine and one task of both controllers, and a bridge, a network and a port of each. Our network is on the channel of the station's link, so the station's scan visits channels that an access point may serve on alone (`scanned`). The two addresses are made of the factory's one and differ by that (`TwoAddresses`) |

The data's level is the macro's because the type of its engine has the brand of an installation, which begins and ends in it.

## An installation

The port, the engine of data and the machine of the radio live from one start of the role to its end. Making
them reads and writes no register, so the next one is made while the PHY and the MAC's clocks of the last one
are still taken down: a register is reached only behind the MAC, which the session lends once that is over.

## Memory

| What | Where it lies |
| --- | --- |
| the buffers of 1 664 octets and the two tables of descriptors | in the window of the DMA (`arena!`, `dma_static!`) |
| the order of the ring, the staging places, what lies between the ring's server and the port, the port's parts, the lanes of the bridge to the network, the way home of a received unit | uncached (`uncached_static!`): `Uncached`, from the table, and `Lent` |
| the engine, the frames on the air, the role's machine, the lanes of its controller | the image's one static of `Places` |

**The image chooses how much of it there is**, and the highest format of the radio, in its manifest
([`build/image/radio`](../../../../build/image/radio/src/lib.rs)), which this package's recipe renders as
constants. There is no other value for an image that names none: it does not build.

| Number | What follows |
| --- | --- |
| `receive-window` | a staging place for each frame of it, for each unit that the network and the controller hold, and one; at 1 the station has no receive agreement |
| `longest-chain` | the transmit side's buffers: a chain on the air, and one frame each of the engine and of the station, or three of an access point's engine and four of its controller; what the network fills at once, a chain and four; at 1 it sends no aggregate |
| `gathers` | `beside-the-air`, the buffers of a second chain, gathered while the first is on the air; `behind-the-air`, none |
| `ring` | the descriptors, each with its buffer, and with the window how many units come for one interrupt |
| `highest-format` | `ht`, or `he`: with it the station is an HE one at 20 MHz, says so and asks for HE first. **No image but the stand's says `he`** until a run has shown what an HE station owes |
| `units-over-buffers` | the places where a received A-MSDU over several buffers is joined, 4 992 octets each of the memory behind the cache: the network has all but one, so two at the least |
| `clients` | an access point's places for its clients, fifteen at the most: a link, a pair of keys, a lane and a row of its table each. An image of a station names none |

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
(`engine_octets`, `Parts`).

## How long each queue lasts

What the air feeds is bounded by time: a queue lasts as long as its places take to fill at the full rate, and that is
held against the longest time in which nobody takes from it. A full frame of 1 500 octets at HT40, 150 Mbit/s, is
82 us on the air, one with a datagram of 64 octets some 8 us. Of the set 32, 32, 32, worked out:

| Queue | Places | Full frames | Short ones | What its full place answers |
| --- | ---: | ---: | ---: | --- |
| the ring | 32 | 2.6 ms | 0.26 ms | the MAC acknowledges nothing and the sender repeats; the last buffer it keeps for a management frame (`HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230`) |
| the staging places | 45 | 3.7 ms | 0.36 ms | the ring is not read until nobody waits for the network; what waited for 20 ms is refused as late, and counted |
| the units that the network holds | 8 | 0.7 ms | 0.06 ms | the frame is copied into one of the network's four places, or waits where it is staged |
| the units that the controller holds | 4 | | | the frame is dropped and counted; the MAC has acknowledged it |

A ring of 8 lasts 0.66 and 0.06 ms. Each staging place has a buffer beside the ring's, so what the network holds takes
none from the ring.

**What holds a level off**, and for how long:

| Level | Held off by | How long |
| --- | --- | --- |
| the MAC's handler | nothing but the sampler of an image of the class `profile` | |
| the data's | the handlers above it, some 200 instructions; nothing raises its threshold. A frame that comes as a pass begins waits for its end | a pass of the heaviest kind is 1.2 to 1.5 ms on one hart in the mean, 35 units and the holes among them; 0.9 ms was the longest on two harts |
| the application's | the data's level and the handlers | as long as they run: under more than one hart can take, most of the time |

- **With full frames the ring bears it**, by some two times: the MAC lacked no buffer.
- **With short ones it does not.** One pass took up to 3.0 ms, and the MAC lacked a buffer 2 to 30 times in ten
  seconds. No frame is lost by it, for none of them was acknowledged. No ring that fits would bear it: what
  bounds it is the hart.

`HW_S31_DATA_LEVEL_PASS_20261231`. How long the set 4, 4, 8 is not looked after at full speed was not measured.

## An access point

| | |
| --- | --- |
| Exchanges of SAE at once | four |
| Receive agreements | the eight of the MAC's bank for access points. A client has two at the most, one of them of TID 0 alone; one of another TID is given only while more than four are free |
| A client's first data | waits 60 ms for its link at the most: three of the longest turns of the application's level, whose controller reads Message 4 |
| Its address | the access point's of the chip's two, the factory's made local |
| Its formats | the image's `highest-format`, as a station's; what it announces is of HT |

What it announces and the channels that it may be on are made with one constant (`ADVERTISEMENT`), and a channel that the
country or the chip has not does not build (`serving`).

## What it does not do

- HE: the port's set is HT at 20 and 40 MHz (`Caps`).
- A frame that is not lent to the network is copied on the data's level into one of four places of the
  network's: an A-MSDU joined in the last of the long places, an MSDU of fragments, and any frame while
  the network holds as many units as it is lent. Of an A-MSDU of more MSDUs than places are free the rest
  follows as they come back, and what of it did not go in 20 ms is lost.
