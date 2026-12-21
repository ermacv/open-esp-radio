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
  Otherwise it pulses the reset and writes both set-ups: the read, the
  clock and the chip-select times of `SPI0`, the clock of `SPI1`. The
  reset clears the flash's input timing, which the family's sweep finds
  again after the take; the flash MMU is kept by the reset and not
  written.
- **The flash clock** is the keeper's word: the driver compares it with
  the start's (the crystal, undivided) and writes it by itself, with no
  reset.
- **The sweep's way back** is the same set-up after the same reset, then
  the start's clock: nothing read before the sweep is written back.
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
accesses, with the command port's model (`ip/spi1-mem-c/model`) and the
controllers' reset as the stand showed it.
