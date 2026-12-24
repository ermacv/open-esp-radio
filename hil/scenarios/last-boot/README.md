# How the last start ended

`cargo hil run last-boot -- --board <id>` makes each end of a program on the board and reads
what the next start is told: the cause of the reset, the end, and how many starts came in a
row. The board's hub port has to cut its power.

| Step | Told | Starts |
| --- | --- | --- |
| the port goes off and on | nothing recorded, a power-on | 1 |
| the program restarts, and the next start refuses | the start refused, by its reason | 2 |
| an illegal instruction | the exception, with its registers | 3 |
| nothing feeds the watchdog | nothing recorded, the RTC watchdog | 4 |
| a fault of the program's own | the fault, by its reason | 5 |
| the program restarts the chip | the restart | 1 |
| it says it is well, then a fault | the fault | 1 |
| a load from an unmapped page of the flash's window | a load access fault at that address | 2 |
| a load from the PSRAM's window past the memory | a load access fault at that address | 3 |

The two loads ask different things. Every hart may read the whole window of the flash, so
the first load reaches the cache, which finds no page: whether the hart hears of it is the
mode of `CACHE.L1_CACHE_ACS_FAIL_CTRL`. The memory attributes of a hart end where the part's
PSRAM ends, so the second is refused before the cache.

Every step is measured before any is judged. A start that ends in the bootstrap is not made
here: the host's tests of the retained words hold it.
