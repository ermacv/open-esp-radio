# The chip sleeps lightly and comes back

`cargo hil run light-sleep -- --board <id>` has the chip sleep over the probe `esp32s31-light-sleep`. The
board's hub port has to cut its power: a chip that sleeps and is reached by nothing comes back by that alone.

The case `the-way-home` shows first that the port does, then that the console leaves USB and comes back with no sleep
between. Then the chip sleeps three times with its target ten minutes away. The RTC watchdog, which counts
through the sleep, resets it, and the next start tells a sleep that began and did not end, with the cause
of the reset.

The case `the-psram-rests` has no sleep. The program, whose code and data lie in the PSRAM, takes it out of its clocks and back a
hundred times for 1 ms and as often for 100 ms. Before each turn it writes 256 KiB of a pattern, four times what the data cache holds,
and behind it reads them: no word may be wrong, and the same boot has to answer.

In the case `a-shallow-sleep-wakes` the harts stall alone, ten times for a second; the system timer counts through each, and is given nothing. In `a-deep-sleep-wakes` the PLLs and the crystal go off:
once for a second, then a hundred times each for 10 ms, 100 ms and a second. `a-thousand-deep-sleeps-wake` has a thousand of 10 ms. Each sleep has to
be ended by its timer, on one boot, with no word of the pattern wrong. The harness compares the device's clock with its own, so the time
that the system timer stood has to be given back to it.

In `an-alarm-that-falls-due-in-a-sleep-comes-once` an alarm of the system timer is armed for the middle of a deep sleep, and has to come once, at once behind it.
One armed for a minute ahead does not come.

Four cases have both harts at work. In each hart 1 is never held while it works, no wake of either hart is slept over, and one boot answers.

| Case | What the harts do |
|---|---|
| `both-harts-keep-their-memory` | a thousand sleeps of 10 ms; hart 1 writes 64 KiB of the PSRAM ahead of each and finds them behind it |
| `a-wait-of-the-other-hart-falls-due-in-a-sleep` | a wait of hart 1's ends the sleep that hart 0 would have had for longer, a hundred times; then one that falls due a minute ahead does not come |
| `the-chip-sleeps-where-both-harts-rest` | hart 1 works three of each ten milliseconds and hart 0 seven of each eleven; the chip sleeps where both rest, and hart 1 begins each turn in its time |
| `no-wake-of-either-hart-is-slept-over` | 60 000 times hart 0 wakes hart 1's task and asks to hold it right behind, and that task wakes hart 0's as its last word; the distance of the two is another each time |
