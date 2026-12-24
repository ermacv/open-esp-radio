# How the last start ended

`cargo hil run last-boot -- --board <id>` makes each end of a program on the board and reads
what the next start is told: the cause of the reset, the end, and how many starts came in a
row. The board's hub port has to cut its power.

| Step | Told | Starts |
| --- | --- | --- |
| the port goes off and on | nothing recorded, a power-on | 1 |
| nothing feeds the watchdog | nothing recorded, the RTC watchdog's reset of the harts' system | 2 |
| nothing feeds it again | nothing recorded, the RTC watchdog's reset of the whole chip | 3 |
| nothing feeds it a third time | as the first time | 4 |
| it says it is well, then nothing feeds the watchdog | as the second time | 1 |
| the host resets the board | nothing recorded, the USB console's reset | 2 |
| nothing feeds the watchdog | as the first time | 3 |
| the program restarts, and the next start refuses | the start refused, by its reason | 2 |
| an illegal instruction | the exception, with its registers and what its hook read after it | 3 |
| nothing feeds the watchdog | nothing recorded, the RTC watchdog's reset of the whole chip | 4 |
| a fault of the program's own | the fault, by its reason | 5 |
| the program restarts the chip | the restart | 1 |
| it says it is well, then a fault | the fault | 1 |
| a load from an unmapped page of the flash's window | the load gave a word | 2 |
| a load from the PSRAM's window past the memory | a load access fault at that address | 3 |
| an illegal instruction inside an interrupt's handler | the exception as above, on the interrupt stack | 4 |
| an illegal instruction, and another inside its handler | the first exception as above, a lock-up of the CPU | 5 |

A hang has the narrow reset, which keeps where the program stood, but in a start whose last
start failed. The console stays through it, so the harness knows the new start by the boot that
answers, and the watchdog's time is judged by the loss of the console or the next start's first
word.

The two loads end differently. The flash's window is one range of the hart's memory
attributes, its unmapped pages with the mapped ones, and no hart hears of a load from a page
that nothing maps: the program goes on with a word that nobody wrote. Above the PSRAM the
attributes give no access, so there the load itself faults.

Every step is measured before any is judged. A start that ends in the bootstrap is not made
here: the host's tests of the retained words hold it.
