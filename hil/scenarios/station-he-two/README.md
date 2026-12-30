# HIL scenario: two stations with HE

[`hil-station-he`](../../images/station-he/README.md) on two boards in one network of the router's, to answer whether an
access point sends both in one HE MU PPDU, whether it asks them for an uplink by a Trigger, and what a station of ours
receives then. Its library is that of [`station`](../station/README.md).

**It judges nothing but the two links**, which never fall, so it is run by hand.

In one join of each, forth and back, this host sends for ten seconds a row to the `dut` alone, to the `other` alone, and to
both at once, to each more than the air carries, and to the `dut` alone without the router's count, by which one sees
whether the count changes what it counts (`the-router-to-two`). In the other case, `the-two-to-the-router`, the boards
send, as fast as each goes: one alone, the other, both at once, and both while this host sends to both, for a Trigger asks
for what a station has to send. Beside each row stand:

- **the router's own count of its HE PPDUs**, all of them and those of several users by resource units and by spatial
  streams, sent and triggered (`CountSharedPpdus` of the [router](../../../lab/router/README.md));
- what came to each board, and how many frames the router sent each again;
- the data frames to each that the laptop heard, by their rates, and how many of them in an HE MU PPDU. The laptop may be
  deaf to resource units that are not its own: such frames that it did not hear are no word.

```console
cargo hil run station-he-two --board dut=<id> --board other=<id> --features dut=speed --features other=speed
```
