# How the last start ended

`cargo hil run last-boot -- --board <id>` makes each end of a program on the board and reads
what the next start is told: the cause of the reset, where each hart stood, the end, and how
many starts came in a row. The board's hub port has to cut its power.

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
| an illegal instruction, the second failure in a row | the exception, with its registers and what its hook read after it; the reset of the whole chip | 3 |
| nothing feeds the watchdog | nothing recorded, the RTC watchdog's reset of the whole chip | 4 |
| an illegal instruction | the exception, the software's reset | 5 |
| another | the exception, the reset of the whole chip | 6 |
| it says it is well, then an illegal instruction | the exception, the software's reset | 1 |
| nothing feeds the watchdog | nothing recorded, the reset of the harts' system | 2 |
| the program restarts the chip | the restart | 1 |
| a fault of the program's own | the fault, by its reason | 2 |
| well, then a load from an unmapped page of the flash's window | the load gave a word | 1 |
| a load from the PSRAM's window past the memory | a load access fault at that address | 2 |
| well, then an illegal instruction inside an interrupt's handler | the exception as above, on the interrupt stack | 1 |
| an illegal instruction, and the load above inside its handler | the first exception as above, the watchdog's reset of the harts' system, and both exceptions of the lock-up as the chip kept them | 2 |
| well, then a fault of the program's own | the fault, by its reason, and no lock-up | 1 |

A hang has the narrow reset, which keeps where the program stood, but in a start whose last
start hung or failed. A failure that is recorded has the software's reset, and the whole
chip's where it is the second of a row. A start that called itself well is no failure to the
one after it. The console stays through it, so the harness knows the new start by the boot that
answers, and the watchdog's time is judged by the loss of the console or the next start's first
word.

Hart 0 stood somewhere after every reset but a power-on and the watchdog's of the whole chip,
which leave no word of it. The image has no hart 1, which is told as held. The chip keeps a
lock-up's record after the last step too, and the hart's counter tells that it stood
elsewhere.

The two loads end differently. The flash's window is one range of the hart's memory
attributes, its unmapped pages with the mapped ones, and no hart hears of a load from a page
that nothing maps: the program goes on with a word that nobody wrote. Above the PSRAM the
attributes give no access, so there the load itself faults.

Every step is measured before any is judged. A start that ends in the bootstrap is not made
here: the host's tests of the retained words hold it.
