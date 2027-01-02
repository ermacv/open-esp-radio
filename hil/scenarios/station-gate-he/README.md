# HIL scenario: the gate of speed at 20 MHz of HE

Holds [`hil-station-he`](../../images/station-he/README.md) as [`station-gate`](../station-gate/README.md) holds the image of HT.
The figures are asked of a station on two harts, and this one has one, which carries less.

| Case | Held to |
| --- | --- |
| `he-received`, `he-sent` | UDP: 80 Mbit/s each way, and of what came none that the MAC had acknowledged is lost |
| `he-echoes` | A hundred lone echoes, 20 ms apart: none lost, 95 within 20 ms |

```console
cargo hil run station-gate-he --board <id>
```
