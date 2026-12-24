# wifi-port

The host program over the probe [`esp32s31-port`](../../probes/esp32s31-port/README.md): two boards of
one image, each a station whose BSS is the other. Every case boots both afresh.

| Case | What it runs | Passes when |
|---|---|---|
| `bring-up` | the pair's start, the port's start, the receive rule | both boards are up |
| `each-way` | 200 frames each way, open | as below |
| `sealed` | 200 frames each way under one pairwise key, under a second one twice, and open again | as below, and every whole frame told as opened by a key of ours; right behind the change some may be told as an earlier key's, none in the second pass |
| `key-change` | 1 200 sealed frames one way while the receiver's key is changed 60 times | every whole frame told as verified; the port asks for no stop; 200 frames behind the changes as below |
| `second-start` | a sealed run, the stop of both boards, a second start, 200 open frames each way | the stop leaves every buffer and unit home and names no anomaly; both runs as below |

One way passes when every chain settled behind an end that the MAC's handler had counted
(`by_interrupt`), at least half of the frames were acknowledged, each acknowledged one reached the
peer whole, none came with another body or, but right behind a key's
removal, as an earlier key's, and the port asks for no stop.

The measures: `port-octets`, the port in the place where it stays; `<case>/sent` and
`<case>/received`, the counts of the service; `key-change/received` with the frames told as an
earlier key's.

Run it with `cargo hil run wifi-port --board a=<board> --board b=<board>` under a lease.
