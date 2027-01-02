# The chip's sleep

`oer-soc-espressif-esp32s31-sleep`: the chip asleep and back, under a program that runs from the PSRAM.
One operation, `sleep`, goes down the levels that its depth needs, asks the power unit, and comes back up in the reverse.

| Level | Needed for | Its end |
| --- | --- | --- |
| The interrupts of hart 0 masked | both depths | on again |
| The LP system's fast clock on the RC oscillator (`lp-clocks`, `RcFast`) | a deep one: the power unit and the watchdog work by it, and the crystal goes off | the crystal again |
| The harts on the crystal, their PLL off (`cpu-clock`, `OnCrystal`) | a deep one | the PLL calibrated, the harts on it |
| The fetch over the cache shut, the PSRAM out of its clocks (`Psram::unclocked`) | a deep one | the clocks, then the fetch |
| The power unit's request (`request`, on the words of `ip/pmu` and `ip/rtc-timer`) | both | woken, or refused |

Each level is a guard of its device's driver, so a step that is refused takes back those before it. Behind them the 480 MHz PLL is calibrated, and the system
timer, which stands in a deep sleep, goes forward by the time it missed.

What the caller holds, it shows by what it lends:

- the clock tree whole (`BootClockTree`): every share came back for it, the console's and the voltage loop's among them, so the
  console is off USB, the loop is stopped and nobody reads the flash;
- the radio's parts: the radio is at rest;
- the other hart (`Other`): hart 1 was never started, or it is held still (`held`), which the caller asks ahead of the sleep, whichever hart was the last to
  have nothing to do. Behind it the caller looks once more whether a task of its own hart was woken;
- timer group 0's alarm, off: the slow clock's counter lies in that group;
- its own task stack in the SRAM: the image's build refuses another.

Each way back is tried three times at the most, each within 50 ms (`TRIES`), far below the watchdog. What does not come is told:

- the harts' PLL, the LP clock or the 480 MHz PLL: `sleep` answers `Ended::Down` with what was observed. The program goes on from the PSRAM, on the
  crystal if need be, and there is no 160 MHz reference for what needs one. What follows is the program's word;
- the PSRAM's: there is nobody to return to, for the caller's code lies in it. The caller lends the way out, which does not return and lies in the
  SRAM (`oer_soc_espressif_esp32s31_composition::start::memory_without_clock`): it records the failed wait and resets the chip.

A sleep that nothing ends is ended by the RTC watchdog, which has to be told to count in a sleep.

**What a deep sleep costs**: 1.03 ms from its target to the program, of which the PSRAM takes 0.34, and 0.24 ms of measure ahead of it. No setting of
the interrupts or of the clocks is another behind it.

**A sleep ends ahead of the deadline that it is for**, by what the way back takes (`Piece::ending_by`, 1.5 ms).

**A sleep of minutes is a row of pieces** of five seconds at the most (`Piece`), each with its own measure: the slow clock moved by 0.6 % within two minutes, and the error of the row is half of
that times one piece. In pieces of five seconds two minutes came out 34 ms long. The watchdog, which counts through a sleep, asks for an end
every few seconds anyway.

**The slow clock is measured before each sleep**, 32 of its cycles against the crystal, 0.24 ms: the sleep's length, its waits and the time given
back are counted by that rate, and the answer has it. The RC oscillator goes with the temperature and the supply, so a rate of the start was half a
percent off within the day. A sleep whose measure fails is refused, and no level is gone down. The time given back is rounded down.

An interrupt whose alarm fell due in the sleep comes as the interrupts are on again, once.

In a shallow sleep the system timer counts on and is given nothing.

SOURCE: `HW_S31_DEEP_SLEEP_WAKES_20270102`, `HW_S31_SLEPT_TIME_GIVEN_BACK_20270102`, `HW_S31_DEEP_SLEEP_COSTS_A_MILLISECOND_20270102`,
`HW_S31_DEEP_SLEEP_CHANGES_NO_WORD_20270102`, `HW_S31_A_LONG_SLEEP_IN_PIECES_KEEPS_THE_TIME_20270102`.
