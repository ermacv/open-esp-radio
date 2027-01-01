# HIL link service

What a host asks of a radio of the device whatever its role is. An image mounts it beside its role's own service.

| Request | Answer |
| --- | --- |
| `MoveDatagrams` | numbered datagrams one way over the port of the echo for the time asked, as fast as there are credits, or as many as the host sends: how many, their octets, the highest number, and how long hart 0 waited meanwhile, in an image that keeps the account. Or none, while the program computes and its network takes nothing. The echo rests until then |
| `MoveStream` | the next connection to the port of the echo goes one way: the octets that the peer has or that the device took, and how long it lasted; `NoneCame`; `Cut` |
| `ReadChains` | the chains that the radio sent since the radio began, by length and by end; `NotCounted` in an image that does not |
| `ReadRefused` | the units that the radio refused of what it received, by reason; `NoData` while no data flows |
| `ReadMac` | the MAC's own counters of what it received and did not give; `NoRadio` while none runs |
| `ReadOwnStops` | the stops that the radio's port asked for itself, and what each that watches the hardware saw at the last; told while no radio runs too |

All are commands, one at a time.
