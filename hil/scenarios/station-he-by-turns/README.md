# HIL scenario: a station with HE and the vendor's, by turns

[`hil-station-he`](../../images/station-he/README.md) and the vendor's receiver of UDP
([`wifi-udp-rx-fast-peer`](../../../lab/peers/esp32s31-wifi-udp-rx/README.md)) on one board in one place and in one network
of the router's, to answer whether a frame that our receiver loses another receiver with one antenna takes. Its library is
that of [`station`](../station/README.md).

**It judges nothing but the two links**, which never fall, so it is run by hand. `by-turns-to-the-limit` alone judges the
receivers: at each rate the router's power at which one frame in ten is sent again is found for either, and ours needs no more
than 2 dB over the vendor's. Two turns of one receiver that differ by more than 1 dB compare nothing. The router's power goes
from 20 dBm to 1 and no weaker, so the board stands behind some 32 dB more than on the bench; the other case finds the place.

| Case | Its turns | The rows of each, forth and back |
| --- | --- | --- |
| `by-turns` | ours, the vendor's, ours, the vendor's | the router's own choice; HE-MCS 9 held; both again at 9 dBm at the most |
| `by-turns-weaker` | the same turns | held rates alone, HE-MCS 7 and 9, at 5, 3 and 1 dBm at the most: the weakest that the router's power makes |
| `a-place-for-the-limit` | the vendor's alone, no rows | none: it prints the level of the router's beacons a line a second while a person moves the board or the metal about it, and ends once they have stood at -57 to -61 dBm for 15 seconds |
| `by-turns-to-the-limit` | the vendor's for the levels, then the same turns | HE-MCS 9, 7 and 4 held, each at the router's powers by which its frames come 4 and 2 dB over the datasheet's limit, at it and 2 under |
| `the-vendors-with-stbc` | the vendor's | the router's own choice; the same at 9 dBm |

A turn is one image and one join. In the turns of both receivers the vendor's says of itself what ours says, HE-MCS 0 to 9 and no reception
of STBC, for the router sends by what it was told; in the other case it says STBC too. **`<turn>-said` has what the laptop
heard of each request**: two turns are compared where that is the same.

Beside each row stand the frames that the router sent again, which is the figure that both turns have from one source, and the
laptop's levels and rates as in [`station-he-held`](../station-he-held/README.md). The vendor's reports stand whole, with the wrong
checksums its MAC counted and its four levels. Its `rx_buf_fullcnt`, `rx_fifo_ovfcnt` and `su_noeb` above zero say that it had no
room: such a row is no word on its receiver.

The vendor's sends nothing above 16.5 dBm, the step of its own table below our 17.

The vendor's image is a guest ([the harness](../../host/harness/README.md#a-guest)): behind each of its turns, and behind a
case that failed, the board has ours again. ESP-IDF has to be on this computer (`cargo fw idf build wifi-udp-rx-fast-peer`).

```console
cargo hil run station-he-by-turns --board <id> --features dut=speed
```
