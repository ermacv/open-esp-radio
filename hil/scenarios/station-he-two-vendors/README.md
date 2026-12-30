# HIL scenario: two stations of the vendor's with HE

The vendor's receiver of UDP ([`wifi-udp-rx-fast-peer`](../../../lab/peers/esp32s31-wifi-udp-rx/README.md)) on two boards in
one network of the router's: whether an access point sends both in one HE MU PPDU, where both say all that the vendor's
station says of itself. Beside [`station-he-two`](../station-he-two/README.md), whose stations are ours, it tells what the
router chooses by a request from what it never does. Its library is that of [`station`](../station/README.md).

**It judges nothing**, so it is run by hand. In one join of each, for ten seconds a row, this host sends to the `dut`
alone, to the `other` alone, and to both, more to each than the air carries, and then the same in the other order. Beside
each row stand the router's own count of its HE PPDUs, those of several users by resource units and by spatial streams, and
how many frames it sent each again. The two receivers are asked nothing meanwhile. `<role>-said` has what the laptop heard of
each request.

The vendor's image is a guest on both boards ([the harness](../../host/harness/README.md#a-guest)), and ESP-IDF has to be on
this computer (`cargo fw idf build wifi-udp-rx-fast-peer`).

```console
cargo hil run station-he-two-vendors --board dut=<id> --board other=<id> --features dut=speed --features other=speed
```
