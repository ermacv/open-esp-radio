# oer-chips-esp32s31-radio-ieee80211-port

The ESP32-S31 Wi-Fi port's receive side over the HAL's receive ring.

- **The keeper** (`keep`) is a level task's future: the task of its own
  level, between the MAC handler above it and the port's task below it.
  - It is started with the published ring in its place, its walker enabled
    by the port's start.
  - Each entry answers the port's question of the ring's state, if one is
    out, and serves the ring once through `oer-portable-receive-keeper`'s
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
  (`Orders::STOP`), pends its line, awaits its end, retires the line and
  takes the indication its life raised. It refuses nothing: what is still
  down is its reader's to give back. Its question of the ring's state
  (`report`) takes the permit only from a running keeper. It works over the
  keeper's line as the port uses it (`KeeperLine`), which the composition
  gives over its level task.
- **The MAC bank's enable word** is held as a guard of two states, `Masked`
  and `Unmasked`, over one core whose drop masks every source. A way out of
  any scope masks the bank.
- **The ring's state** is the keeper's to read: the port asks with its one
  permit (`oer_portable_memory::Question`) and takes the one answer, which
  gives the permit back.

The crate names no executor and no hart: the keeper gives the CPU up by
`oer_portable_memory::next_entry` and raises the port through `RaisePort`,
and the port reaches the line through `KeeperLine`; the composition
implements both over its level task. Its code
builds and is tested on the host over a scripted ring (`KeeperRing`). The
HAL's ring implements `KeeperRing` (`HalRing`); how the ring's state is
told in words is the composition's (`RingWords`).
