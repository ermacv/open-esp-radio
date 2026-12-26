# HIL network scenario

The host is the other end of the device's Ethernet wire. It has a network core of our own
with a DHCP server and one address to lease, and it talks to the echoes of
[`hil-network`](../../images/network/README.md) over the
[Ethernet service](../../services/ethernet/README.md).

| Case | Passes when |
| --- | --- |
| `leases-an-address` | a device just reset takes the lease, and a datagram comes back from its address |
| `echoes-datagrams` | twenty datagrams of each of 1, 64, 512, 1 024 and 1 472 octets come back as they were |
| `keeps-a-burst` | fourteen datagrams given before any answer is taken come back in their order: five to eight answers are on their way, for the credit there is, and the last of them has its place on the wire until the next look; three fill the rest of the wire, four wait as commands and two in their blocks |
| `answers-pings` | echo requests with 0, 1, 56 and 1 472 octets are answered with the same (RFC 1122, 3.2.2.6) |
| `echoes-a-stream` | 60 000 octets, more than both windows, come back in order over TCP, and both sides end the connection |

Each case measures its round trips, and what the device's network counted meanwhile: its
turns, the frames it built and the cycles of each stage. Times are the wire's more than the
network's: a frame is up to three questions of the console on its way there, and as many events
of a stream on its way back.

The cases and the host are the library of this package, so that the image's tests run them
against the image's own composition in memory, and
[`network-two-harts`](../network-two-harts/README.md) runs them against the image whose
network is on hart 1. That our core is on both ends shows the
composition and not the protocols: those are tested against another implementation in
[the network's model](../../../protocols/network/testing/model/README.md).
