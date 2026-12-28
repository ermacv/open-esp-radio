# wifi-port

The host program over the probe [`esp32s31-port`](../../probes/esp32s31-port/README.md): three boards
of one image, `ap` built as an access point, `b` and `c` its stations. Nothing goes on the air but the
frames: the host names the boards to each other. Every case boots all three afresh.

| Case | What it runs | Passes when |
|---|---|---|
| `bring-up` | the start of the pair, the port and the engine, and each link | all three are up and linked |
| `each-way` | 200 frames of each station to the access point and back, open | as below |
| `sealed` | the same under a pairwise key each, then, each key renewed, twice under the next | as below: right behind the renewal no frame of the new key is told as an earlier one's |
| `key-change` | 1 200 frames of `b` while the access point renews its key 60 times, then 200 of `c` and 200 of `b` | every chain by its own interrupt, no mismatched frame, no stop asked; of the 1 200 two a renewal at the most are refused as an earlier key's, their number a measure (`key-change/earlier-key`); the last two as below |
| `open-behind-sealed` | an open access point and two stations with a key each: 40 sealed frames of a station, its link ended with a chain on the air, an open link of the same interface, no start between; then the same with the access point sealed and the stations open | the open board got nothing of the sealed frames though it acknowledged them, a chain was on the air at the end, and the 200 open frames each way behind it are as below |
| `beacons` | `ap`'s BSS for 1.5 s, its stop, half a second in which RF closes, and the BSS again; `c`, of no network, hears its beacons | in either run `c` hears eight at the least, each Timestamp above the last one's, counted from that run's start, and each over the noise by 1 to 120 dB and at 6 Mb/s as the port says |
| `beacons-under-load` | `ap`'s BSS beside what it sends to `b` for four seconds each: nothing; voice alone at 1 Mb/s, a frame a chain; aggregates of best effort at HT MCS 0; nothing again; `c`, of no network, hears its beacons and reads of each Timestamp how late it went | nine of ten beacons that fell due are heard at the least; in the mean they are later than in the first row by no more than one chain with its answer; the latest of a row, and how many were late by each millisecond, are measures: the stand's neighbours use the channel too |
| `first-chains` | `ap`'s BSS beacons for 0.3 s, then a frame of each access category alone from `ap` to `b` and from `b` to `ap`: the first chain of each hardware queue behind a start; behind the boot, and behind a stop of all three | the port took no chain back, not the beacon's either, and each of the eight frames had its end; each acknowledged one came whole, and where every one was, the first that came is the first that was sent |
| `relay` | `b` and `c` send to each other through `ap`, 1 000 frames each way at once, a frame of each in 2 ms, each station under its own key; at OFDM 24 Mb/s, then at HT MCS 7 | `ap`'s network copies each frame that came into a buffer that the engine lent for it, none dropped, and says how many waited at the most; the air alone loses frames, each told as lost by its sender; each that `ap` was acknowledged came whole, with every octet as the other station wrote it, in order, none of the station's own; the stop behind it finds every buffer home |
| `moves` | the frames of `each-way`, sealed, on channel 13; both stations go to channel 9, where nobody is, and are given 20 frames each for `ap`; given 20 again, and `ap` follows and says nothing for 0.1 s; then a few frames of `ap` to each station, and the frames of `each-way` on 9; all three back, the same on 13. `ap` is asked for channel 14 too | that is refused; a station that moved is silent until it hears `ap` there (IEEE Std 802.11-2024, 11.8.8.2): on the empty channel none of its chains goes, and `ap` hears nothing before it speaks; then each of the 20 that waited ends once, by its own interrupt, and comes once at the most; every other way as below, by the keys and the links of the first start; the stop finds every buffer home |
| `move-under-a-stream` | `relay` at OFDM 24 Mb/s, and in each of its five rounds `ap` goes to channel 9 for its station's sake and comes back | as `relay`: each frame that `ap` was acknowledged came whole, and what a station sent while nobody heard is lost to it alone |
| `two-queues` | `relay` at OFDM 24 Mb/s over links with QoS, `ap` sending to `b` by voice's queue and to `c` by video's, up to seven attempts a frame | as `relay`; some chains lost their slot to the other queue, each frame is acknowledged or told as lost, and no stop is asked |
| `aggregates` | `b` and `ap`, sealed, with QoS: each asks the other for an agreement by an ADDBA Request; then 200 frames each way at HT MCS 7; then a new key at both and 200 more each way under the same agreements | each is granted; every way has aggregates of two frames or more, every chain by its own interrupt; each frame that a BlockAck named came whole and in its order, none with another payload, none refused |
| `move-on-a-busy-channel` | `c` sends 200 frames at 1 Mb/s; `b` meanwhile sends ten rounds of 12 at 24 Mb/s and leaves the channel and comes back in the middle of each | each frame of `b`'s settles once, a gate closed over a chain that waited, and none took above 1 ms to shut |
| `lines` | the frames of `each-way` with the log of the radio's task off, on, and off again: at each pass with work it says a line without a value, one with a number, one with a word, and one that its lane does not let through | the frames are as below each time; no line is said while the lane is off, and each kind while it is on |
| `ends-under-a-stream` | `ap` ends while both stations send to it, its radio running: three restarts, then three illegal instructions, each behind 60 frames of 400; after each it starts again and gets 200 frames of either | the next start is told the end that was asked for and the software's reset, finds the modem's clocks as the first start did, and gets the frames as below |
| `second-start` | a sealed run, the stop of all three, a second start, the same frames open | the stop leaves every buffer and unit home and names no anomaly; both runs as below |
| `second-installation` | a sealed run; then three times the stop of all three, the release of each board's installation, the next one over the same memory, and the same frames, sealed and open in turn | a running radio's installation is not released; each stop as above; the board counts its releases in one boot; every run as below |
| `both-roles` | `b` built `both`: a station of `ap`'s network and the access point of `c`'s; 200 frames each way of each link, then `ap` and `c` sending to it at once; open, then under two different keys | each way as below; at once, the frames of each sender whole under its own peer |
| `probe-requests` | 50 Probe Requests of `c` to everybody for the network of `ap`, then for that of `b`, each an access point that does not know it | `c` gets 45 Probe Responses of each at the least, and no more than it asked |
| `scans` | `c` asks 50 times for a network while `b`'s own BSS answers: without a network; linked to `ap`, by the rule of a scan away from it; linked, by its network's rule and a scan's together, `ap` sending it 200 frames meanwhile. Behind the last two its network's rule again and the frames of `each-way` with `ap` | 45 Probe Responses each time at the least; of `ap`'s frames each acknowledged one whole; each way as below |
| `one-key-id` | `b` holds two group keys of one Key ID, `ap`'s and its own: 50 frames of `ap`'s group, with the first key alone, written first and written second; then 50 of `b`'s own group to `c`, and 200 each way between the two | 45 of each group's frames come whole at the least, none mismatched; each way as below |
| `one-interface-ends` | `b` as in `both-roles`, sealed, its own BSS running; each interface in its turn ends whole five times and begins again under a new key, while the other's peer sends 200 frames, one in 4 ms, and `b` sends that peer 40, half of them before the end; behind each turn 200 frames each way of each link | the end is told; the other's stream comes whole and in its order both ways, some of it before the new beginning and some behind, no frame refused; each way as below |

One way passes when every chain settled behind an end that the MAC's handler had counted
(`by_interrupt`), at least half of the frames were acknowledged, each acknowledged one was given
whole to the receiver's network as the right peer's, none came with another header or payload, as
another peer's or as an earlier key's, and the port asks for no stop. Where every frame was acknowledged,
the first that came is the first that was sent.

The measures: `port-octets` and `engine-octets`, the port and the engine's room; `<case>/sent-to-…`
and `<case>/received-from-…`, the counts of the service; `<interface>-ends-…/ended`, the time of an
interface's end from its command; `moved-to-…`, from a move's request to the shut gate and from there to the
open one; `relay/moved/round-…`, what each station's frames came to under a move; `lines-…/cost`, the cycles of a call of
`log!` by what came of it, its clock's read among them, and of that read alone. Each line is made
right behind the one before it, but the first, whose code is the coldest: a value's price is the
difference of the least.

Run it with `cargo hil run wifi-port --board ap=<board> --board b=<board> --board c=<board>
--features ap=access-point` under a lease. With `--features b=both` besides, `both-roles`, `probe-requests`, `scans`,
`one-key-id` and `one-interface-ends` run too, and the other cases run over that image's station.
