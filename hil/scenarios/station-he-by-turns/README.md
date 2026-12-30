# HIL scenario: a station with HE and the vendor's, by turns

[`hil-station-he`](../../images/station-he/README.md) and the vendor's receiver of UDP
([`wifi-udp-rx-fast-peer`](../../../lab/peers/esp32s31-wifi-udp-rx/README.md)) on one board in one place and in one network
of the router's, to answer whether a frame that our receiver loses another receiver with one antenna takes. Its library is
that of [`station`](../station/README.md).

**It judges nothing but the two links**, which never fall, so it is run by hand. `the-level-sent` alone judges more: ours
answers within 1 dB of the vendor's, each level taken against its own ceiling, 17 dBm and 16.5, the step of the vendor's table below
ours. Two turns of one that differ by more than 1 dB compare nothing.

| Case | Its turns | The rows of each, forth and back |
| --- | --- | --- |
| `by-turns` | ours, the vendor's, ours, the vendor's | the router's own choice; HE-MCS 9 held; both again at 9 dBm at the most |
| `by-turns-weaker` | the same turns | held rates alone, HE-MCS 7 and 9, at 5, 3 and 1 dBm at the most: the weakest that the router's power makes |
| `the-level-sent` | the same turns | the router's own choice: at what level the laptop hears the BlockAcks by which each answers it |
| `the-vendors-with-stbc` | the vendor's | the router's own choice; the same at 9 dBm |

A turn is one image and one join. In the turns of both the vendor's says of itself what ours says, HE-MCS 0 to 9 and no reception
of STBC, for the router sends by what it was told; in the other case it says STBC too. **`<turn>-said` has what the laptop
heard of each request**: two turns are compared where that is the same.

Beside each row stand the frames that the router sent again, which is the figure that both turns have from one source, and the
laptop's levels and rates as in [`station-he-held`](../station-he-held/README.md). The vendor's reports stand whole, with the wrong
checksums its MAC counted and its four levels. Its `rx_buf_fullcnt`, `rx_fifo_ovfcnt` and `su_noeb` above zero say that it had no
room: such a row is no word on its receiver.

The vendor's image is a guest ([the harness](../../host/harness/README.md#a-guest)): behind each of its turns, and behind a
case that failed, the board has ours again. ESP-IDF has to be on this computer (`cargo fw idf build wifi-udp-rx-fast-peer`).

```console
cargo hil run station-he-by-turns --board <id> --features dut=speed
```
