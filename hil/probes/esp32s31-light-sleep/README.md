# light-sleep

A program that sleeps lightly as the host asks
([the service](../../services/light-sleep/src/lib.rs)): so often, so long. Its console is off USB
meanwhile, its voltage's loop stopped and its interrupts masked. Hart 0 takes the chip to sleep, with no radio; hart 1 has one
task, which does what hart 0 asks of it, and is held still for each sleep.

What it did lies in memory that a reset keeps, a mark ahead of each sleep and its end behind it: the
program tells it when it is back, and the next start does where a sleep did not end. The RTC watchdog
counts through the sleeps, so that one which nothing ends is ended by it.

The sleep is the chip's driver's ([light-sleep](../../../soc/espressif/esp32s31/sleep/README.md)). A program whose console does not come back behind its sleeps ends itself by the watchdog after half a minute unasked, so that the next
start has the record.

It also takes the PSRAM that it runs from out of its clocks and back with no sleep between, which it does from
code in the SRAM. Both harts' stacks lie there for that.

[The scenario](../../scenarios/light-sleep/README.md) has the order and the verdict.
