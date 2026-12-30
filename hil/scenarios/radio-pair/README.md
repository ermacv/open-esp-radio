# The radio pair

`oer-hil-scenarios-radio-pair` runs two ESP32-S31 boards under one lease,
with the air exclusive. The receiver runs
[`esp32s31-rx-ring`](../../probes/esp32s31-rx-ring/README.md) and the sender
[`esp32s31-case-c-sender`](../../probes/esp32s31-case-c-sender/README.md).
Each board's bring-up answers its station address, and the host tells each
board its peer's. Every step is a request the device acknowledges
(`oer-hil-services-radio-pair`); the cases and the verdict are this
program's.

The pair's whole run is two invocations. The first builds the receiver with
its ring of sixteen and runs every case of the table below. The second builds
it with `small-ring` (its ring of six) and runs the cases of the second table.
Each run holds only the cases of its build.

Both probes hold more in a future, and copy more on an interrupt level, than the checks of an image
let go on a board, so both commands need `--diagnostic`; the last line names what was broken.

```console
cargo hil run radio-pair --board receiver=s31-a --board sender=s31-b --diagnostic
cargo hil run radio-pair --board receiver=s31-a --board sender=s31-b --features receiver=small-ring --diagnostic
```

A pass says nothing of the PHY's calibration: that both boards are up, that frames go through and
that no wait ran out does not tell a right gain or power from a wrong one. The calibration's results
are kept as records and judged by no case.

A case that judges by what another one kept is refused without it: `take-down` stands behind
`cold-snapshots`, and `peer` behind `bring-up`.

| Case | Steps | Pass |
|---|---|---|
| `cold-snapshots` | each board's snapshot before its bring-up: the reset cause, the radio's power, clock and reset words as the previous run left them, how the console was found, and hart 0's debugger bit as the executor's idle reads it (`DEBUG_MODULE_ACTIVE`; with it attached the idle takes no wait for an interrupt) | both answer every page, and the program had not to set the console up, and `REF_160M_CTRL0`, whose gate the bootstrap opens, holds its reset value (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`) |
| `level-wait` | before the bring-up, the receiver's radio task waits on its own timer (TIMG0 T0, its handler pending the task's line): a hundred waits each of 10 µs, 100 µs, 1 ms and 10 ms, each read on the system timer's clock and the hart's cycle counter, with the alarm's entries over it and the cycles from the alarm's handler to the task's next statement, and over each series hart 0's idle account (`cpu-load`: the executor's waits for an interrupt and their microseconds); the control, ten waits of 10 ms each beside a wait of half kept (two alarms) and one let go in the next entry before its deadline (one alarm) | no wait shorter than asked on the system timer's clock, and each wait the alarms its kind takes; every page kept as answered |
| `level-restart` | before the bring-up, on each board ten times in one boot, then the control once: the radio level's task ended at rest, retired and started again with what it gave back. The owner pends the ended line while it is still enabled, retires it, and starts it; it counts the task's polls after each, a millisecond's settle each. The control pends the line while it is disabled, between the retirement and the start. On the receiver, one request's waits of 100 µs after each start (`LEVEL_WAITS`, eight) | the pend of the ended line polls nothing; a start polls once, the control's twice (the pending byte outlives the disable, and a disabled line is not entered); every wait after a start no shorter than asked, with one alarm. The rest of the scenario runs on the last start |
| `bring-up` | each board brought up (PHY, power, clocks, the MAC's cold start on its ring, channel 13 at 20 MHz), then its snapshot after it and its receive counters; of the receiver, whose session reads its PHY, the registration's waits and the PHY's record too | both up, the receiver's PHY record clean |
| `peer` | the sender told the receiver's address (`target`), the receiver the sender's (`expect`) | both acknowledge |
| `hand-over` | the receiver's `hand-over`, a command that does no work, 64 times with the radio up and the sender silent | every round answered with its spans; the least, the median and the greatest of each span (`down`, `held`, `up`, in the hart's cycles) and the adopted rate's cycles of a microsecond kept as measures |
| `case-c` | R0, a 100 ms window that empties the ring the air filled since the bring-up; the sender's rounds of case C posted, as many as outlast the receiver's schedule (R1 to R3 and the turns of R4 and R7, each its two windows and 120 ms) at a counted round of 7 ms (below the observed average; a round without ACK timeouts takes about 5.7 ms, and the margin covers it) with half again as margin; meanwhile the receiver's R1 and R2 (a 2 s window, chains recorded), R3 (a 100 ms stall, the walker's standing, a 1 s window), R4 (50 turns whose next run is asked for at once: a 200 ms window, the stop and Wi-Fi's power off, the power on with RF open throughout and no wake, the cold start, a 200 ms window) and R7 (50 turns whose next run is asked for after the session closed RF: the power on, RF woken); after every turn the power and clock words after its power-down and its power-up; the counters after R2, R4 and R7; then the sender's ends | each R's thresholds, R1's window with the receiver's MAC handler entered, its longest run in cycles kept (`r1-r2-handler`), a receive taken from its latch and no fatal assertion, every turn's words those of its kind's first turn, and the rounds without a failure; incomplete when the sender's rounds ended before the receiver's last step; a failing case names every R that failed, and the receiver's step that ran when the sender's rounds failed; both boards' snapshots and counters are then kept again |
| `stop` | each board's stop: the walker's edge, the stop request and its hold, the reset after a stop, the release | both stopped |
| `first-frame` | for each length of 100, 252, 253 and 700 octets, three fresh boots of the receiver, each with one `single` frame as its first frame (below) | every complete boot: the walker's LAST at the frame's terminal from d0 and every seat armed again, no indication, one unit of the sender's pattern of its length (rounded up to a word), and the keeper's one unit down of the frame's kind, no anomaly |
| `keyed` | the sender's `keyed`: 200 pairs of an open frame (key selector 0) and the same frame protected under CCMP-128 with the pairwise key in entry 4, a group key lying in entry 0, 1 000 octets each, every even protected frame kept once and sent again; the receiver's window over them | no byte of a transmit buffer changed but the Retry bit of a kept frame's second send, no anomaly; each kind 200 frames, the protected 100 again and 100 Retry bits; no end of either kind outside acknowledged and ACK timeout; protected frames acknowledged; the receiver's units of the sender's pattern equal to the open frames acknowledged (the open frames leave in clear beside the key in the entry they select), and no indication |
| `silent` | two windows of 1.5 s: a burst of 200 singles of 1 000 octets at 6 Mb/s to the receiver, the same burst to an address no board holds; the receiver's MAC counters before and after each | every single to nobody ends unacknowledged and none by the queue's timeout; the receiver acknowledges nine tenths of its own; its count of other stations' unicast frames over the burst to nobody, less its count over the burst to itself, is 200 within a half: the MAC sends a single once |
| `ring-full` | five fresh boots of the receiver (up to eight), each: the ring written whole, its tail too, by 32 of the sender's broadcast Probe Requests back to back (an SSID no access point has); the counters; then a 500 ms window under 200 Data frames to the receiver | every boot that wrote the tail (LAST the last descriptor, NEXT zero, its word completed): the window gives the sender's frames, as many as the receiver acknowledged, and no anomaly; a boot that did not write it is repeated, and fewer than five is incomplete |
| `move` | fresh boots of both boards, the receiver up; ten batches, each under a burst of 250 Data frames of the sender's: twenty times a 5 ms window and a move of the receiver's channel (the MAC asked to stop and idle, channel 1 and then home asked of the session on the level below, the MAC released; the ring, its keeper and the banks as they are); then a window that empties the ring and `ring-full`'s window under 200 frames; then one turn, and the words `hal_deinit` writes in the MAC's block, read after the block's first reset, while the MAC ran and after the turn's reset | every move ends, frames come between the moves of every batch, every batch's last window gives the frames the receiver acknowledged with no anomaly, and the words after the turn's reset are those after the first. The time to idle and the time the receiver is deaf are records |
| `tracked` | fresh boots of both boards, the receiver up; four windows of 2 s, each after one that empties the ring and under 2 000 Data frames of the sender's back to back: with the vendor's tracking policy, with a pass every 100 ms at the vendor's thresholds, with one every 100 ms that recalibrates, and with such a one that keeps the receiver's gain where the channel is busy, under 5 000 frames; after each `ring-full`'s window under 200 frames | in every window each acknowledged frame is given and none that was not sent, the ring is never full at a service's start and every conversion is read ready; a window that recalibrates may cost acknowledgements, each of the first two two at the most, which the air takes; it counts a ready conversion at least; at least ten passes in each of the last three; in the last one some passes keep the gain and some calibrate it, and in the others none keeps it. The longest pass of each kind, the ring's fewest free places and the searches of the PHY that ended at their limit up to each window's end are records |
| `take-down` | fresh boots of both boards, the receiver up and traffic; then on the receiver, each followed by the power words after it, a bring-up again in the same boot, `expect` and the window of `ring-full` under 200 Data frames: 10 take-downs from RF open, 10 from RF closed and 10 after a registration let go, at moments spread over the last healthy registration's polls | the close's analog control made from RF open and from RF closed, only reported after a registration let go; in every kind the power words after the take-down equal the first take-down's, the one image kept in the run's file (an unreadable word differs), and the next bring-up gives every frame the receiver acknowledged. The image may differ from the run's first cold snapshot (a true cold one when the run began after a power cycle) only in the named set: `ANA_PERI_PWR_CTRL` zero, the AGC update mode's bits of `WIFI_BB_CFG`, the modem's bus clock and the analog-I²C master's gate off; anything else fails. Every registration's polls and time are a record |
| `level-restart-after-take-down` | fresh boots of both boards, the receiver up and traffic; a take-down from RF open; then on the receiver `level-restart`'s ten restarts and its control, the ring's parts riding in the start; then a bring-up again, `expect` and the window of `take-down` under 200 Data frames | each restart and the control as `level-restart`'s; the bring-up after them gives every frame the receiver acknowledged |
| `warm-reset` | fresh boots of both boards, the receiver up; three software resets (the fatal path's `SYS_SW_RST`) and two by the watchdog with the radio up, the first by its narrow reset, the second, of the start that came of it, by its wide one, each followed to its new boot (the harness reopens the console through the USB re-enumeration), its cold snapshot read, then a bring-up and traffic | every reset followed to a new boot that reads its cause (`0x03`, `0x09`, `0x10`), the console's four words at their reset values in its cold snapshot, and every bring-up after it given its frames; the new boot's cold words against the run's first cold are a record |
| `queues` | fresh boots of both boards; a hundred frames on queue 0 and on queue 1 alone, then queue 1 against queue 0, first with the shorter wait (AIFSN 1 and no backoff, against 2 and 3 slots), then with the longer (7 and 15, against 1 and none; then 7 and none, and 1 and 15, each against 2 and 3); then the same on each of queues 4 to 7. A run after which queue 0 sends no more boots the sender again | queues 0 and 1 send all their frames, and the one with the shorter wait ends first in every repeat, by the sender's completions and in the receiver's order: the method tells an engine's contention. What queues 4 to 7 do is a record, never a failure |

The cases of the receiver built with `small-ring`: the sender's broadcast
Probe Request of 1 150 octets is one chain over the walker's whole list of
five, its last the tail, and the walker stands at the zero link
(`HW_RX_WHOLE_LIST_CHAIN_STOPS_20261129`) until the order appends its held
descriptor.

| Case | Steps | Pass |
|---|---|---|
| `whole-list` | one life of the ring, three times: the broadcast; a 100 ms window (the order and the keeper as the product serves: the held descriptor appended, the chain given); three Data frames of 100 octets to the receiver; a 100 ms window | each time the chain is given with no anomaly, all three frames are acknowledged, and each is given whole |
| `whole-list-thirty` | as `whole-list`, thirty times in one life of the ring | as `whole-list`, every time |
| `whole-list-through` | ten times in one life of the ring: the broadcast; then 60 Data frames of 100 octets to the receiver, without a pause, through a 400 ms window | each time the chain is given with no anomaly, and every frame the sender saw acknowledged is given whole |

The cases of the receiver built with `buffers-1664` that send the sender's
frames through the product's data plane, the transmit book and the port's
device. Each row opens the receiver's agreement (an aggregating row's), then
its window, then the stream; the agreement's window is 64 frames, the
sender's port aggregates at most eight, 64 where it is built with
`buffers-64`.

| Case | Rows | Longest aggregate |
|---|---|---|
| `stream-loads` | 64 frames of 100 octets, one withdrawn from behind the first chain while that is out, another laid after it, and one told as lost: singles at 6 Mb/s; aggregates at MCS 0 | none; 8 |
| `stream-short` | 160 MSDUs of one octet at 20 MHz: MCS 7 short guard for a recipient without a minimum spacing; MCS 0 long guard and MCS 7 short guard for one of 16 µs | 8 |
| `stream-txop` | 64 full frames at MCS 3: best effort; video, whose TXOP of 3 008 µs holds six of them; voice, whose 1 504 µs hold two | 8; 6; 2 |
| `stream-wrap` | 160 frames of 100 octets from sequence number 4 000 | 8 |
| `stream-entries` | the stream of `stream-wrap` under an agreement in each of the eight entries of a station's bank, that one alone; then in best effort, video and voice with all eight entries live, one a TID, laid two ways: the seven beside the stream's stay as they were opened | 8 |
| `window-by-request` | what a BlockAckReq does to the recipient's record in the MAC, which no software writes meanwhile, in entry 0 of the station's bank and of the access point's: a stream of 32 frames fills the record from 100; a request from 100 reads it, one from 300 moves the window past it, one from 100 asks what is left; a stream from 300 follows, and a request from 300 reads it. The answers are kept; each but the one to what is left is to be as IEEE Std 802.11-2024, 10.25.6.3, says |
| `stream-copy` | 200 full frames at MCS 7, open and under CCMP-128; the cycles of the plane's intake and publication are records | 8 |
| `stream-short-ht40` | `stream-short` at 40 MHz, MCS 7: short guard without a minimum, long and short guard for 16 µs. Both boards are built for it: `--features receiver=buffers-1664 --features receiver=ht40 --features sender=ht40` | 8 |
| `stream-behind` | 16 frames of 100 octets, HT and HE at MCS 0, under an agreement opened 1 000 numbers ahead of them, then under one opened at their first: the first BlockAck names no frame and says where the window begins, the frames go again from that number, and all 16 are acknowledged | 8 |
| `stream-carried` | 64 frames of 100 octets: singles at 6 Mb/s and at HE MCS 0, aggregates at HT and HE MCS 0; what the port says of each frame's aggregate by its receive header | none; 8 |
| `stream-he-singles` | HE SU at MCS 0 and at MCS 9, 64 S-MPDUs of 100 octets each: whether a board receives the other's HE PPDUs, with no association between them | none |
| `stream-he` | HE aggregates at MCS 0 and 9 of MSDUs of one octet, without a minimum spacing and for 16 µs; of 1 500 octets, at MCS 0 (three fill the PPDU's 5.484 ms) and at MCS 9 for 16 µs | 8; 3 at MCS 0 of the full ones |
| `stream-he-protected` | HE under CCMP-128: singles, aggregates of one octet and of 1 500 | none; 8; 8 |
| `stream-he-fields` | HE aggregates at MCS 4: 2x HE-LTF at 0.8 and 1.6 µs and 4x at 3.2 µs, the BSS colour 37. 1x HE-LTF and LDPC are not among them: the receiver is the same chip, which took no frame of either, and its vendor announces the reception of neither | 8 |
| `stream-he-rts` | singles and aggregates at MCS 3 in a BSS whose TXOP Duration RTS Threshold protects every HE PPDU | none; 8 |
| `stream-he-time` | at MCS 0 frames of 664 octets, an HE PPDU of 5 342 µs; full frames at MCS 3 in video, whose TXOP holds seven, and in voice, whose TXOP holds three | 8; 7; 3 |
| `stream-he-count` | 640 MSDUs of one octet at HE MCS 0, 64 an aggregate. The sender is built for it: `--features receiver=buffers-1664 --features sender=buffers-64` | 64 |

A row passes when every MSDU laid ended in one way (acknowledged, lost,
withdrawn), nine tenths of them acknowledged; no chain ended but by an
answer or its timeout; no anomaly on either side; the longest aggregate is
the row's, and a BlockAck names as many frames; the receiver gave every
acknowledged open frame with its octets,
and no protected one (it holds no key: its MAC acknowledges such a frame and
gives nothing); and each BlockAck's window starts where a full-state
recipient's does (IEEE Std 802.11-2024, 10.25.6.3): at the agreement's start,
then 63 behind the newest frame received, through 4 095 to zero. The
receiver's own entry stands at the last BlockAck's start. The open frames of
an HE row all came in HE SU PPDUs whose HE-SIG-A1, as the receiver's MAC
captured it, names the row's MCS, guard interval, HE-LTF and colour; and
where the BSS asks an RTS, the receiver's MAC counted at least one a chain.

The cases that a third radio hears: the stand's router listens beside the
pair (`RouterOperation::MonitorCapture`), so a run that holds one of them
leases the router too, and the range of the pair's channel, on which alone the
service lets it listen; a run of the cases above does neither. The boards are
brought up first; then the capture listens, the streams go, and it ends. The
judge ([`oer-hil-host-air`](../../host/air/README.md)) counts it, and the
measurement `air` keeps its table beside the boards' counts.

| Case | Streams, build | The router listens |
|---|---|---|
| `heard-short` | `stream-short`'s, `--features receiver=buffers-1664` | on the pair's channel, 13 at 20 MHz |
| `heard-short-ht40` | `stream-short-ht40`'s, and its build | on the pair's, 13 with 9 below, whose answers go at 20 MHz on 13 |

Such a case fails where a stream of it fails, and where the air holds what
the boards do not say: more frames than the sender laid, a rate or a length
that no stream asked for. It is incomplete where the capture is no evidence:
a frame dropped by the router's kernel, a record missing, a frame of a board
at an end of the capture, one acknowledged and not heard, or fewer frames or
answers than the sender counts as acknowledged.

The case of the receiver built with `restore-fields`
(`cargo hil run radio-pair --board receiver=s31-a --board sender=s31-b
--features receiver=restore-fields --diagnostic`). The sender is flashed and asked
nothing.

| Case | Steps | Pass |
|---|---|---|
| `restore-fields` | in this boot, then in the next after a harness reset: the cold snapshot's reset cause; two starts, each a bring-up and a take-down from RF open; then the receiver's `restore-fields` table (the written-back fields at the boot's point and at each start's five), kept with the reset cause | each boot's table holds its eleven points in their order, none with the bus closed under RF open; the values, a domain off at rest and whether each tracking pass's common branch committed are records |

`first-frame` is the regression case of a first frame that began outside
the ring and ended in it; it runs last, since it boots both
boards afresh. Each boot:
1. the receiver reset, brought up and told its sender;
2. its counters, every descriptor armed (else the boot is repeated);
3. the sender's `single` frame of that length;
4. the counters again: the receive keeper served the frame when it
   arrived, so they give the walker's LAST and every descriptor armed again;
5. a 1 s window;
6. the stop, with the keeper's record: a boot is complete when the keeper
   sent exactly one unit down and the sender named the frame's end (else
   repeated).

The fixed ring's boot: the walker's LAST at the frame's terminal (192
octets in d0, 256 in each after it), every seat armed again, no
indication, the window's one unit of the sender's pattern of its length,
and the keeper's one unit of the frame's kind (a single for a frame in d0,
a chain otherwise), no anomaly. The terminal's raw `LENGTH` is no longer
observed: the order computes the unit's length from it, so a wrong one
shows in the unit's bytes.

A length may take eight boots. Each complete boot is kept in
`receiver/first-frame` with what the fixed ring leaves beside it; a
complete boot that is not that fails the case, and a length short of its
boots leaves it incomplete.

The thresholds: R1 at least 1 000 sender units, none mismatched, no length
disagreement, no anomaly (the spares up the keeper's queue at the window's
end are kept as a record: the keeper may take one while the window counts;
every turn's 32 handles check that none is lost); R2 at least 200 chains of each
of the 700- and 1 500-octet cases, none mismatched; R3 the cursor steady in
one of the two recorded states and at least 100 sender units after; R4
and R7 every turn the 32 handles back, at least 50 sender units after and some
before, no mismatch, no anomaly, the words of its kind's first turn, and RF kept (R4) or
closed and woken (R7).

## Measurements and the compare

Each measurement is kept in the run's results file
(`target/hil/runs/radio-pair-<time>/results.json`) under `<role>/<name>`: the
snapshots (`snapshot-cold`, `snapshot-up`), the counters (`counters-up`,
`counters-r1-r2`, `counters-r4`, `counters-r7`, `counters-rounds`), every window, the
standing, the turns (`r4-turns`, `r7-turns`: each with its stop's and start's
microseconds, R4's with its power's off and on, R7's with RF's close and the session's begin, RF's wake in it; every turn with its cold start's channel
selection's microseconds, the DAC its first temperature read found on the
analog bus, after the wake where the turn has one, and the PHY's record), the
rounds' ends, the stops' microseconds and each board's
registration's microseconds (`register-micros`, the receiver's alone) and waits (`register-waits`,
asked after the bring-up by a request of their own:
by kind, the spun and the timed settles, the completion, bus-busy and engine
waits, each with its count and the microseconds asked and
taken; and the polls of readiness by kind, each with its count, reads, how
many ended ready, the microseconds taken, and the most reads and the longest
microseconds of one poll), the microseconds each board's port waited at the bring-up for its MAC
(`lent-micros`) and for the channel (`channel-micros`), the DAC the first temperature read after the
registration found (`temperature-dac`) and the PHY's record after the
bring-up (`phy-record`: how many of its hardware's waits ran out, and the
last one's site and transaction; and whether a start found the analog master
busy before its own first command). A bring-up or a turn whose PHY record is
not clean fails its case, naming the last site. The
receiver's steps are kept with their times since the rounds were posted
(`receiver/steps`); a failed series keeps `sender/rounds-failure` (the
moment and the receiver's step then), and after any failed case
`snapshot-after-failure` and `counters-after-failure` of both boards.

```console
cargo run -p oer-hil-scenarios-radio-pair --bin radio-pair-compare -- A/results.json B/results.json
```

prints every word in which two runs differ: a snapshot's readings by item and
index, every other measurement leaf by leaf. It is meant for a deaf boot's
results against a hearing boot's of the same images.
