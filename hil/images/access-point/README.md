# HIL access point image

A Wi-Fi access point of the program's own: the radio, the network behind it with its DHCP server, and the console that commands
both. It depends on [`oer`](../../../oer/README.md) with the features `console` and `access-point`.

| Future of hart 0 | What runs |
| --- | --- |
| the radio's session, its controller, the curve's engine | the access point's, as [`oer`](../../../oer/README.md) gives them |
| the network | its service over the access point's port: 10.234.0.1/24, sixteen leases of an hour, an echo over UDP and one over TCP, both on port 7 ([library](../../echo/README.md)) |
| the standing | where the network stands and who is on it, kept for the console |
| the console | the [access point service](../../services/access-point/README.md): the host names the network, has it served and ended, ends the radio and reads; and the [link service](../../services/link/README.md) |

The data's level runs beside them, below the interrupt handlers.

`start.rs` alone names the chip. It has four functions: `start` makes everything and places it; `runs`, `users` and `consoles`
hold the futures in their frames for good, the radio's, the network's and the console's.

With the feature `mdns` it is found as `oer-echo.local`, with its echo over UDP, by multicast DNS.

With the feature `groups` its echo over UDP hears three groups of hosts ([the link's service](../../services/link/src/lib.rs) names them).

With the feature `short-group-keys` the keys of its group go for ten seconds and not for a day, for the cases of their change.

With the feature `speed` a measurement of the link says what hart 0 did meanwhile, by the account of the `cpu-load` class.

Its network is on channel 13, 20 MHz wide, a beacon each 100 time units and a DTIM each second one. It has places for fifteen
clients (`clients` of its manifest) and asks each that can for an agreement of 32 frames. Its radio's memory is that of
[`hil-station`](../station/README.md), and a few buffers of its own frames more.

No number is tuned: they are in `settings.rs` and `network.rs`, as an application has them.

`cargo fw build hil-access-point` builds it; the scenario's harness builds and flashes it.
