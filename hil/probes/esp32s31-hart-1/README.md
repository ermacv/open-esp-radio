# esp32s31-hart-1

Two harts whose tasks wake each other and whose loads share one data cache, and a program
that ends when its second hart does not answer. The scenario is [`hart-1`](../../scenarios/hart-1/README.md), the messages are
the service `oer-hil-services-hart-1`.

Hart 0 runs the HIL console. Hart 1 is brought up by the image's start and lent its runs by
the program: one that serves, with its own timer, by a comparator of its own,
until an order ends it. Between them lie four exchanges
(`oer_portable_memory_hand_over::exchange`) in SRAM, whose ends wake each other's tasks by
their wakers:

| Exchange | Asks | Answers |
|---|---|---|
| `down` | hart 0 | hart 1, each question with its complement |
| `up` | hart 1 | hart 0, the same |
| `job` | hart 0: ask so many questions, open a line without a row, trap at an instant or in nested interrupts, or keep the hart for good | hart 1, how its questions went |
| `beside` | hart 0: poll a word until it is zero, read the counter or walk a memory until hart 0 is through, its part of the whole PSRAM, or wait for so many instants | hart 1, how that went |

- **`hart-1/cross`** has both harts ask each other so many questions at once, each after the
  answer of the one before. It answers with the wakes that found a waiting task, by the hart
  they reached, the longest question of each hart, and the answers that were not their
  question's. No question has a timer of its own, which would hide a wake that is lost.
- **`hart-1/window`**, **`ring`**, **`ring-both`** and **`hold`** ring a hart by the doors
  between them (`src/doors.rs`): its `msip` on line 3, the pending byte of an edge line in its
  interrupt controller, and a `FROM_CPU` word. Each hart has five lines of the probe's own, bound
  at the start and open in a run alone; their rows name sources of blocks that nothing switches
  on, and the table begins at line 3. The harts keep themselves for the run and meet by words in
  the SRAM. The time is the core-local timer's count, which both read. `hold` stalls hart 1 or
  holds it in its reset, rings it, and ends the program by a word that says how it went.
- **`hart-1/crash`** ends the program: a panic of hart 0 beside a trap of hart 1, a trap of hart 0
  with the stop of hart 1 taken or refused (`src/ends.rs`), or a trap of either in the handler of
  its `msip`, which the handler of the line below rang (`src/doors.rs`).
- **`hart-1/miss`** has hart 1 poll a word of the PSRAM, by a load and a branch, while hart 0 reads one word of each
  of 2 048 lines in turn, 128 KiB, and takes the cycles of every read, its end awaited by a
  fence. The data cache's arbitration is the image's or the one that holds a bus until its fetch ends, by the request; the
  image's is back before hart 1 is told to end. An interrupt's handler on hart 0 is part of
  the read it falls into.
- **`hart-1/clock`** has both harts read the system timer's counter by the driver's own read,
  and compare each reading with the last of their own,
  with the other's, and with their cycles.
- **`hart-1/walk`** has hart 0 walk the 128 KiB, alone or while hart 1 walks as many of its
  own. Hart 1 looks after each read whether hart 0 is through, at a word in the SRAM.
- **`hart-1/copy`** has the DMA controller copy by its channel 0, from memory to memory
  (`src/copies.rs`), while the harts rest, hart 0 walks 2 048 loads, or both walk. The probe
  claims the controller's words, sets it up for each copy and leaves it in its reset with its
  clock off. What the controller copied meanwhile is counted by the nodes that it gave back.
- **`hart-1/upkeep`** has the cache's sync engine write lines back or drop them, 64 times, and
  hart 0 rest or load past the cache until each ends.
- **`hart-1/whole`** has both harts write the whole PSRAM and read it back (`src/whole.rs`).
  The program lies in that memory, hart 1's stack too, so the pass is a routine in the SRAM
  without a stack, with both harts' interrupts masked for its half a second. The memory
  behind the program first; then the program is copied there, its own place written and read,
  and the program copied back and compared once the cache has let it go. A memory that was
  wrong in the first part is given no copy. A hart 1 that does not come to a meeting leaves
  hart 0 there, and the watchdog ends the program.
- **`hart-1/wait`** has both harts wait for the same instants, drawn at random, each 20 us to
  2 ms after the one before it, for one waiter or for eight, by each hart's own timer. It
  answers how many ended early, how many 100 us late or more, and the latest.
- **`hart-1/runs`** ends the run and begins the next so many times, each after questions
  both ways. Hart 1 reads its own words before the first run opens a line and compares them
  at the end of each, its lines closed.
- **`hart-1/looks`** gives hart 1 so many runs that do nothing, and looks for the end of each
  in a loop.
- **`hart-1/stray`** routes a software interrupt that stands to line 30 of a hart, which the
  table has no row for, and opens the line twice, by a second claim of its enable byte. It
  answers whether the line was found closed, and which lines the hart has marked.
- **`hart-1/trap`** has both harts execute an illegal instruction at one instant, 20 ms after
  the order.
- **`hart-1/hang`** has hart 1 loop without giving its executor back.

Between the host's orders the program asks hart 1 something every 100 ms. No answer within
50 ms ends it by a fault of its own, `hart-1-silent`, and a run of questions that takes
longer than 8 s by `wakes-stuck`: the question is in work still, and nothing is left to do
with the hart that has it. The next start is told the reason.

```console
cargo hil run hart-1 --board <board>
```
