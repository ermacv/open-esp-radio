# HIL access point image on two harts

[`hil-access-point`](../access-point/README.md) with its network on hart 1, and with HE: its network of 20 MHz serves a client
that has HE by it, where that of one hart is of HT alone. It is a start alone: the services, the settings
and the network's address are the library of that package, which its own start uses on one hart. An image's harts and the
highest format of its radio are words of its manifest, so the two are two packages.

| Hart | Future | What runs |
| --- | --- | --- |
| 0 | the radio's session, its controller, the curve's engine | the access point's, above them the data's level |
| 0 | the standing | where the network stands and who is on it |
| 0 | the console | the access point service and the link service |
| 1 | the network | its service over the access point's port, and its DHCP server |
| 1 | its users | the echoes, and the datagrams and streams that the host asks for |

The network is made on hart 1, from its place and its right, and never leaves it; so are the leases. What crosses is what hart 1
is lent (`Errand`), the lanes of the bridge between the data's level and the network, and the host's two questions of the link.
All of them lie in the SRAM.

`cargo fw build hil-access-point-two-harts` builds it; the
[scenario](../../scenarios/access-point-two-harts/README.md)'s harness builds and flashes it.
