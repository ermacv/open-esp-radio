# How the last start ended

`cargo hil run last-boot -- --board <id>` makes each end of a program on the board and reads
what the next start is told: the cause of the reset, the end, and how many starts came in a
row. The board's hub port has to cut its power.

| Step | Told | Starts |
| --- | --- | --- |
| the port goes off and on | nothing recorded, a power-on | 1 |
| the program restarts, and the next start refuses | the start refused, by its reason | 2 |
| an illegal instruction | the exception, with its registers and what its hook read after it | 3 |
| nothing feeds the watchdog | nothing recorded, the RTC watchdog | 4 |
| a fault of the program's own | the fault, by its reason | 5 |
| the program restarts the chip | the restart | 1 |
| it says it is well, then a fault | the fault | 1 |
| an illegal instruction, and another inside its handler | the first exception as above, a lock-up of the CPU | 2 |

Every step is measured before any is judged. A start that ends in the bootstrap is not made
here: the host's tests of the retained words hold it.
