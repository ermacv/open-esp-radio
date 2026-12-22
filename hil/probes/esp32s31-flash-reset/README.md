# esp32s31-flash-reset

What the flash controller's reset clears (tasks/711, Q-C3): the reset pair
of `HP_SYS_CLKRST.FLASH_CTRL0` (`REG_FLASH_AXI_RST_EN`,
`REG_FLASH_APB_RST_EN`), which the vendor never writes after the ROM; and
the flash driver's take after it (B2). The
host program, its order and verdicts are the scenario
[`flash-reset`](../../scenarios/flash-reset/README.md); the messages are
the service `oer-hil-services-flash-reset`.

The image is a staged boot with the boot hart's thread-mode executor, the
RTC watchdog's feed and the HIL console (`console = "hil"`). It takes from
the runtime's adoption the flash controllers' partitions at rest
(`Hardware::flash`: SPI0, the cache's side; SPI1, the command port) and the
clock tree's keeper (`Hardware::clocks`) and the cache's owner
(`Hardware::cache`), and answers nine requests:

| Endpoint | Answer |
|---|---|
| `flash-reset/read-words` | SPI0's `CTRL`, `USER`, `USER1`, `USER2`, `RD_STATUS`, `CLOCK`, `DIN_MODE`, `DIN_NUM` and SPI1's `CTRL`, `CLOCK`, `USER`, `USER1`, `USER2`, `TIMING_CALI`, each whole (`record-words`); SPI0's `CTRL1`, `CTRL2` and `TIMING_CALI` by their fields (a write-trigger lane keeps them from a whole word's record); `FLASH_CTRL0`'s resets and their `FORCE_NORST` |
| `flash-reset/read-record` | 32 of one controller's recorded words, by the service's list: every word of SPI0 and SPI1 the register model admits to a record, but the manual encryption's and the MMU's content |
| `flash-reset/pulse` | the pair asserted, then released, and the words read, all with the hart's interrupts masked; the masked stretch's cycles. Not pulsed if a reset is held out |
| `flash-reset/read-mmu` | 64 of the flash MMU's 1024 entries (`MMU_ITEM_CONTENT`) |
| `flash-reset/read-flash` | one word through the flash's window, at an offset of the page an entry maps |
| `flash-reset/take` | the flash driver's take (`Flash::take` of `oer-chips-esp32s31-drivers-flash`), then the same take once more, with the hart's interrupts masked: what each found of the controllers' words and of the keeper's flash clock; the masked stretch's cycles |
| `flash-reset/read-shut` | one flash page's 64 words read by the command port and by loads through the MMU's first free entry, once with core 0's instruction fetch suspended; how it ended. The words go to the record |
| `flash-reset/read-shut-record` | the record of the last such request, of this boot or an earlier one: the step reached, the instruction bus read back while shut and after its opening, the words that equal the command port's, the first that does not, the cycles |
| `flash-reset/read-page` | the recorded words of one of its reads |

The pulse is one `#[hot(1)]` function (SRAM code). The runtime's code and
stacks lie in PSRAM, which is reached through the cache: the cache is not
stopped, and nothing the probe runs reads the flash's window but the one
request that does. The stretch is 101 instructions (the image's
stretch report), two writes and nineteen reads over the peripheral bus,
with nothing reached outside SRAM (its hot-reach report); its measured
cycles are in the answer. A read through the
window after the reset may not come back: the scenario names it.

The take is one `#[hot(1)]` function too. The driver is made of the
controllers' parts and keeps them, since a block gives no part back: from
the take on, the three requests that read or reset the controllers answer
`Driven`, and the read through the window alone goes on. The fetch the
take suspends is, in this image, nothing: no code lies in the flash (the
runtime's is in PSRAM, the take's in SRAM) and the interrupts are masked,
so the suspension's registers are a stand-in that writes no word and reads
every engine idle. The rest is the product's code, unchanged: the driver
closes the cache's interface, waits under the bootstrap's own bound for
the controller at rest, resets, writes both set-ups and the keeper's
clock, and opens the interface. The waits' clock is the hart's cycles, and
a take whose wait ran out answers `Failed`.

The shut reads (Q3) ask whether a load reads the flash while core 0's
instruction bus to the cache is shut, by the bootstrap's own
`suspend_fetch` and `resume_fetch`. The entry maps one flash page and then
another and stays mapped, so that the next request takes another entry, and the lines are dropped before the loads, so that a line the
cache kept answers with other words. The function that suspends is
`#[hot(1)]`: the runtime's code is fetched over the bus it shuts. Before it
opens the bus it writes what it read to a record in the retained memory
(`retained_static!`), since its return into the PSRAM's code may fault; the
next boot gives the record back. After the resumption it reads the bus's
word back and, if asked, lets 20 us pass. The masked stretch holds off the
console, the alarm and the watchdog's feed for the reads and that settle,
and at the worst for the suspension's own waits. The parts are the blocks'
from the first such request on.
