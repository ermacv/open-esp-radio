# HIL network image

A network without a radio: its Ethernet frames come from the host over the HIL console. It
is an application of the entry `oer` with the features `console` and `network`, and the
first image with a network.

| Where | What runs |
| --- | --- |
| the application's future | the console: the [Ethernet service](../../services/ethernet/README.md)'s frames go to a `Channel`, and come from it |
| the network's task | the network's service, over `HostPort`, the other end of that channel |
| the group's future | an echo over UDP and one over TCP, both on port 7 (RFC 862), and who answers what the network counted |

`place.rs` holds the network's whole storage as one struct, in one static the boot zeroes,
and makes the network there: 17 blocks of 1 536 octets, one datagram socket, one TCP seat
and one stranger who may wait for it. The address comes by DHCP from the host.

The setup makes the service in the boot and gives its reference to its task once. Nobody
stops this network: its service ends by a fault of its port alone, and that ends the image
with `sdk-network`. The seed of its transaction and sequence numbers is a constant, as its
wire has one host, which is no stranger.

Everything but the boot itself (`entry.rs`) runs in the image's tests too, with the
[scenario](../../scenarios/network/README.md)'s host on the other end of the wire. With the
entry's feature `group` the network, its service and its echoes are on hart 1.

`cargo fw build hil-network` builds it; the scenario's harness builds and flashes it.
