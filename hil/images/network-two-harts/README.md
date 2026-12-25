# HIL network image on two harts

[`hil-network`](../network/README.md) with its network on hart 1. It is a start alone: the
cable, the port, the network's places, its users and the services are the library of that
package, which its own start uses on one hart. An image's harts are a word of its manifest,
so the two are two packages.

| Hart | Future | What runs |
| --- | --- | --- |
| 0 | the console | the Ethernet service's frames go into the cable, and come from it |
| 0 | the end | waits for hart 1's run and ends the image by its reason |
| 1 | the network | the network's service, over its end of the cable |
| 1 | its users | the echoes, and who answers what the network counted |

The service and its users cannot be parted, as what lies between them is for one executor.
The network is made on hart 1, from its place and its right, and never leaves it. What
crosses is what hart 1 is lent for its run (`Errand`: its half of the cable, the half of the
channel that asks for the counts, the rights and its alarm) and, when the network has ended,
the reason in its place. The cable, that channel and the errand are written by both harts and
lie in the SRAM.

The image does not ask by itself whether hart 1 lives: its host does, by a question of what
the network counted that is answered there, and the scenario fails without the answer.

`cargo fw build hil-network-two-harts` builds it; the
[scenario](../../scenarios/network-two-harts/README.md)'s harness builds and flashes it.
