# HIL scenario: a station with HE beside a phone

[`hil-station-he`](../../images/station-he/README.md) on a board and the stand's [phone](../../../lab/phone/README.md) in
one network of the router's: whether an access point sends both in one HE MU PPDU, where the second is a station that is
not ours. Two boards of ours are [`station-he-two`](../station-he-two/README.md). Its library is that of
[`station`](../station/README.md).

**It judges nothing but the board's link**, which never falls. It is run by hand, and only where the phone is there with its
screen unlocked: it is a person's, who is asked for the time.

In one join of each, for ten seconds a row, this host sends to the board alone, to the phone alone, and to both, more to
each than the air carries, and then the same in the other order. Beside each row stands the router's own count of its HE
PPDUs (`CountSharedPpdus` of the [router](../../../lab/router/README.md)): all of them, those of several users by resource
units and by spatial streams, sent and triggered. The row of the phone alone tells whether the router sends it HE at all.
What came to the phone nobody says; what came to the board, it says itself.

```console
cargo hil run station-he-phone --board dut=<id> --features dut=speed
```
