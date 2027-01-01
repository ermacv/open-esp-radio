# HIL image of a station and an access point

One board on one radio is a Wi-Fi station and an access point at once. Each has a network of its own: the station joins the one that the host
names it, and the access point serves the other, leases its addresses and is on the channel of the station's link. What the
host has of a role is that role's image's ([`hil-station`](../station/README.md), [`hil-access-point`](../access-point/README.md)): its services,
its commands and its numbers. This image has the two of them together, and the radio's own numbers.

| Hart | Future | What runs |
| --- | --- | --- |
| 0 | the radio's session, both controllers, the curve's engine | above them the data's level |
| 0 | the standings | where the station stands; where our network stands and who is on it |
| 0 | the console | the station service, the access point service and the link service |
| 1 | the networks | the station's, a DHCP client; ours, a DHCP server |
| 1 | their users | the echoes of each |

The radio is one, and so are its handle and the end that makes a network's secret: `Commands` has both and lends them to the command of
either role. `EndRadio` of either service ends both. The link service measures the station's network; our own has its echoes.

`cargo fw build hil-station-and-access-point` builds it; the
[scenario](../../scenarios/station-and-access-point/README.md)'s harness builds and flashes it.
