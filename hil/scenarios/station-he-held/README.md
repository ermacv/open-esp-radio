# HIL scenario: a station with HE, the router held

[`hil-station-he`](../../images/station-he/README.md) in the router's network, to answer why the router sends to it as it
does: a loss at a rate is told from the router's choice of the rate. Its library is that of
[`station`](../station/README.md).

**It judges nothing but the link**, which never falls, so it is run by hand and is no part of a walk of what has to pass.

In one join each, forth and back, this host offers 120 Mbit/s for ten seconds a row, more than the air carries, and the
laptop hears at what level and by which rates the frames go. Beside each row stand the frames that the router sent again,
the level at which it hears the station, and how busy the channel and the hart were.

| Case | Its rows |
| --- | --- |
| `he-held` | the router's own choice; HE-MCS 5, 7, 8 and 9 held; 9 with 1.6 and with 3.2 us of guard interval |
| `ht-held` | its own choice; HT MCS 7 held |
| `he-less-power` | its own choice, HE-MCS 7 and 9 held; the same at 9 dBm at the most, and at 1 |

By `HoldRate` and `LimitPower` of the [router](../../../lab/router/README.md), which gives both back behind each row.

```console
cargo hil run station-he-held --board <id> --features dut=speed
```
