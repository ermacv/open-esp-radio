# HIL scenario: an access point of ours and the stand's clients on it

One board runs [`hil-access-point`](../../images/access-point/README.md), which serves a network on channel 13, 20 MHz wide,
whose name and password are drawn for each case and are neither printed nor kept. The stand's router joins it as a station,
leases an address of the device, and carries over its radio what this host sends to the access point. The laptop, which is
this host, joins by its own radio.

| Case | What is checked |
| --- | --- |
| `wpa2` | The router joins by a pre-shared key and leases the first address of the device's network. The access point says that one client is on it and how it is protected. 9 of 10 pings and 9 of 10 datagrams of this host come back, 64 KiB go over TCP and come back whole, and no frame that the MAC acknowledged was lost for want of room. The router leaves, having joined once, and the access point says that nobody is on it |
| `wpa3` | The same by SAE, with management frames protected |
| `again` | The network ends with the router on it, and nobody is on a network that ended; it comes again, and the router comes back by itself. Then the radio ends with a client on it and starts again, three times. The pings come back each time |
| `twenty-ends` | The radio ends twenty times with the router on it. Each time the router is back by itself, protected as at first, and its pings come back; no end is the radio's own |
| `ten-seconds` | Datagrams for ten seconds: 10 Mbit/s to the device, then as many as the device sends, then more than the link carries to it. No frame that the MAC acknowledged was lost for want of room. How many go and come is told |
| `a-stream-comes` | This host sends a stream by the router for ten seconds, as fast as the device takes it. Every octet comes; the speed is told |
| `echoed` | What the network echoes to the laptop of 20 and of 40 Mbit/s, and a lone datagram's time. Told: the scenario [`station-and-access-point`](../station-and-access-point/README.md) has the same of an image with both roles |
| `the-laptop` | The laptop joins by WPA2 and by WPA3, its management frames protected, is answered as the router is, and leaves. The router listens meanwhile: each message of the access point's that it heard of the handshake was QoS Data. By which TIDs each side answers with BlockAcks is told |
| `two-ways` | A network of WPA2 and WPA3 in one RSN element, and one whose SAE stands in the elements that override it: the laptop joins by each way, and the access point names that one. By the pre-shared key beside overriding elements its management frames are open, and protected else |
| `the-key-of-the-group-s-management` | On a network of WPA2, which offers the protection of management frames and does not ask for it, the laptop joins with that protection and then without. Its own program says that it was given an IGTK the first time, of Key ID 4 or 5, and none the second time |
| `a-wrong-password` | By WPA2 and by WPA3 the laptop tries for 15 s with another password: it is refused, and the access point never names it as a client. With the network's own it joins straight behind that |
| `two-clients` | The router and the laptop at once. The device sends to one for ten seconds as fast as it can, and the other's streams go there and back meanwhile; then the other way about. Neither falls off, no stream breaks, and no frame that the MAC acknowledged was lost for want of room |
| `another-start` | The board is reset under the laptop and serves the same network. The laptop sends on meanwhile, joined by WPA2, by WPA3, and by WPA2 with no protection of its management frames, which the access point says of it; then it sleeps and says nothing until the network is there again. It is told that it has lost its association and is back within ten seconds, having joined twice. How long it slept is told by its own frames, and one that did not sleep judges nothing |
| `a-sleeper` | The device sends the laptop a datagram each half second, alone and beside the router's streams, while the laptop stays awake and then while it sleeps between its frames. One of a series may be lost. How late each came behind the quickest is told. A laptop that did not sleep judges nothing |
| `what-waits` | The laptop sleeps, and the router keeps whole beacons. The device sends a datagram each half second, and then asks everybody for an address that nobody has. Nine of ten of the datagrams that waited went behind a beacon that had the laptop's bit in its TIM, and as many of the questions behind a DTIM beacon that had the group's. A beacon that was cut before its TIM judges nothing, nor does a laptop that slept for less than a quarter of the time |
| `a-farewell` | The network ends with the laptop on it, awake and then asleep, its management frames in the open: the router hears a Disassociation by reason 8 and a Deauthentication by reason 3, each once |
| `the-group-s-key-behind-a-leave` | The device sends to everybody ten times a second. The laptop leaves and is back at once: the router hears that the group's frames go under another Key ID from then on, once, and the laptop hears them from its second join on. Two of a hundred may be lost, for nobody acknowledges them |
| `the-group-s-key-by-time` | Of an image whose group's keys go for ten seconds (`short-group-keys`): for 150 s the device sends to everybody, with the laptop awake and then asleep. The Key ID changes fifteen times, one more or less, as the router hears; the laptop hears what goes, as above, and stays |

`cargo hil run access-point --board <board>` runs it.
