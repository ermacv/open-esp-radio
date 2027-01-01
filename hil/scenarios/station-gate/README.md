# HIL scenario: the gate of speed

Holds [`hil-station-two-harts`](../../images/station-two-harts/README.md) to what a station has to carry. The cases of speed of
[`station`](../station/README.md), whose library this is, tell; these judge, and the figures stand beside them in
[`gate.rs`](../station/src/gate.rs). Nothing of a case runs on a channel that was busy for more than a quarter of the twelve
seconds before it: such a case is not judged.

| Case | Held to |
| --- | --- |
| `received`, `sent` | UDP at 40 MHz: 112 and 122 Mbit/s, 26 900 and 24 700 busy cycles of both harts a datagram, neither hart over 40 % busy; of what came none that the MAC had acknowledged is lost |
| `stream-received`, `stream-sent` | TCP at 40 MHz: 85 and 75 Mbit/s |
| `small-received` | 40 Mbit/s of 512 octets: none that the MAC had acknowledged is lost |
| `echoes` | A hundred lone echoes, 20 ms apart: none lost, 95 within 20 ms |
| `echoes-beside-received`, `echoes-beside-sent` | A hundred beside all that the air carries one way: none lost |
| `both-ways-65`, `both-ways-full` | As `ht40-both-ways-65` and `ht40-both-ways-full` of `station` |
| `joins` | An address within 5 s of the request, with every channel looked at |
| `lost-and-found` | Linked again within 10 s of its access point's return, three times |

HE has [a scenario of its own](../station-gate-he/README.md), for its image is another.

```console
cargo hil run station-gate --board <id>
```
