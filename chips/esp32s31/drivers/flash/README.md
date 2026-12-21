# Flash driver (ESP32-S31)

`oer-chips-esp32s31-drivers-flash` owns the flash's two controllers, the
cache-side one (`SPI0`, the block `ip/spi-mem-c`) and the command port
(`SPI1`, the block `ip/spi1-mem-c`), and joins them to the module's flash
(`devices/spi-nor-flash`) where the chip's facts wire it. It is the
bootstrap's `FlashDriver` (`Flash`) and `FlashReader` (`BootReader`).

- **The take.** One reset reaches both controllers, and it is a word of
  the clock tree's keeper (`ip/hp-sys-clkrst`), so one owner holds both
  blocks and is lent the keeper. Each block answers whether its words read
  as its set-up writes them. Equal in both, the driver writes nothing.
  Otherwise, under the suspended fetch the family gives it:
  1. it closes the cache's interface, so that no transfer enters;
  2. it waits, by a named wait with its own bound, for the cache-side
     controller at rest (every queue empty, its state machine idle). A
     controller that does not come to rest is not reset: the interface is
     opened again and the boot fails with the wait's name;
  3. it pulses the reset, which takes the proof of that rest;
  4. it writes both set-ups: the read, the clock, the chip-select times,
     the bytes an MMU entry maps and the cache's access of `SPI0`, the
     clock of `SPI1`, and no input timing in both, latched once;
  5. it opens the interface, its last write. The ROM opens it before it
     writes the cache's read.

  The set-up holds no input timing: one an earlier stage left is a
  difference, and the family's sweep finds the timing after the take. The
  reset keeps the flash MMU's entries, which are not written, but not the
  bytes each maps.
- **What the reset changes and the set-up leaves.** `SPI1`'s
  `CTRL.RESANDRES` and `CTRL1.CS_HOLD_DLY_RES` are parameters of commands
  this port never starts (release from power-down, power-down,
  high-performance mode, program or erase suspend), and `SPI1`'s
  transaction words are each transaction's.
- **The flash clock** is the keeper's word: the driver compares it with
  the start's (the crystal, undivided) and writes it by itself, with no
  reset.
- **The sweep's way back** is the same set-up after the same wait and
  reset, then the start's clock: nothing read before the sweep is written
  back. Without the controller at rest neither is written.
- **The read** is the flash's read in the mode the ROM reads the first
  image in (`[rom.boot] first-image-mode`, rendered by
  `oer-chips-esp32s31-knowledge` as `FLASH_BOOT_MODE`), for the command
  port's transactions and for the cache's access alike. It is chosen at
  compile time, and a mode an image header cannot name does not build.
- **The chip select** is the module's (`FLASH_CHIP_SELECT`).
- **Each transaction's polls** run under the boot's one named wait, each
  from its own start: the port idle, then its start, then its end.
- **Continuous-mode bits.** The controllers send none from their status
  words: the take compares the bits, which the model lets no one write,
  and the reset clears them.

Its tests run the take and a failed sweep over the journal of register
accesses, with the command port's model (`ip/spi1-mem-c/model`), the
controllers' reset as the stand showed it, and a cache-side controller
whose transfers end some reads after its interface is closed, or never.
