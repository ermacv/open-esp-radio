# HIL station image with the least memory

[`hil-station`](../station/README.md) with other numbers in its manifest: a receive window and a chain of four frames, a
ring of eight. Its socket of UDP has sixteen datagrams, the least that a sender gets. Its start is the library's, on one hart.

It is to join, get its address and carry traffic both ways without losing a frame that it acknowledged. How fast it is
nothing bounds.

`cargo fw build hil-station-small` builds it; the [scenario](../../scenarios/station-small/README.md)'s harness builds
and flashes it.
