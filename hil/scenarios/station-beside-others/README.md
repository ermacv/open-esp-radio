# HIL scenario: a station beside others

[`hil-station-two-harts`](../../images/station-two-harts/README.md) at 40 MHz in the network of the stand's router, on a
channel that two boards more hold: the probe [`esp32s31-port`](../../probes/esp32s31-port/README.md) as an access point sends
full frames alone, at MCS 0, to one that answers them. The library is that of [`station`](../station/README.md).

| Cases | Where the two are |
| --- | --- |
| `alone-…` | Nowhere: they are silent |
| `primary-40-…`, `primary-70-…` | On the station's primary channel, 20 MHz wide, for 40 and 70 parts of a hundred of the air |
| `secondary-40-…`, `secondary-70-…` | The same on its secondary, channel 9 |
| `wide-40-…`, `wide-70-…` | On both, 40 MHz wide |

The two send at their own power, a metre from the station, some -8 dBm. The rows of the secondary channel are those of so
near a neighbour alone: the station waits for one of -19 dBm and louder there, and sends over one of -26 dBm
(`HW_WIFIMAC_SECOND_CHANNEL_NOT_SENSED_20261224`).

In each the station `sends`, `receives` and does `both-ways` for ten seconds, with a hundred lone echoes. **Nothing is judged:
all is told**, beside each case how busy the channel was with the two alone. The laptop listens on the primary
channel and counts the BlockAcks that the router sent to the station: one that the station did not get, by its own count of its
chains, was lost on its way. It counts so many at the least, for it misses frames too.

```console
cargo hil run station-beside-others --board dut=<id> --board ap=<id> --board b=<id> \
    --features dut=speed --features ap=access-point
```
