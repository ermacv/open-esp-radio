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

The probe holds the radio domain itself and brings Wi-Fi up by the public
operations of the PHY crate and the HAL, in the radio system's order
(`src/radio.rs`, shared with the receiver):
- the PHY's registration, coexistence, power;
- the clocks (which give the block's first reset its proof,
  `MacFirstReset`), the PHY client and the tracking due;
- RX enable and channel 13 at 20 MHz.

It transmits at the product's per-rate targets
(`PhyTxTargetPowerProfile::PRODUCTION`) under the regulatory ceiling: the
least of the domain's limit less the antenna's gain, the chip's maximum and
the installation's cap, which the probe sets to 10 dBm. Every target is
above the cap, so every rate's pair is the cap's power code, 10. The
receiver (`esp32s31-rx-ring`, which shares `src/radio.rs`) transmits its
acknowledgements at every target 0, the code 0; each probe gives its
targets by its own `transmit_targets`. The pair's figures in the notes up
to `tasks/622`'s session are of a sender at the code 0.

It then starts the MAC on the receive ring's atoms, over a small ring of
its own (8 descriptors, 256-octet buffers), which it serves no frame
of; its state is in the counters:
- the first reset, the cold preparation with the walker's registers lent,
  the channel;
- the core opened by the preparation's proof, the cold publication, the
  walker, the MAC's receive.

The probe speaks the HIL protocol (`console = "hil"`): its console serves
the agent (`hil/agent`) and the sender's requests
(`oer-hil-services-radio-pair`); the cases and the verdict are
[`hil/scenarios/radio-pair`](../../scenarios/radio-pair/README.md)'s. As
the receiver's, its radio work is the radio level's task, private to the
radio's owner, which runs on the application level as an object the HIL
console calls: the cold snapshot it answers at once, each command it hands
to the radio level's task through the radio's hand-over (`src/radio.rs`)
and answers with its result. Nothing of the HIL agent is named on level 2
but the service's request and answer types as data.

| Request | What the probe does |
|---|---|
| `snapshot-cold`, `bring-up`, `snapshot-up`, `receive-counters`, `stop` | as the receiver's ([`esp32s31-rx-ring`](../esp32s31-rx-ring/README.md)) |
| `target` | the receiver's station address, which `round` and `single` send to |
| `level-restart` | before the bring-up: the radio level's task answers the end and returns its start whole; the owner retires its line and starts it again, and answers the task's polls. After the bring-up it is refused (`AlreadyUp`): the sender has no take-down, so it is never at rest again |
| `single` | one non-QoS Data frame of the given length (24 to 1 500 octets without its FCS) to the receiver, awaited; its completion's status, or the failed step (afterwards as after a failed round) |
| `round` | the given number of case C's rounds to the receiver, one frame of each case a round, each awaited; per case, by the frame before it: acknowledged, ACK timeouts, other ends, and the rounds' microseconds. A failed step answers where the rounds stopped: its phase and index, the round and the frame's case, the microseconds since the rounds began, the completion wait's bound (20 ms) and the ordinary queue as the MAC holds it (`ordinary_tx_queue_snapshot`: ownership, raised events, activity code, hang counters); afterwards `target` and `round` are refused (`StepFailed`), the frame possibly still the hardware's, and the snapshots, the counters and the stop answer |

With `--features ccmp`, `round` sends cell E's protected QoS cases instead;
each case's ends are its first column, and a seal the protocol layer refused
is answered as a failure.
