# HIL scenario: the access point with its network on hart 1

The cases of [`access-point`](../access-point/README.md) on [`hil-access-point-two-harts`](../../images/access-point-two-harts/README.md),
whose network runs on hart 1, and the radio and the console on hart 0. Its clients that have HE are served by it, so the cases run over
HE where those of `access-point` run over HT, and one case more:

| Case | What happens | It fails where |
| --- | --- | --- |
| `by-he` | The laptop joins by WPA3; ten seconds of datagrams go from the device to it and ten from it, as fast as they go. The router listens | by the router's ear the data of either way is not HE SU by BCC but for one frame of a hundred, or has another color than one, of 1 to 63 |

`cargo hil run access-point-two-harts --board <board>` runs it.
