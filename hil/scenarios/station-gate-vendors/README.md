# HIL scenario: the vendor's station over the rows of the gate

[`station-gate`](../station-gate/README.md) asks nine tenths of the vendor's speed on the same day. In each case a board has
[the vendor's program of speed](../../../lab/peers/esp32s31-wifi-speed/README.md) in the place of its image, which is written again
behind the case. Everything is told and nothing judged but that the link stood.

**What is not alike**, and is said beside each figure: its IP stack does not check the sum of a UDP datagram that comes, as ours does; its
hot code lies in the SRAM, ours in the PSRAM; its aggregates have up to 64 frames, in the other scenario 32.

| Case | What is told |
| --- | --- |
| `at-40-mhz` | One join: the lone echoes; UDP to the station and from it; TCP each way; UDP each way, and 65 Mbit/s both ways at once, with echoes beside it; of each how busy the two harts were |
| `by-he` | One join by HE at 20 MHz: the lone echoes, UDP each way |
| `joins` | From the connect to an address, with every channel looked at |

```console
cargo hil run station-gate-vendors --board <id>
```
