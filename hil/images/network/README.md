# HIL network image

A network without a radio: its Ethernet frames come from the host over the HIL console. It
depends on [`oer`](../../../oer/README.md) with the features `console` and `network`, and is
the first image with a network.

Its start (`start.rs`), which alone names the chip, places the network and gives hart 0's
executor three futures:

| Future | What runs |
| --- | --- |
| the network | the network's service, over `HostPort`, one end of the `Cable` |
| its users | an echo over UDP and one over TCP, both on port 7 (RFC 862), and who answers what the network counted. The echo of streams lets a connection go whose peer did nothing for a minute, since the image has one seat |
| the console | the [Ethernet service](../../services/ethernet/README.md)'s frames go into that cable, and come from it |

The cable has four places a way, and the handles of the places cross it: a frame is written
where its reader reads it, and nobody moves one.

`place.rs` holds the network's whole storage as one struct, in one place of the program's
that the boot zeroes, and makes the network there: 17 blocks of 1 536 octets, one datagram
socket, one TCP seat and one stranger who may wait for it. The address comes by DHCP from
the host. Every number of it is compared when the image is built.

Nobody stops this network, and nothing of its port ends it. If its service ended all the same, that
would end the image as its own fault (`network-stopped`). The seed of its transaction and sequence
numbers is a constant, as its wire has one host, which is no stranger.

Everything but the start is the package's library, of which
[`hil-network-two-harts`](../network-two-harts/README.md) is another start: the network on
hart 1. An end of the cable or of the channel is given as a half, which crosses to the hart
that has it and is made an end there. The library runs in the package's tests too, with the
[scenario](../../scenarios/network/README.md)'s host on the other end of the wire.

`cargo fw build hil-network` builds it; the scenario's harness builds and flashes it.
