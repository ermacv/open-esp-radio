# ESP32-S31 bootstrap

The first-stage image: one reset root, bounded boot sequences, then stage two.

`src/entry.rs` declares the descriptor, payload and tuning resources and calls the start
(`src/start.rs`), which holds the order. The `profile` module forbids
unsafe code and has the values of this chip's start, their waits, each checked against the boot's
budget where it compiles, and the steps (`profile::steps`). What a start says and how it ends is the family's
([`oer-soc-espressif-family-platform-bootstrap`](../../family/platform/bootstrap/README.md)).
LP-fast comes from the tracked chip facts, generated with the register model's
named source. Neither the root nor chip knowledge depends on this crate.

## The order

`start::run` is the cold start, a call after a call: a driver's own, or one of `profile::steps`
where a driver is given several devices and the profile's values. The entry supplies the
layout, the payload and the tuning reference.
The root only splits owners. The start first holds the core beside the harts
(`LpCore::hold`): no reset of the harts' system resets it, so a
program of an image before may still write the retained memory. It then makes the
initial bounded timer latch check, creates the common boot deadline and lets that
core's last writes pass (`profile::LP_CORE_SLEEP`), and only then reads the
retained words and takes the console, which the chip compares with what is wanted and
sets up where it differs (`console <kept|set-up>` says which).
Before that it looks whether the program that ended asked for the widest reset
(`stage_word::asked`), and makes it at once (`watchdog::reset_all`).
It then selects LP-fast, contains secondary harts and opens the APM filters,
takes over watchdogs with RTC still armed, sets the bias reference
(`steps::bias_reference`: the code that the chip's maker measured, or the
reference's own calibration, made anew where it failed;
its line says whose, with the code and the calibrations that
the start made), applies brownout policy, takes
the L1 caches (`steps::take_caches`: the chip's driver holds the caches'
clocks open and writes each cache's arbitration, on the S31 as the vendor's loader does,
and compares their autoload with off, its known state, and turns it off where one is on;
`cache autoload <kept|autoload-stopped>` says which), takes
the flash controllers (`steps::take_flash`: the chip's flash driver
compares the controllers' words with its set-up and the flash clock with the start's;
under one suspended fetch, controllers that differ are reset and set up and
a clock that differs is written, so the flash leaves any PLL before one is
set up; `flash controllers <kept|set-up>, flash clock <kept|set-up>`
says which), brings up the CPU PLL with the regulators of the harts and of the LP system
at their known code first, brings up the PLL that the flash, the console and the radio run from, with the references that it feeds
(`steps::shared_pll`: one set-up whether that PLL ran or not, its calibration awaited; one that does not end
refuses the start), gives those regulators to the voltage monitor's loop on a chip
that carries its calibration (`steps::automatic_voltage`;
`core voltage <fixed|automatic>` says which, with the codes and the count a
millisecond behind the start, from which the loop moves on; the hand-off leaves the loop
running for the runtime, `AutomaticVoltage::hand_off`), chooses the level the PSRAM is supplied at
(`profile::psram_supply`;
`psram supply <computed|measured|refused>` says which, with the codes read
where the chip carries any), brings up the PSRAM and finds the point it is read at, with the
temperature sensor read beside the search
(a line has all of it; the runtime gets the same in the start's words,
`starts::psram_read`; a chip whose window is too narrow ends the start with
`psram-read-window`, the window and the sensor's code, and leaves them in those words for a
host that asks the dark board), puts the radio's power at its power-on value
(`RadioPower::rest`: a reset may keep it of the program before; it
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
two controllers), a device the start owns (`profile::FlashOwners`) and hands
to `steps::take_flash`, `Flash::map_image` and `steps::tune_flash`. The sweep
compares the image's tuning reference, read through the cache, with the same
pages read through the command port into the driver's own local, on the
bootstrap's stack.

The PSRAM is the chip's driver (on the S31, `drivers/psram` on the PSRAM's
IP blocks), called by `steps::psram`, which returns the
PSRAM's bytes, lent once. The MMU's window is a constant of the driver's
table, a failure gives the MMU's owner back, and the driver retires that
owner before it lends the slice. Copyable range observations grant no loan.
Staging retains the payload loan through publication and handoff.

The L1 caches are the chip's driver (on the S31, `drivers/cache` on
`ip/espressif/cache`). It suspends the fetch of core 0 through it around the
flash's set-up, where the take found a difference, and once around the whole
sweep, and lends the suspension to the flash's driver; it publishes the
staged code (`steps::publish`) and opens a secondary hart's bus
(`steps::open_secondary_fetch`). The PSRAM's driver is lent the
caches' sync engine and drops its window's lines after it mapped them.

LP-fast's source is selected by the chip's driver (`drivers/lp-clocks` on
`esp32s31/ip/lp-aon-clkrst`), called by `fast::select`.
The S31 slow clock is measured by the same driver (`drivers/lp-clocks`
on timer group zero's frequency counter, `ip/espressif/timg`, and its target word,
`CalibrationClock` of `esp32s31/ip/hp-sys-clkrst`), called by
`profile::measure_slow_clock`; the start prints the rate, hands it on to the
runtime beside the start's number (`stage_word::slow_clock`) and arms the RTC watchdog's
hold from it. The measurement is lent the watchdogs as taken over, which on the S31 keep timer group zero open until they are
armed. The driver's failure is the boot's
(`BootFailure::Wait` or `BootFailure::SlowClock`). Its last write before the jump feeds that watchdog and leaves it armed
(`BootWatchdogs::hand_off`), so no step of a start runs without one: the runtime
has the whole hold, nine seconds on the S31, until it arms its own.

The S31 brownout is the chip's driver (`drivers/brownout` on the detector's
unit, `ip/espressif/lp-ana`), called by `profile::apply_brownout` with
the profile's mode 0, threshold 7, reset and flash/RF power-down profile; its
failure is the boot's (`BootFailure`). No handler is installed and runtime
does not reconfigure the detector.

The analog bus is a device of the start (`boot::AnalogBus`): the
start owns it off, switches it on (`AnalogBus::on`) for each of
its two users and lends it on, by `&mut`, for that statement: for the
brownout's threshold, and for the PSRAM's whole start, whose driver writes
the memory PLL's values. Each driver is lent the master from it. The bus's
end switches it off. No user switches the bus on.
