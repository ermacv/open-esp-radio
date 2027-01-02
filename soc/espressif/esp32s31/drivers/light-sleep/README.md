# Light sleep

`oer-soc-espressif-esp32s31-drivers-light-sleep`: the chip asleep and back, under a program that runs from the PSRAM.
One operation, `sleep`, goes down the levels that its depth needs, asks the power unit, and comes back up in the reverse.

| Level | Needed for | Its end |
| --- | --- | --- |
| The interrupts of hart 0 masked | both depths | on again |
| The LP system's fast clock on the RC oscillator (`RcFast`) | a deep one: the power unit and the watchdog work by it, and the crystal goes off | the crystal again |
| The harts on the crystal, their PLL off (`OnCrystal`) | a deep one | the PLL calibrated, the harts on it |
| The fetch over the cache shut, the PSRAM out of its clocks (`Psram::unclocked`) | a deep one | the clocks, then the fetch |
| The power unit's request (`oer_soc_espressif_family_drivers_pmu::sleep`) | both | woken, or refused |

Each level is a guard, so a step that is refused takes back those before it. Behind them the 480 MHz PLL is calibrated, and the system
timer, which stands in a deep sleep, goes forward by the time it missed.

What the caller holds, it shows by what it lends:

- the clock tree whole (`BootClockTree`): every share came back for it, the console's and the voltage loop's among them, so the
  console is off USB, the loop is stopped and nobody reads the flash;
- the radio's parts: the radio is at rest;
- hart 1's parts: it was never started;
- its own task stack in the SRAM: the image's build refuses another.

A PLL that does not come back keeps the hart, and the watchdog ends it. The watchdog has to be told to count in a sleep.

**The time given back is as good as the slow clock's rate.** The bootstrap measures it once. In one night's runs on one board it was told from 142 946 to
143 684 Hz, half a percent, so a second slept may come back some milliseconds wrong. How old a rate may be is the caller's to say. The time
is rounded down.

An interrupt whose alarm fell due in the sleep comes as the interrupts are on again, once.

SOURCE: `HW_S31_DEEP_SLEEP_WAKES_20270102`.
