# timer-facts

The host program over the probe `esp32s31-timer-facts`: one case a
question, and the enables read at the end. Every trial writes its target's words before its
act and strobes the load at the act; offsets are counted from the strobe.

| Case | What it runs | Passes when |
|---|---|---|
| `a-loaded-over-a-standing-target` | 1 000 trials each of a later and an earlier target strobed over a standing one | every trial one alarm, at the new target within 1 µs, none before the strobe |
| `b-loaded-after-an-alarm` | 1 000 trials of a target strobed over the reference, reached and acknowledged | the same |
| `c2-behind-the-counter` | 1 000 trials each of a target 9, 16, 1 000 and 1 000 000 ticks behind the counter at the strobe, over the reached reference and over a target still ahead | answered |
| `d2-strobe-across-the-standing-expiry` | the strobe swept from 10 ticks before the standing target's expiry to 10 after in quarter ticks, the new target future and behind, 8 trials an offset, each with the strobe's offset it had | answered, and no future target left without an alarm at its time |
| `e2-the-high-word-changed-by-the-load` | 1 000 trials each: the mixed value (new high, old low) passed or ahead, the high word written first or the low; and the passed one with both words written long before and the strobe alone | answered, and every trial an alarm at the new target |
| `f-hart-1-beside` | hart 1 loads comparator 2 in a loop while a and the sweep of d′ run on comparator 1 | a's counts exact, hart 1's alarms equal to its loads, none missed, no future target of d′ left without an alarm |
| `g2-far-targets-around-the-half` | over a target still ahead, targets 2^51 − 16, 2^51, 2^51 + 16 and 2^51 + 2^40 ticks ahead | answered |
| `h-the-short-timer` | over the reached reference and over a target still ahead, a target 10 ticks behind to 10 ahead of the counter at the strobe in quarter ticks, one read of the counter after the strobe, then the watch; 8 trials a distance | answered, and no trial without an alarm whose read still had the target ahead |
| `level-wait` | a level's task, between the handlers and the executor, waits by its own timer (TIMG0 T0): 104 waits each of 10, 100, 1 000 and 10 000 us; as controls 16 waits with a shorter one kept beside, and 16 with a shorter one asked and let go | none shorter than asked by the system timer's clock, and in each one alarm, in the first control two |
| `level-restart` | the task ended, stopped and started again with what it gave back, ten times; then ten times with a pend made while its line was closed. Behind each start 8 waits of 100 us | a pend behind the end polls nothing, and a start polls once, whatever was pended before it; the waits as in `level-wait` |
| `enables-at-the-end` | the enables | every comparator enabled and every interrupt of theirs, as the start wrote them |

Every answer is a measure of the results file: the tallies (trials, alarms
before and after the strobe, early ones, those at the expected cycle and
their spread), d′'s attempts, h's trials, g′'s table, the level's waits and polls, hart 1's counts and
the enables, with the two refuting counts (`*/future-without-alarm`,
`h/refuting`). Times are the hart's cycles; `rate` converts them.

Run it with `cargo hil run timer-facts --board <board>` under a lease.
