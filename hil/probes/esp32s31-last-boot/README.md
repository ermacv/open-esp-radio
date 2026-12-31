# last-boot

A program that ends as the host asks, once in each way that the next start is told of
([the service](../../services/last-boot/src/lib.rs)): it restarts and the start after it
refuses, it traps on an illegal instruction, it traps a second time inside the handler of
the first, it traps inside an interrupt's handler, it starves its watchdog, it ends by a fault of its own, it restarts the chip, it
loads from a page that nothing maps, in the flash's window or in the PSRAM's. It says it is
well when the host asks that. How the last start ended, and how many came in a row, answers
the base module of the HIL agent (`base/boot`).

It also takes its console off USB and puts it back, at once or over a restart, and says how it
found it.

It shuts one of the gates that a start leaves open, the 160 MHz reference's, the 240 MHz reference's or
the bus monitor's, for twelve seconds, and says how they stand. With nothing heard in that time, or as
long behind it, it keeps its hart until the watchdog resets the chip: a console that a gate killed comes
back by itself.

In the same way it takes the harts to the crystal, switches the CPU PLL off, and brings them back by the
driver's set-up that the bootstrap runs, with the voltage's loop stopped before and started again behind.

It switches the 480 MHz PLL off and brings it back in the same way, with its console off USB, since the console
runs from it. The record of that turn, the PLL's words before and behind it among them, lies in memory that a reset keeps. The
flash goes to the crystal by its driver's own take, whose code runs from SRAM, and stays there: the sweep of its timings is
the bootstrap's.

A second future has the owner of the cores: by it a program restarts the chip or ends by a
fault, and nothing else in the image can.

[The scenario](../../scenarios/last-boot/README.md) has the order and the verdict.
