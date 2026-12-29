# HIL scenario: a station in the router's network

One board runs [`hil-station`](../../images/station/README.md). The stand's router serves a network of 802.11n,
20 MHz wide, whose name and passphrase are drawn for each case and are neither printed nor kept. The laptop
listens on the channel where a handshake is to be seen, and this host sends its stream and its datagrams by the
router.

| Case | What is checked |
| --- | --- |
| `wpa2` | A wrong password ends as one: a failed handshake, or the access point's farewell with reason 2 or 15. The right one links, by a pre-shared key, with management frames protected. The ear heard an open handshake |
| `wpa3` | The same by SAE, whose wrong password ends the SAE exchange |
| `traffic` | An address; 9 of 10 pings of the router and 9 of 10 datagrams of this host come back; 64 KiB go over TCP and come back whole |
| `again` | A disconnect and a connect give the same link, and the same behind the radio's end and its second start, with the same address |
| `five-minutes` | The router renews its group key every 30 s, which a station has to answer to keep its link. Ten datagrams a second go to the device and come back: the link never falls, no more than 30 of 3 000 are missing, and at the end the radio is down within 5 s, which it is once every buffer is home |
| `protected-beacons` | The laptop serves a network of WPA3 that protects its beacons and renews their key every 30 s, and pings the device 100 times, once a second: 95 come back, the link never falls, and at the end the beacons verify by the network's key. The network has its name in Message 3, and the router hears that the station's request asks for it. Read out: how often that changed, for the laptop signs with a key that it gave nobody until its first renewal |

Read out and not judged: how long a secret takes, the time from the link to the first lease, the round trips, and what the radio
refused of what it received, by reason, with what it lost for want of room at the network. A frame that cannot be
lent (an A-MSDU over several buffers, an MSDU of fragments) is copied into one of the network's four places, and
is lost where fewer are free than it has MSDUs.

The laptop's ear shows that a frame was sent, and never that none was: a handshake that it missed leaves the case
incomplete.

```console
cargo hil run station --board <id>
```
