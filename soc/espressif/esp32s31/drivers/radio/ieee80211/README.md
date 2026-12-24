# oer-soc-espressif-esp32s31-drivers-radio-ieee80211

The ESP32-S31 Wi-Fi driver over the HAL, which fulfils the lower MAC's
contract: its receive side over the receive
ring, its transmit device (`transmit`), the map of the port's keys to the entries of the
MAC's key table (`transmit::entries`) and the MAC's run (`run`).

- **The keeper** (`keep`) is a level task's future: the task of its own
  level, between the MAC handler above it and the port's task below it.
  - It is started with the published ring in its place, its walker enabled
    by the port's start.
  - Each entry answers the port's question of the ring's state, if one is
    out, and serves the ring once through `oer-soc-espressif-family-radio-ieee80211-receive-keeper`'s
    three queues: units down, spares and long places up.
  - It raises the port's task for what went down and for an answer.
  - An anomaly of the walk raises one indication with no payload and ends
    its service: its end's outcome (`KeeperOutcome`) keeps it. After it the
    keeper serves nothing more and raises nothing more for it; it still
    answers the port's question and waits for its stop.
  - A stop order makes the walker's edge and ends it. The end gives back
    the ring, the edge, the queues' and latches' ends, its counts and its
    outcome.
- **The port** (`Receive`, `AtRest`, `Running`, `Stopped`) starts the
  keeper with the published ring, the acceptance point, then publishes the
  MAC bank's mask; its stop masks the bank, orders the keeper to stop
  (`Order::Stop`), pends its line, awaits its end, retires the line and
  takes the indication its life raised. It refuses nothing: what is still
  down is its reader's to give back. Its question of the ring's state
  (`report`) takes the permit only from a running keeper. It works over the
  keeper's line as the platform's contract gives it (`LevelTaskLine` of
  `oer-soc-espressif-family-contracts-platform`), which the executor implements for its
  level task's line.
- **The MAC bank's handler** (`wifi_interrupt`) samples RAW, then STATUS,
  ORs what they hold into its latch (`MacRaise`, `MacSeen`) and acknowledges
  the sample: the RAW one when it holds a fatal assertion, whose word is kept
  in a queue of depth one (a second while the first lies is latched as
  `FatalWordNotKept`), the STATUS one otherwise. For a receive (`RxSuccess`
  or `Auxiliary`) it pends the keeper's level task through its `Pend`, from
  the handler's own witness (`Here`). It reads the bank through
  `MacEvents`, which the crate implements for the HAL's event registers.
- **The MAC bank's enable word** is held as a guard of two states, `Masked`
  and `Unmasked`, over one core whose drop masks every source. A way out of
  any scope masks the bank.
- **The MAC's run** (`run::MacRun`) is a place that holds the MAC's
  registers and the power bank, open. `now` lends the view
  of the state it is in: `Up`, which may `quiet`; `Quiet`, which may `resume`;
  `Out`, a MAC that did not go idle.
  - `quiet` asks the MAC to stop and waits until it is idle, 45 µs at most, so
    that the PHY may tune. It takes the proof that no chain is out
    (`NothingOut`), which the shut gate's view, the transmit half's answer
    (`TxAir::nothing_out`) make; a run whose opening gave its queues up
    (`NoTransmit`) asks for no proof (`quiet_unsent`). The walker, the ring, its keeper and the banks stay as they are.
  - `halt` ends the run from any state: the station's TBTT and TSF and the
    access point's TSF stopped, the power bank masked, the MAC asked to stop.
    The MAC goes to the radio's domain, whose reset of its block ends every
    stop.
  - The module's page lists every word a run switches on with what switches it
    off, and what stays.
- **The link** (`link`) is what the port asks of the radio's session, on the
  level below: its MAC, a channel, the halted MAC's reset, and the MAC sent home.
  Each question is an exchange of its own. The session's one indication, that a
  stop is needed, is a latch the port empties when it asks for its MAC.
- **The receive header** (`received`) is the port's to read: how a frame was
  carried in its PPDU, as the port contract's evidence, and none for a format no
  run showed.
- **The ring's state** is the keeper's to read: the port asks with its one
  permit (`oer_portable_memory_hand_over::Question`) and takes the one answer, which
  gives the permit back.

The crate names no executor and no hart. It is written over the
platform's level-task contract: the keeper raises the port and waits for
its next entry through `LevelRun`, and the port reaches the keeper's line
through `LevelTaskLine`. Each waits through its own level (`LevelWait`),
never through what it holds of another task: a task's own level is made
in its future and never crosses a task, so the port's `report` takes it
as an argument, and the keeper's start carries the pend of the port's
task, a datum, of which the keeper's future makes its raise (`keep`'s
`raise`) and which its end gives back. The executor implements them, once,
for its `LevelLine`, `OwnLevel` and `LevelRaise`; the composition writes no
adapter. Its code
builds and is tested on the host over a scripted ring (`KeeperRing`). The
HAL's ring implements `KeeperRing` (`HalRing`); how the ring's state is
told in words is the composition's (`RingWords`).
