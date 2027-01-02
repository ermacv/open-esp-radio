# HIL station image

A Wi-Fi station of the program's own: the radio, the network behind it and the console that commands both. It
depends on [`oer`](../../../oer/README.md) with the features `console` and `station`.

| Future of hart 0 | What runs |
| --- | --- |
| the radio's session, its controller, the curve's engine | the station's, as [`oer`](../../../oer/README.md) gives them |
| the network | its service over the station's port: a lease by DHCP, an echo over UDP and one over TCP, both on port 7. The socket of UDP has 64 datagrams, two chains |
| the standing | what the station and the network say of themselves, kept for the console |
| the console | the [station service](../../services/station/README.md): the host names the network, connects, disconnects, ends the radio and reads; and the [link service](../../services/link/README.md), its measurements |

The network, its echoes and the measurements are the [library's](../../echo/README.md).

The data's level runs beside them, below the interrupt handlers.

`start.rs` alone names the chip. It has three functions: `start` makes everything and places it; `runs` and
`users` hold the futures in their frames for good, the radio's and its users'.

`start_with` is the same start with one service more (`services::Extra`), for a probe over this image; the images have none.

It joins at 40 MHz where the network has them, and asks for a window of 32 frames.

With the feature `speed` the image counts the chains that the station sent, keeps the account of hart 0's idle time
and serves the [sampler](../../services/profile/README.md): for the figures of speed. Without it nothing of that is in
the image.

With the feature `names` a program of its asks for names by a `Resolver`, and the host what it found; and the station is found
itself as `oer-echo.local`, with its echo over UDP, and finds other hosts and echoes so
([the service](../../services/names/src/lib.rs)). The images that are measured have none of that code.

With the feature `groups` its echo over UDP hears three groups of hosts ([the link's service](../../services/link/src/lib.rs) names them).

With the feature `near` it sends nothing above 3 dBm: for the cases with the stand's second router, which lies so close that
at 40 MHz it misses the acknowledgments of a louder station (`src/settings/start.rs` has the figures).

**Its radio's memory is its manifest's choice**: a window and a chain of 32 frames and a ring of 32. The socket of UDP has
two chains, sixteen datagrams at the least, and the pool a chain's blocks more for what comes while it sends. [`hil-station-small`](../station-small/README.md) is the same with four numbers more
modest, and [`hil-station-two-harts`](../station-two-harts/README.md) has its network on hart 1: both stand on this
package's library, which has the start of one hart.

No number of the radio is tuned: they are in `settings.rs`, as an application has them. A connect that comes to
nothing three times is told; the host asks again.

`cargo fw build hil-station` builds it; the scenario's harness builds and flashes it.
