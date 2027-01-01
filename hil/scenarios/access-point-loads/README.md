# HIL scenario: an access point of ours under load

[`hil-access-point`](../../images/access-point/README.md), built with `speed` so that it says what its hart did, with the stand's
router and laptop on it, each or both. Its library is that of [`access-point`](../access-point/README.md). Each way is measured
for ten seconds with datagrams of 1 472 octets, and the figures are told, not judged; no frame that the MAC acknowledged may be
lost for want of room, and nobody may fall off.

| Case | What is told |
| --- | --- |
| `one-client` | The laptop alone on the network, then the router alone, each both ways |
| `a-silent-second` | The router both ways beside a laptop that says nothing, awake and then asleep; the laptop beside a silent router |
| `two-at-full-rate` | Each by itself with the other silent; then the device sends to both at once, as fast as each takes it; then both send to it at once, each more than the air carries: each one's speed, the sum, and the chains that the radio made of what it sent. Then to the laptop alone by two halves of the socket's credits, which tells what the halves cost and what the second client |
| `beacons` | How late each beacon goes behind its time, which its own Timestamp says: nobody sends, the device does, the laptop does, and the laptop sends a thousand short datagrams a second by its queue for voice |
| `stops` | Ten ends of the network, each with a start behind it: by turns while the laptop sleeps on it, and while the laptop and the router are somewhere in their joining. Behind them both came back by themselves and are answered |

```console
cargo hil run access-point-loads --board <board> --features dut=speed
```
