# HIL station image

A Wi-Fi station of the program's own: the radio, the network behind it and the console that commands both. It
depends on [`oer`](../../../oer/README.md) with the features `console` and `station`.

| Future of hart 0 | What runs |
| --- | --- |
| the radio's session, its controller, the curve's engine | the station's, as [`oer`](../../../oer/README.md) gives them |
| the network | its service over the station's port: a lease by DHCP, an echo over UDP and one over TCP, both on port 7 |
| the standing | what the station and the network say of themselves, kept for the console |
| the console | the [station service](../../services/station/README.md): the host names the network, connects, disconnects, ends the radio and reads |

The radio's level runs beside them, below the interrupt handlers.

`start.rs` alone names the chip. It has three functions: `start` makes everything and places it; `runs` and
`users` hold the futures in their frames for good, the radio's and its users'.

No number of the radio is tuned: they are in `settings.rs`, as an application has them. A connect that comes to
nothing three times is told; the host asks again.

`cargo fw build hil-station` builds it; the scenario's harness builds and flashes it.
