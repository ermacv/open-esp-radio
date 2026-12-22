# Case C's sender

`oer-hil-probes-esp32s31-case-c-sender` sends case C's frames (`tasks/154`,
`159`): in rounds, one frame of each case a round, each awaited:

1. QoS Data, A-MSDU Present, two short subframes;
2. the same with one subframe;
3. the control: case 1's bytes with A-MSDU Present clear;
4. QoS Data, A-MSDU Present, two long subframes: longer than a buffer;
5. and 6. non-QoS Data of 700 and 1 500 octets whose body carries the
   counter every 64 octets.

The layout is `src/case_c.rs`, which the receiver (`esp32s31-rx-ring`)
includes. `--features ccmp` sends cell E's (`tasks/161`) QoS cases sealed
under CCMP in software instead.

The radio is two tasks, as the product's:
- **The radio's session**, whole
  (`oer-soc-espressif-esp32s31-drivers-radio-session`), on the application's
  level: it registers the PHY when the port asks for its MAC, holds Wi-Fi's power
  and clocks for the run, tracks at the vendor's period, tunes as the port asks,
  and gives the radio back after the stop.
- **The port**, on the radio's level (`src/image.rs`): its start and its stop are
  in `src/radio.rs`, shared with the receiver. Every way out after the MAC's
  start goes through the one stop.

The channel is 13 at 20 MHz; with the feature `ht40`, channels 9
and 13 at 40 MHz, the primary 9.

It transmits at the product's per-rate targets
(`PhyTxTargetPowerProfile::PRODUCTION`) under the regulatory ceiling: the
least of the domain's limit less the antenna's gain, the chip's maximum and
the installation's cap, which the probe sets to 10 dBm. Every target is
above the cap, so every rate's pair is the cap's power code, 10. The
receiver (`esp32s31-rx-ring`, which shares `src/radio.rs`) transmits its
acknowledgements at every target 0, the code 0; each probe gives its
targets by its own `transmit_targets`. The pair's figures in the notes up
to `tasks/622`'s session are of a sender at the code 0.

It sends through the port's transmit device (`TxDevice`) and the book
(`oer-soc-espressif-family-radio-ieee80211-transmit-book`): a frame is laid in one
of eight placed buffers of 1 544 octets (64 with `buffers-64`), published on queue 0 as a single of
the best-effort category (AIFSN 2, no backoff drawn, a lifetime of 20 TU),
and settled from the book when its completion or its expiry comes. A
`stream`'s frames go through the same book and device by the product's
data plane (`DataPlane`), with a lifetime of 200 TU.

It then starts the MAC on the receive ring's atoms, over a small ring of
its own (8 descriptors, 256-octet buffers), which it serves no frame
of; its state is in the counters:
- the MAC asked of the session, its cold preparation with the walker's registers
  lent, the channel asked of the session;
- the core opened by the preparation's proof, the cold publication, the
  walker, the MAC's receive.

The probe speaks the HIL protocol (`console = "hil"`): its console serves
the agent (`hil/agent`) and the sender's requests
(`oer-hil-services-radio-pair`); the cases and the verdict are
[`hil/scenarios/radio-pair`](../../scenarios/radio-pair/README.md)'s. As
the receiver's, its port is the radio level's task and its session a task of the
application's level, both private to the radio's owner, which runs on the
application level as an object the HIL console calls: the cold snapshot it answers at once, each command it hands
to the radio level's task through the radio's hand-over (`src/radio.rs`)
and answers with its result. Nothing of the HIL agent is named on level 2
but the service's request and answer types as data.

| Request | What the probe does |
|---|---|
| `snapshot-cold`, `bring-up`, `receive-counters`, `stop` | as the receiver's ([`esp32s31-rx-ring`](../esp32s31-rx-ring/README.md)). The PHY is the session's own: the bring-up has no reading of it. After the stop every step is refused until the next boot |
| `snapshot-up` | the ordinary queue's power codes |
| `target` | the receiver's station address, which `round` and `single` send to |
| `level-restart` | before the bring-up: the radio level's task answers the end and returns its start whole; the owner retires its line and starts it again, and answers the task's polls. After the bring-up it is refused (`AlreadyUp`): the sender has no take-down, so it is never at rest again |
| `single` | one non-QoS Data frame of the given length (24 to 1 500 octets without its FCS) to the receiver, awaited; its end (`FrameEnd`: acknowledged, ACK timeout, the hardware's timeout and the other ends of the port's outcome), or the failed step (afterwards as after a failed round) |
| `keyed` | the key in entry 0, then the given number of pairs to the receiver, each awaited: an open frame (key selector 0), then the same frame protected under CCMP-128, every even one kept once and sent again; after each completion every byte of the buffer (entry, MPDU, tail) is compared with what was laid. Answers each kind's ends, the bytes that changed and the first of them, the Retry bits set and the anomalies raised; the key is cleared at the end |
| `stream` | the given number of MSDUs of the given length through the data plane, from the given sequence number, in best effort, video or voice, open or under CCMP-128: singles at a legacy or an HE rate, or HT or HE aggregates under an agreement of the given window for a recipient of the given minimum MPDU start spacing (a frame alone then goes at 24 Mb/s in an HT stream, at the stream's rate in an HE one). HE PPDUs carry the given BSS colour, and go behind an RTS and its CTS where the BSS asks it. A disturbed stream's first chain has three frames at most; while it is out, the frames that wait behind it fill the buffers, the oldest of them is withdrawn and the next is laid (behind an aggregate they fill the buffers: into the one it gave); and one acknowledged frame is told to the plane as lost. One chain is out at a time. Answers how each MSDU ended, the longest aggregate, the cycles of the plane's intake and of its publication (count, least, greatest, sum), and the first 22 BlockAcks: each one's start and bitmap beside the window's head and the newest number laid when its aggregate went |
| `queue-words` | one of the MAC's eight transmit queues' words as they lie, with the shared state words and the raw interrupt word; nothing is written |
| `queue-run` | up to a hundred repeats of one broadcast Probe Request on the given queue, or of one on each of two queues at once, each with its queue's and repeat's mark. Queues 0 to 3 start through the HAL; the probe writes queues 4 to 7's words itself, by the model's fields, which say they are inferred. Two queues are published while the MAC is told the channel is busy, then the channel is released, so they contend from one moment; which is published first alternates. A queue without a completion in 25 ms is stopped by the vendor's sequence, and one frame of queue 0 after it shows whether the MAC still sends. Answers each queue's ends, its first end's words and which frame ended first |
| `round` | the given number of case C's rounds to the receiver, one frame of each case a round, each awaited; per case, by the frame before it: acknowledged, ACK timeouts, other ends, and the rounds' microseconds. A failed step answers where the rounds stopped: its phase and index, the round and the frame's case, the microseconds since the rounds began, the completion wait's bound (41 ms: twice the 20 TU lifetime and one) and the ordinary queue as the MAC holds it (`ordinary_tx_queue_snapshot`: ownership, raised events, activity code, hang counters); afterwards `target` and `round` are refused (`StepFailed`), the frame possibly still the hardware's, and the snapshots, the counters and the stop answer |

With `--features ccmp`, `round` sends cell E's protected QoS cases instead;
each case's ends are its first column, and a seal the protocol layer refused
is answered as a failure.
