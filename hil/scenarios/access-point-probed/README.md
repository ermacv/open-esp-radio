# HIL scenario: an access point of ours that others ask for

One board runs [`hil-access-point`](../../images/access-point/README.md) and serves the stand's laptop. Another runs the
[port's probe](../../probes/esp32s31-port/README.md) and sends fifty Probe Requests a second for that network's name, as phones
in a crowded room do. The laptop's link is measured both ways, alone and so. Told are the speeds, how many requests were answered
and how late the beacons went, which the router hears. Half of the requests are answered at the least, and nobody falls off.

In the second case the other board sends Data as fast as it can, each frame from another address that nobody has, open and then
sealed. No more than four of them a second are told that they are nobody, nobody else is told so, and the laptop stays.

```console
cargo hil run access-point-probed --board dut=<id> --board asks=<id> --features dut=speed
```
