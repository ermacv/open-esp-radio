# Espressif staged bootstrap

`oer-soc-espressif-family-platform-bootstrap` owns flash entry, the application descriptor,
payload validation, relocation and the non-returning stage-two handoff.
It reaches the chip through `oer-soc-espressif-family-contracts-platform`; the S31 HAL
implements that contract. The mapping it leaves is the second stage's ground: that
stage holds no register of the PSRAM, of its cache or of its MMU.

The boot chain is ROM → ESP-IDF bootloader → flash bootstrap → stage two.
`cargo fw` encodes the pinned bootloader as DIO and the application as QIO,
using the chip's flash map. The bootstrap finds its payload through the flash
MMU, validates the stage-two header and CRC, copies PSRAM code and publishes
its caches before jumping. Peripheral owners do not cross that image boundary.

The entry (`entry.rs`) sets the stack, clears BSS and enables the FPU, then
programs the chip's PMA chain (`[pma-chain] ranges` of the chip facts, the
chain every hart's entry programs, rendered by this package's recipe from
the chip the port names), each write read back, without a lock: the ROM's
entries leave PSRAM unwritable. Its outcome reaches `bootstrap_main` in the
argument registers, and `startup::run` reports a write that did not read
back as `pma-readback` once the console is up. The PMA is configuration the
runtime inherits; nothing takes it down.

`startup::run` owns the cold-start order over the family's boot drivers.
The chip binding supplies a `BootProfile` (S31's `profile::S31` in `oer-soc-espressif-esp32s31-bootstrap`);
the image supplies its layout, payload and tuning reference.
The root only splits owners. The runner first holds the core beside the harts
(`BootProfile::hold_lp_core`): no reset of the harts' system resets it, so a
program of an image before may still write the retained memory. It then makes the
initial bounded timer latch check, creates the common boot deadline and lets that
core's last writes pass (`BootProfile::LP_CORE_SLEEP`), and only then reads the
retained words and takes the console, which the chip compares with what is wanted and
sets up where it differs (`console <kept|set-up>` says which).
Before that it looks whether the program that ended asked for the widest reset
(`stage_word::asked`), and makes it at once (`BootProfile::reset_all`).
It then selects LP-fast, contains secondary harts and initializes APM/TRNG,
takes over watchdogs with RTC still armed, sets the bias reference
(`BootProfile::bias_reference`: the code that the chip's maker measured, or the
reference's own calibration, made anew where it failed;
its line says whose, with the code and the calibrations that
the start made), applies brownout policy, takes
the L1 caches (`BootProfile::take_caches`: the chip's driver holds the caches'
clocks open and writes each cache's arbitration, on the S31 as the vendor's loader does,
and compares their autoload with off, its known state, and turns it off where one is on;
`cache autoload <kept|autoload-stopped>` says which), takes
the flash controllers (`BootProfile::take_flash`: the chip's flash driver
compares the controllers' words with its set-up and the flash clock with the start's;
under one suspended fetch, controllers that differ are reset and set up and
a clock that differs is written, so the flash leaves any PLL before one is
set up; `flash controllers <kept|set-up>, flash clock <kept|set-up>`
says which), brings up the CPU PLL with the regulators of the harts and of the LP system
at their known code first, holds the PLL that the flash, the console and the radio run from, with the references that it feeds
(`BootProfile::hold_shared_pll`), gives those regulators to the voltage monitor's loop on a chip
that carries its calibration (`BootProfile::automatic_voltage`;
`core voltage <fixed|automatic>` says which, with the codes and the count a
millisecond behind the start, from which the loop moves on; the hand-off leaves the loop
running for the runtime, `BootProfile::hand_off_voltage`), chooses the level the PSRAM is supplied at
(`BootProfile::psram_supply`;
`psram supply <computed|measured|refused>` says which, with the codes read
where the chip carries any), brings up the PSRAM and finds the point it is read at, with the
temperature sensor read beside the search
(a line has all of it; the runtime gets the same in the start's words,
`starts::psram_read`; a chip whose window is too narrow ends the start with
`psram-read-window`, the window and the sensor's code, and leaves them in those words for a
host that asks the dark board), puts the radio's power at its power-on value
(`BootProfile::rest_radio_power`: a reset may keep it of the program before; it
comes after the analog bus's last use, whose clock may end with it), maps the image, tunes
flash from the take's clock (a sweep that fails sets the controllers up
again, their reset first, and writes the start's clock), copies the image and
checks the copy's CRC, by a word at a time (where it is wrong the flash is read once more, and the
start ends by `source-crc` where that is wrong too, else by `destination-crc`), publishes code,
opens the instruction bus of each secondary hart the runtime's header names
as used (`runtime_harts`, the stage-two header's used-hart word; staging
refuses a word without the boot hart or with a hart outside the layout)
with the ROM's suspension and resumption of that hart's instruction cache,
which leave the data cache and its PSRAM lines as they are,
and feeds the RTC watchdog, which stays armed, immediately before the jump.
All waits keep their existing bounds under the same boot budget.

The flash is the chip's driver (on the S31, `drivers/flash` on the flash's
two controllers), a device the runner owns (`BootProfile::Flash`) and hands
to the binding's `take_flash`, `map_image` and `tune_flash`. The sweep
compares the image's tuning reference, read through the cache, with the same
pages read through the command port into the driver's own local, on the
bootstrap's stack.

The PSRAM is the chip's driver (on the S31, `drivers/psram` on the PSRAM's
IP blocks), called by the binding's `BootProfile::psram`, which returns the
PSRAM's bytes, lent once. The MMU's window is a constant of the driver's
table, a failure gives the MMU's owner back, and the driver retires that
owner before it lends the slice. Copyable range observations grant no loan.
Staging retains the payload loan through publication and handoff.

The L1 caches are the chip's driver (on the S31, `drivers/cache` on
`esp32s31/ip/cache`). The binding suspends the fetch of core 0 through it around the
flash's set-up, where the take found a difference, and once around the whole
sweep, and lends the suspension to the flash's driver; it publishes the
staged code (`BootProfile::publish`) and opens a secondary hart's bus
(`BootProfile::open_secondary_fetch`). The PSRAM's driver is lent the
caches' sync engine and drops its window's lines after it mapped them.

LP-fast's source is selected by the chip's driver (`drivers/lp-clocks` on
`esp32s31/ip/lp-aon-clkrst`), called by the binding's `BootProfile::select_lp_fast`.
The S31 slow clock is measured by the same driver (`drivers/lp-clocks`
on timer group zero's frequency counter, `ip/espressif/timg`, and its target word,
`CalibrationClock` of `esp32s31/ip/hp-sys-clkrst`), called by the binding's
`BootProfile::slow_clock`; the runner prints the rate, hands it on to the
runtime beside the start's number (`stage_word::slow_clock`) and arms the RTC watchdog's
hold from it. The binding is lent the watchdogs as taken over, which on the S31 keep timer group zero open until they are
armed. The driver's failure is the boot's
(`BootFailure::Wait` or `BootFailure::SlowClock`). Its last write before the jump feeds that watchdog and leaves it armed
(`BootProfile::hand_off_watchdogs`), so no step of a start runs without one: the runtime
has the whole hold, nine seconds on the S31, until it arms its own.

Where each hart stood when it was reset the mask ROM may keep (`BootProfile::stood`): the
runner says it (`hart 0 stood at`) and hands it on with the start's number. The place is a
fact of the ROM (`[rom] stood`), and a chip whose ROM keeps none has neither its region in the
bootstrap's link nor the line. It names the image's harts alone.

**Every line is one record** (`line`), a line of the host link by the lane 0: its text lies in
the bootstrap's ELF, and its values are numbers and words of closed sets. A wait's name alone goes
as text, since it stands beside its bound. `run` makes the console (`line::Console`) of the early
writer, the boot's clock and the name of the texts, and lends it to every step that says
something. The first line names the texts (`Stage`), and so does the line that ends a start, in the
bootstrap's one way out (`BootLog::last`), and any behind a loss: all within the wait of the line
that they stand before. A start that ended says that line again each second (`LAST_LINE_EVERY`),
the name of its texts with it, until the watchdog resets the chip, which nobody feeds: who opens
the console later reads why. It leaves the next start the step that refused and the reason too
(`stage_word::refuse`), both as numbers of texts beside the name of their table, and that one says
them behind its first line: in words, or, where its own texts are another image's, by the numbers.
That line is lost where the console closed with the reset, so the program has the same in how the
last start ended (`last::end`).
A bootstrap that enters the program leaves the program the name of its texts
and the number of the next frame (`stage_word::said`), so that a start is one sequence.

The panic handler has no console and is silent, and so is a hart that may not boot: the next
start tells the stage. The writer waits for a reader once a record. Nobody may be reading, on a
charger or with no program at the port, and then each line waits its whole time. So the lines
of a start are a closed list (`Line::ALL`), and the chip's profile checks where it compiles
that all of them, each at the longest wait, and the bring-up itself fit the boot's budget.

The S31 brownout is the chip's driver (`drivers/brownout` on the detector's
IP block, `esp32s31/ip/lp-ana`), called by the binding's `BootProfile::brownout` with
the binding's mode 0, threshold 7, reset and flash/RF power-down profile; its
failure is the boot's (`BootFailure`). No handler is installed and runtime
does not reconfigure the detector.

The analog bus is a device of the runner (`BootProfile::AnalogBus`): the
runner owns it off, switches it on (`BootProfile::analog_on`) for each of
its two users and lends it on, by `&mut`, for that statement: for the
brownout's threshold, and for the PSRAM's whole start, whose driver writes
the memory PLL's values. The chip's binding lends each driver the master from it. The bus's
end switches it off. No user switches the bus on.

All executable bootstrap code and ordinary constants stay in internal SRAM,
including out-of-line callees. Only explicit payload and tuning-reference
sections stay in flash. The linked-image audit enforces that placement;
the [staged layout](../../contracts/layout/README.md) defines the loader and
header contracts. Stage two adopts initialized memory without repeating cold
boot or changing its mapping.
