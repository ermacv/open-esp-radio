# The chip sleeps lightly and comes back

`cargo hil run light-sleep -- --board <id>` has the chip sleep over the probe `esp32s31-light-sleep`. The
board's hub port has to cut its power: a chip that sleeps and is reached by nothing comes back by that alone.

The case `the-way-home` shows first that the port does, then that the console leaves USB and comes back with no sleep
between. Then the chip sleeps three times with its target ten minutes away. The RTC watchdog, which counts
through the sleep, resets it, and the next start tells a sleep that began and did not end, with the cause
of the reset.
