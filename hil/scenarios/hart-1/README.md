# HIL hart-1 scenario

Whether tasks on two harts wake each other, and whether the data cache serves both, over
the probe [`esp32s31-hart-1`](../../probes/esp32s31-hart-1/README.md).

| Case | Asked of the hardware | Passes when |
|---|---|---|
| `wakes-cross` | a wake from another hart marks a task in SRAM and raises the software line of its hart, behind a `fence w, o`; that hart lowers the line, then takes the mark behind a `fence o, rw`. Does every wake come, with both harts at it? | of a million wakes each way at least half found a task that waited, no question took 5 ms, and every answer is its question's |
| `misses-beside-a-polling-hart` | hart 1 polls a word of the PSRAM whose address has bit 4 set; hart 0 reads a memory the data cache does not hold, 16 runs of 65 536 reads, in the image's arbitration, the loader's random one, and then in the one that holds a bus until its fetch ends. How long is the longest read? | in the image's arbitration every run ends, both memories lie in the PSRAM, hart 1 polled through it, and no read took 20 µs. The vendor knows a long read or an access fault beside such a poll, and no program of ours polls so: the case watches whether this chip shows it. What the held one does is a record |
| `both-harts-read-the-clock` | the system timer has one latch, which both harts strobe and read without rest, 8 runs of 250 000 reads of hart 0 and as many of hart 1 as it makes meanwhile. The driver's argument for two harts rests on how the latch behaves between them: is the time one? | no reading is before the hart's own last, none before one that the other hart had finished when it began, and none after what the hart's cycles since its last say the counter had reached. The readings that no round verified are a record |
| `a-walk-beside-a-walk` | hart 0 reads a memory the data cache does not hold, 16 runs of 65 536 reads alone and 16 while hart 1 walks one of its own, in turn. What does a second hart cost the first? | both memories lie in the PSRAM and hart 1 walked through each run of its kind. The cost is a record |
| `harts-beside-the-dma` | the DMA controller copies 2 MB from the SRAM to the PSRAM, back, and within the PSRAM, twelve times each: with both harts at rest, while hart 0 loads past the cache, and while both do. What does it cost the harts, and they it? | every copy ended without an error and outlasted hart 0's walk; behind the drop of its lines a hart reads what was copied, and the written lines beside the memory are whole; without the drop, with the harts at rest, it reads some of what was there before. The cost is a record |
| `the-cache-s-upkeep` | the data cache writes back 64, 1 536 and 16 384 octets, written and not, and drops as many, 64 times each, with hart 0 at rest and at loads past it. What does a work take, and a load meanwhile? | every work ended. The times are a record |
| `both-harts-write-the-whole-psram` | all 16 MiB written by both harts at once, a half each, and each half read by the other hart, four times, so that every bit holds both its values; the program's own place too, with the program copied away meanwhile. Does the memory hold what it is given, everywhere? | no word is read otherwise than it was written, and the program's place was among them; and one bit spoilt on purpose before is seen, once and at its address |
| `both-harts-wait` | each hart loads its own comparator and none writes a word of another's: both wait for the same instants, drawn at random 20 us to 2 ms apart, 8 000 a hart one by one and a million of eight waiters. Does every alarm come, with a load on both harts at one moment? | every wait ends, none before its instant and none 100 us after it. The latest is a record. A wait of the one waiter whose alarm did not come has nothing on hart 1 to end it, so the run ends the program |
| `starts-ends-and-starts` | hart 1's run ended and begun again a hundred times, each with questions both ways and a wait by its timer. Is a second run as the first? | every run ends and every answer is its question's; and after each, hart 1's own words are as before the first opened a line: the enable, attributes and level of its 48 lines, its 169 routes, `mtvec`, `mtvt`, `mscratch` and `mintstatus` |
| `ends-under-a-looking-hart` | hart 1 has a hundred thousand runs that do nothing, and hart 0 looks for the end of each without rest, not woken: does the next run wait for what the last end still does? | every run ends, none after 5 ms |
| `a-line-without-a-handler` | on each hart in turn, a line that the program's table has no row for is opened with a source that stands, which no driver can do. Does its one shared entry close it, and does the interrupted code go on? | the line is found closed each time it is opened, the hart answers, and the line is the one that is marked |
| `both-harts-trap` | both harts execute an illegal instruction at one instant, twenty times, or up to sixty while a hart never came first. Does the one that comes second leave the record and the reset to the first? | each next start is told one hart's exception, whole, and that hart read `0x03`, the cause of who reset the chip; the other reads `0x0c`, by which that path reset it before, or `0x03` too. A hart that never came first leaves the case without a verdict |
| `hart-1-stops-hart-0-and-locks` | after the host's reset, so that the watchdog has both its stages, hart 1 traps, stops hart 0 as each exception's handler does, and traps again inside the handler. What ends it, with the lock-up's own reset off? | the next start answers 11.9 to 16 s after the order, by the RTC watchdog's reset of the whole chip (`0x10`), and is told hart 1's first exception and no place of either hart |
| `a-hart-that-hangs` | nothing: the program notices by itself | the next start is told the program's own end, `hart-1-silent`, by a software reset, and an address where each hart stood |

What the first three records say on `s31-c` (`HW_S31_SYSTIMER_TWO_HARTS_20261225`,
`HW_S31_SYSTIMER_OWN_ALARMS_20261225`,
`HW_S31_WALK_BESIDE_A_WALK_20261225`): no reading of the clock ended unverified, and a load that
the data cache does not hold takes 157 cycles alone and 189 beside the other hart's walk. Of
a million waits a hart the latest ended 14 us after its instant. What the DMA
controller and the cache's upkeep cost is in `HW_S31_HARTS_BESIDE_THE_DMA_20261225` and
`HW_S31_CACHE_UPKEEP_20261225`.

The image's agent calls each start well with its first answer, so a failure that a case makes is
the first of its row, and its reset is the software's.

A question takes microseconds. Where a wake is lost its task waits for the next interrupt of
its hart; the next that is certain comes with the program's own question, a tenth of a
second later, or not at all, and then the run ends the program (`wakes-stuck`).

A run that passes shows that no wake was lost in it. It proves no order of the hardware.
