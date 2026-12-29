# HIL station image on two harts

[`hil-station`](../station/README.md) with its network on hart 1. It is a start alone: the network's places, its users,
the services and the settings are the library of that package, which its own start uses on one hart. An image's harts
are a word of its manifest, so the two are two packages.

| Hart | Future | What runs |
| --- | --- | --- |
| 0 | the radio's session, its controller, the curve's engine | the station's, above them the radio's level |
| 0 | the standing | what the station says of itself, and the network's address, which it asks hart 1 for |
| 0 | the console | the station service |
| 1 | the network | its service over the station's port |
| 1 | its users | the echoes, the datagrams of the speed cases, and who answers for the address |

The network is made on hart 1, from its place and its right, and never leaves it. What crosses is what hart 1 is lent
(`Errand`), the lanes of the bridge between the radio's level and the network, and two exchanges: the host's question
for datagrams and the console's for the address. All of them lie in the SRAM.

The image takes `oer`'s `network-on-hart-1`, so the radio sends what lies there. In `hil-station` it waits for the buffers that the
network is filling, since both have one hart.

With the feature `speed` the answer for datagrams has the idle time of both harts. Its
sampler ticks on hart 0 and tells where hart 1 stands too: the function alone, without its level or its caller.

`cargo fw build hil-station-two-harts` builds it; the
[scenario](../../scenarios/station-two-harts/README.md)'s harness builds and flashes it.
