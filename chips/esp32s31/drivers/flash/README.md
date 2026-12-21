# Flash driver (ESP32-S31)

`oer-chips-esp32s31-drivers-flash` joins the module's flash
(`devices/spi-nor-flash`) to the flash's command port (`SPI1`, the block
`ip/spi1-mem-c`) where the chip's facts wire it. It is the bootstrap's
`FlashReader`: the flash owner lends it the command port's block for each
read.

- **The read** is the flash's read in the mode the ROM reads the first
  image in (`[rom.boot] first-image-mode`, rendered by
  `oer-chips-esp32s31-knowledge` as `FLASH_BOOT_MODE`). It is chosen at
  compile time, and a mode an image header cannot name does not build.
- **The chip select** is the module's (`FLASH_CHIP_SELECT`).
- **Each transaction's polls** run under the boot's one named wait, each
  from its own start: the port idle, then its start, then its end.
- **Continuous-mode bits.** A read refuses before it writes while the
  controller sends continuous-mode bits from its status word, as an
  earlier stage left it.
