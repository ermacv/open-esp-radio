# HIL scenario: a station with HE

[`hil-station-he`](../../images/station-he/README.md) in the router's networks of WPA3 on channel 13, 20 MHz wide. Its
library is that of [`station`](../station/README.md).

| Case | The network | It is joined with |
| --- | --- | --- |
| `he-basic-0-7` | HE, which demands HE-MCS 0 to 7 of each station | HE |
| `he-basic-0-9` | HE, 0 to 9 | HE |
| `he-basic-0-11` | HE, 0 to 11, which the station has not | HT |
| `ht` | HT | HT |

**That a join was one of HE has three witnesses:** the Association Request, which the laptop hears, with the HE-MCSs and
the powers written down in the scenario octet for octet; the router's program, which holds the station for one of HE; and the rate
of the last frame each way, by the router's radio. That frame may be one of an older format behind the data: then more
than the 72.2 Mbit/s that 20 MHz of HT carry prove HE, and less leaves the case incomplete. The other joins have none of the three. The router's Association
Response is no witness: it has the elements of HE for every station. It is read for the set that the network demands.

Behind the join come a lease, ten pings, ten datagrams there and back, and datagrams of 1 472 octets for ten seconds from
the device and then to it. The link never falls, and no more than one of a hundred of the device's is missing. Read out and
not judged: how fast each way was, at which MCS, and how busy the channel.

**The first sealed frame is the question for a lease**, and its QoS Control field says to an HE access point in its second octet
that the size of the queue is unknown: all ones. A MAC that did not mask that octet for the CCMP (IEEE Std 802.11-2024,
12.5.2.3.3) would link and get no lease, its frames acknowledged. What the router and the device counted by then is read out.

Three cases more are told and not judged but for the link, and answer why the router sends as it does. In one join
each, forth and back, this host offers 120 Mbit/s for ten seconds a row, more than the air carries, and the laptop hears
at what level and by which rates the frames go:

| Case | Its rows |
| --- | --- |
| `he-held` | the router's own choice; HE-MCS 5, 7, 8 and 9 held; 9 with 1.6 and with 3.2 us of guard interval |
| `ht-held` | its own choice; HT MCS 7 held |
| `he-less-power` | its own choice, HE-MCS 7 and 9 held; the same at 9 dBm at the most, and at 1 |

Not here: an access point that has HE-MCS 0 to 7 alone, for `hostapd` takes its own maps from the driver; and the powers
as `hostapd` read them, for it tells them to nobody.

```console
cargo hil run station-he --board <id> --features dut=speed
```
