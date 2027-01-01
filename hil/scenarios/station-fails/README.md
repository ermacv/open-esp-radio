# HIL scenario: a station whose radio fails

The probe [`esp32s31-station-fails`](../../probes/esp32s31-station-fails/README.md), the station of
[`hil-station`](../../images/station/README.md) that makes its own radio fail, in the router's network of WPA3 at 40 MHz. Its
library is that of [`station`](../station/README.md).

| Case | What is done | Passes when |
| --- | --- | --- |
| `fatal`, `nothing`, `walker`, `no-end`, `completion` | the cause of that name, three times under 20 Mbit/s that the device echoes, the radio well for a minute between | the radio stops by itself once and tells that cause and no other; the station says `PortFailed` and is linked again within ten seconds; then it sends within 10 % of before |
| `five-in-a-row` | the fatal assertion, each time as the link stands again | the station comes back by itself four times; behind the fifth it says that its radio is off, for ten seconds and more; a `Connect` brings it back |
| `comebacks` | the fatal assertion, twenty times as soon as the station is linked and then once a minute, under the ear of the stand's air observer, until three times the first attempt behind it failed or sixty were made | the station comes back each time; told of each: the frames between it and the router, each with whether its ACK was heard, and what the station refused |

Each cause is the probe's write: what raises it in the hardware is another question. The image's policy has five failures in a
row and a minute without one ([`settings.rs`](../../images/station/src/settings.rs)).

```console
cargo hil run station-fails -- --board <id>
```
