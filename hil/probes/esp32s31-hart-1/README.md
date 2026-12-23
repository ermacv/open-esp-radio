# esp32s31-hart-1

Two harts whose tasks wake each other, and a program that ends when its second hart does
not answer. The scenario is [`hart-1`](../../scenarios/hart-1/README.md), the messages are
the service `oer-hil-services-hart-1`.

Hart 0 runs the HIL console, hart 1 its own executor, with its own timer, a comparator hart
0's executor programs. Between them lie three exchanges
(`oer_portable_memory_hand_over::exchange`) in SRAM, whose ends wake each other's tasks by
their wakers:

| Exchange | Asks | Answers |
|---|---|---|
| `down` | hart 0 | hart 1, each question with its complement |
| `up` | hart 1 | hart 0, the same |
| `job` | hart 0: ask so many questions, or keep the hart for good | hart 1, how its questions went |

- **`hart-1/cross`** has both harts ask each other so many questions at once, each after the
  answer of the one before. It answers with the wakes that found a waiting task, by the hart
  they reached, the longest question of each hart, and the answers that were not their
  question's. No question has a timer of its own, which would hide a wake that is lost.
- **`hart-1/hang`** has hart 1 loop without giving its executor back.

Between the host's orders the program asks hart 1 something every 100 ms. No answer within
50 ms ends it by a fault of its own, `hart-1-silent`, and a run of questions that takes
longer than 8 s by `wakes-stuck`: the question is in work still, and nothing is left to do
with the hart that has it. The next start is told the reason.

```console
cargo hil run hart-1 --board <board>
```
