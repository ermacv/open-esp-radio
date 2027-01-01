# HIL scenario: stations of ours on an access point of ours

One board runs [`hil-access-point-two-harts`](../../images/access-point-two-harts/README.md), whose network has HE. Two others
join it as an application joins any network: one runs [`hil-station-he`](../../images/station-he/README.md), and the other
[`hil-station`](../../images/station/README.md), which has HT alone. The datagrams go from board to board, and this host carries
none. The stand's router listens. The library is that of [`access-point`](../access-point/README.md).

| Case | What is checked |
| --- | --- |
| `ours-by-he` | The station of HE joins by WPA3 and leases an address; ten seconds of datagrams go each way by HE SU in the network's one color |
| `one-of-ht-beside-one-of-he` | Both are on the network: each has its streams alone, both at once, and alone again. The one of HT has no frame of HE either way, the other has HE alone, both have data each way in each row, and none falls off. The speeds are told |

```console
cargo hil run access-point-own-stations --board dut=<id> --board he=<id> --board ht=<id>
```
