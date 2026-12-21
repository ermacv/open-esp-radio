# Espressif staged bootstrap

`oer-chips-family-platform-bootstrap` owns flash entry, the application descriptor,
payload validation, relocation and the non-returning stage-two handoff.
It reaches the chip through `oer-chips-family-platform-port`; the S31 HAL
implements that contract. The board crate supplies mapping adoption and
links no runtime.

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
The chip binding supplies a `BootProfile` (S31's `profile::S31` in `oer-chips-esp32s31-platform-bootstrap`);
the image supplies its layout, payload, tuning reference and SRAM scratch.
The root only splits owners. The runner installs the console and starts the
initial bounded timer latch check before creating the common boot deadline.
It then selects LP-fast, contains secondary harts and initializes APM/TRNG,
takes over watchdogs with RTC still armed, applies brownout policy, takes
the flash controllers (`flash::take`: the chip's flash driver compares the
controllers' words with its set-up and the flash clock with the start's;
under one suspended fetch, controllers that differ are reset and set up and
a clock that differs is written, so the flash leaves any PLL before one is
set up; `OER_BOOT flash-start=<kept|set-up> flash-clock=<kept|set-up>`
says which), brings up the CPU PLL and PSRAM, stages and checks CRCs, tunes
flash from the take's clock (a sweep that fails sets the controllers up
again, their reset first, and writes the start's clock), publishes code,
opens the instruction bus of each secondary hart the runtime's header names
as used (`runtime_harts`, the stage-two header's used-hart word; staging
refuses a word without the boot hart or with a hart outside the layout)
with the ROM's suspension and resumption of that hart's instruction cache,
which leave the data cache and its PSRAM lines as they are,
and disables RTC immediately before the jump. Staging precedes flash tuning.
All waits keep their existing bounds under the same boot budget.

The boot reads the flash through the chip's driver (on the S31,
`drivers/flash` on the flash's command port, `ip/spi1-mem-c`), the
binding's `BootProfile::FlashReader`: the flash driver
(`BootProfile::Flash`) lends it its command port's block for each read,
and it runs the flash's read in the mode the
ROM reads the first image in, a fact of the chip, as an
`oer-portable-command-port` transaction.

The PSRAM is the chip's driver (on the S31, `drivers/psram` on the PSRAM's
IP blocks), called by the binding's `BootProfile::psram`, which returns the
PSRAM's bytes, lent once. The family's `psram::map` alone makes the affine
`MappedPsram<R>`; failure retains that same owner. The driver's adapter fixes
its physical MMU window, and the driver retires the MMU's owner before it
lends the slice. Copyable range observations grant no loan. Staging retains
the payload loan through publication and handoff.

The S31 slow clock is measured by the chip's driver (`drivers/slow-clock`
on timer group zero's frequency counter, `ip/timg`, and its target word,
`CalibrationClock` of `ip/hp-sys-clkrst`), called by the binding's
`BootProfile::slow_clock`; the runner prints the rate and arms the RTC
watchdog's hold from it. The driver's failure is the boot's
(`BootFailure::Wait` or `BootFailure::SlowClock`).

The S31 brownout is the chip's driver (`drivers/brownout` on the detector's
IP block, `ip/lp-ana`), called by the binding's `BootProfile::brownout` with
the binding's mode 0, threshold 7, reset and flash/RF power-down profile; its
failure is the boot's (`BootFailure`). No handler is installed and runtime
does not reconfigure the detector.

The analog bus is a device of the runner (`BootProfile::AnalogBus`, the
family's `analog::AnalogBus`): the runner owns it off. For the brownout's
threshold it switches the bus on and lends it on, by `&mut`, for that
statement; the chip's binding lends the brownout's driver the master from
it. To the PSRAM's driver it lends the bus off; the driver
switches it on for its one write, the memory PLL's analog setting before the
PLL is powered (the value the binding's profile carries), so the bus is off
for the rest of the PSRAM start.
The bus's end switches it off. No user switches the bus on.

All executable bootstrap code and ordinary constants stay in internal SRAM,
including out-of-line callees. Only explicit payload and tuning-reference
sections stay in flash. The linked-image audit enforces that placement;
the [staged layout](../layout/README.md) defines the loader and
header contracts. Stage two adopts initialized memory without repeating cold
boot or changing its mapping.
