# HIL scenario: an access point of ours with as many clients as it has places for

[`hil-access-point`](../../images/access-point/README.md) has places for fifteen. The stand's router joins with fifteen clients of
one radio, each with an address of its own on the air and one that the device leases, and this host's datagrams go by whichever it
names. The laptop is the sixteenth. Its library is that of [`access-point`](../access-point/README.md).

| Case | What is checked |
| --- | --- |
| `fifteen` | By WPA2 all fifteen join, and nine of ten datagrams of each come back, all at once. The laptop asks for a place: it is refused with status 17, and nobody falls off. The device sends to all by turns for ten seconds: 8 Mbit/s in all at the least, and no client has less than half of another. All send at once, more than the air carries: each is heard, nobody falls off, and no frame that the MAC acknowledged was lost for want of room. How fast they come is told and not judged: the MAC has eight receive agreements, and how a client without one sends is its own choice. One leaves, and the laptop has its place and is answered, while the others stay. Each of the fifteen joined once |
| `fifteen-by-sae` | By WPA3 all fifteen join and are answered, and the laptop is refused |
| `fifteen-at-held-rates` | All fifteen send at once with the router's rates held, an aggregate at HT MCS 7 and a lone frame at 11 Mb/s: 35 Mbit/s at the least. Where the router did not hold them nothing is judged |

One radio sends for all fifteen, so nothing is said of fifteen that contend for the air.

```console
cargo hil run access-point-crowd --board <board> --features dut=speed
```
