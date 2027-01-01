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
| an illegal instruction, in the second start of the row | the exception, with its registers and what the chip read after it; the reset of the whole chip | 3 |
| nothing feeds the watchdog | nothing recorded, the reset of the harts' system | 4 |
| an illegal instruction | the exception, the software's reset | 5 |
| nothing feeds the watchdog | nothing recorded, the reset of the whole chip | 6 |
| the program restarts the chip | the restart | 1 |
| an illegal instruction | the exception, the software's reset | 2 |
| it says it is well, then another | the exception, the software's reset: the failure is none of the row | 1 |
| nothing feeds the watchdog | nothing recorded, the reset of the harts' system | 2 |
| a fault of the program's own | the fault, by its reason, the software's reset | 3 |
| another, in the third start of its row | the fault, the reset of the whole chip: failures are counted, and not starts | 4 |
| well, then a load from an unmapped page of the flash's window | a load access fault at that address: the window is closed to the program | 1 |
| a load from the PSRAM's window past the memory | a load access fault at that address | 2 |
| well, then a load where no device is | a load access fault at that address, with the load's own instruction, which lies before `mepc` | 1 |
| well, then an illegal instruction inside an interrupt's handler | the exception as above, on the interrupt stack, and the whole chain of its calls | 1 |
| an illegal instruction, and the load above inside its handler, as the chip reads its interrupt blocks | the first exception's registers alone, the watchdog's reset of the harts' system, and both exceptions of the lock-up as the chip kept them | 2 |
| well, then a fault of the program's own | the fault, by its reason, and no lock-up | 1 |
| nothing feeds the watchdog, and nobody reads the console until the next start has long run | as the first time | 2 |
| the program restarts, and nine starts refuse one after the other | the start refused; the whole chip was reset after the second, the fourth and the eighth, by the software after every other | 10 |

A second case, `each-cut-is-answered`, cuts the port's power twelve times, and each start has
to say its Hello. The host finds the board with a reset of the bus, which takes what the
program had written and nobody had read; the console writes that again.

A third, `the-console-comes-back`, takes the console off USB and puts it back. Behind a restart
the program finds the console as wanted, since the restart does not reach it. Then the program
switches it off and on three times: each time it finds it otherwise and sets it up, the host
sees it go, and the same boot answers. Last the program restarts with the console off and its
clocks closed, which the bootstrap of the next start has to set up.

A fourth, `a-start-is-heard-before-its-console-is-on`, has two starts refuse one after the
other. Neither comes to its executor, so none switched its console on, and the second tells of
the first all the same, by the early writer.

A fifth, `a-failure-at-the-first-line-is-told`, has a program panic at its first line, and another
trap there, before either took anything over. Such a program has no right to the chip's reset
yet: the watchdog that its bootstrap handed on ends it, by the reset of the whole chip, which takes
the console off USB. The start behind it may find nobody at its console and keeps the record then.
It hangs, which leaves no record and lets the console stay, and the next start is heard. The
failure is told once in all, by its values: the place and the message of the one, the cause of the
other.

A hang has the narrow reset, which keeps where the program stood, but in a start whose last
start hung, or failed by its record without having called itself well. A start that came of the
whole chip's reset is clean, so its hang has the narrow one. A failure that is recorded has the
software's reset, and the whole chip's at the second behind another, the fourth, the eighth. The
console stays through the narrow reset, so the harness knows the new start by the boot that
answers. An end is judged by its time too: the watchdog's by its hold, and any other within two
seconds, since the loader's watchdog gives the same cause as an asked reset nine seconds later.
Each start says how long after the bootstrap's first step the program began, which has two
seconds for it. One that nobody reads takes longer than one that is read, or it says nothing.

Hart 0 stood somewhere after every reset but a power-on and the watchdog's of the whole chip,
which leave no word of it. The image has no hart 1, which is told as held. The chip keeps a
lock-up's record over the software's reset, as the step behind it shows, and the hart's counter
tells that it stood elsewhere; the next reset of the whole chip takes the record.

The two loads end differently. The flash's window is one range of the hart's memory
attributes, its unmapped pages with the mapped ones, and no hart hears of a load from a page
that nothing maps: the program goes on with a word that nobody wrote. Above the PSRAM the
attributes give no access, so there the load itself faults.

A case of its own, `a-stack-s-guard-speaks`, has a task call itself without an end. The first store
below its stack hits the guard's trigger: the next start is told a breakpoint in a task and where the
store went. A call without an end has no bound, so the image declares its task stack's size, and every
case here holds the stack against that size and not against a proof.

Every step is measured before any is judged. A start that ends in the bootstrap is not made
here: the host's tests of the retained words hold it.

A sixth, `the-supply-is-watched`, reads the brownout detector's control words behind a restart: the
program finds them as the bootstrap writes them, so its start says nothing of them. It switched the
detector off and on again, and the words were each time what was written. No supply is made to sink.

A case of its own, `the-gates-are-shut-alone`, shuts the bus monitor's clocks, the 160 MHz reference and the
240 MHz one, each for twelve seconds and no other meanwhile. The console answers without a pause under each and behind it, on the
same boot, and the program reads each gate as it was written. Before the 160 MHz gate shuts the program stops the
voltage's loop, which runs from it on a board with a calibration.

A case of its own, `the-harts-go-to-the-crystal-and-back`, has the harts leave their PLL for the crystal and the
PLL switched off, for twelve seconds, and brings them back by the bootstrap's own set-up, twice. The console
answers without a pause throughout. The hart counts its cycles against the system timer, so the rate
is measured and not read, and behind each return the clock's words are those the bootstrap left. The voltage's loop is stopped before and
started again behind, on a board with a calibration.

A case of its own, `the-baseband-pll-goes-off-and-back`, switches the 480 MHz PLL off for three seconds and
brings it back calibrated, twice, with the console off USB meanwhile. The program keeps the PLL's words from
before, its analog registers with them, in memory that a reset keeps, and the words behind the way back have to
be the same, but one that a radio writes, which comes back as the chip's own. What that is another case reads,
`the-baseband-pll-has-its-own-words`, which switches nothing off and cuts the power of the board. Where the console does not come back there is no second turn: the program's watchdog
ends it, and the next start tells the record. A board that stays silent has its port switched off and on. Behind
the case the flash runs from the crystal until the next start.

`the-baseband-pll-is-on-behind-every-start` switches nothing off. It has the board start behind a cut of its power, behind the
software's reset and behind the watchdog's two, and behind each reads the switches of the 480 MHz PLL with the end and the stop of its calibration, how
the program found its console, and what the bootstrap said of the flash's timing.
