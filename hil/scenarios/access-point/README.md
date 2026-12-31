# HIL scenario: an access point of ours and the router on it

One board runs [`hil-access-point`](../../images/access-point/README.md), which serves a network on channel 13, 20 MHz wide,
whose name and password are drawn for each case and are neither printed nor kept. The stand's router joins it as a station,
leases an address of the device, and carries over its radio what this host sends to the access point.

| Case | What is checked |
| --- | --- |
| `wpa2` | The router joins by a pre-shared key and leases the first address of the device's network. The access point says that one client is on it and how it is protected. 9 of 10 pings and 9 of 10 datagrams of this host come back, 64 KiB go over TCP and come back whole, and no frame that the MAC acknowledged was lost for want of room. The router leaves, having joined once, and the access point says that nobody is on it |
| `wpa3` | The same by SAE, with management frames protected |
| `again` | The network ends with the router on it, and nobody is on a network that ended; it comes again, and the router comes back by itself. Then the radio ends with a client on it and starts again, three times. The pings come back each time |
| `ten-seconds` | Datagrams for ten seconds: 10 Mbit/s to the device, then as many as the device sends, then more than the link carries to it. No frame that the MAC acknowledged was lost for want of room. How many go and come is told |

`cargo hil run access-point --board <board>` runs it.
