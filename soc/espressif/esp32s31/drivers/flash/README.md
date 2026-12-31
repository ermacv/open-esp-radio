# Flash driver (ESP32-S31)

`oer-soc-espressif-esp32s31-drivers-flash` owns the flash's two controllers, the
cache-side one (`SPI0`, the unit `ip/espressif/spi-mem-c`) and the command port
(`SPI1`, the unit `ip/espressif/spi1-mem-c`), and joins them to the module's flash
(`ip/jedec/spi-nor`) where the chip's facts wire it. The bootstrap
holds its `Flash` and calls, in this order, the take, the map of the image's
pages and the sweep of the timing.

- **At rest.** The reset, a set-up, the flash clock, a controller's clock
  and the delay path are written only while no transfer runs. The type says
  it: `SPI0`'s atoms for them are methods of its block's `Drained`, which
  exists only after the interface was closed and the controller read idle,
  and `SPI1`'s and the keeper's are called in one place, the driver's
  `AtRest`, which holds that proof. The end of the guard opens the
  interface, whatever ended it: a wait that ran out too.
- **The take.** One reset reaches both controllers, and it is a word of
  the clock tree's keeper (`esp32s31/ip/hp-sys-clkrst`), so one owner holds both
  blocks and is lent the keeper. Each block answers whether its words read
  as its set-up writes them, and the flash clock is compared with the
  start's (the crystal, undivided). All equal, the driver writes nothing
  (`Flash::compare` answers `Found::AsWanted`). Otherwise it answers the
  difference, whose set-up (`Difference::set_up`) takes the proof that core
  0's fetch is suspended (`Suspended` of `ip/espressif/cache`), which its caller made:
  1. it closes the cache's interface, so that no transfer enters;
  2. it waits, by a named wait with its own bound, for the cache-side
     controller at rest (every queue empty, its state machine idle). A
     controller that does not come to rest is not reset: the interface is
     opened again and the boot fails with the wait's name;
  3. where a controller differed, it pulses the reset;
  4. it writes both set-ups: the read, the clock, the chip-select times,
     the bytes an MMU entry maps and the cache's access of `SPI0`, the
     clock of `SPI1`, and no input timing in both, latched once;
  5. where the flash clock differed, it writes the keeper's word;
  6. it opens the interface, its last write. The ROM opens it before it
     writes the cache's read.

  The set-up holds no input timing: one an earlier stage left is a
  difference, and the sweep finds the timing after the take. The
  reset keeps the flash MMU's entries, which are not written, but not the
  bytes each maps.
- **What the reset changes and the set-up leaves.** `SPI1`'s
  `CTRL.RESANDRES` and `CTRL1.CS_HOLD_DLY_RES` are parameters of commands
  this port never starts (release from power-down, power-down,
  high-performance mode, program or erase suspend), and `SPI1`'s
  transaction words are each transaction's.
- **The sweep** (`Flash::tune`) moves the flash clock to 120 MHz and tries
  each candidate timing, first by a direct read of the flash's first 128
  bytes, then by a page of its own read through the cache. The middle of the
  longest run of at least three that pass is applied, and the pages no
  candidate read must then read back. The region is an array of pages, one a
  candidate and at least three more: another shape does not build. The
  controllers are brought to rest at the clock's change and at each timing.
  The whole sweep, the two reads of its reference among it, runs under one
  suspended fetch, whose proof it is lent; the pages read through the cache
  meanwhile are data. The reference is the call's own local: its stack holds
  the region's bytes.
- **The sweep's way back** is the take's set-up after the same wait and
  reset, then the start's clock, before the interface opens: nothing read
  before the sweep is written back. Without the controllers at rest neither
  is written.
- **The map** (`Flash::map_image`) is the family's mapping over the flash
  MMU's table, whose index and page are types: a page an entry cannot name
  and an entry past the table have no value.
- **The read** is the flash's read in the mode the ROM reads the first
  image in (`[rom.boot] first-image-mode`, rendered by
  `oer-soc-espressif-esp32s31-knowledge` as `FLASH_BOOT_MODE`), for the command
  port's transactions and for the cache's access alike. It is chosen at
  compile time, and a mode an image header cannot name does not build.
- **The chip select** is the module's (`FLASH_CHIP_SELECT`).
- **Each transaction's polls** run under the boot's one named wait, each
  from its own start: the port idle, then its start, then its end.
- **Continuous-mode bits.** The controllers send none from their status
  words: the take compares the bits, which the model lets no one write,
  and the reset clears them.

Its tests run the take, the reads, the map and the sweep over the journal
of register accesses, with the command port's model (`command_port` of `esp32s31/testing/models`), the caches'
(`ip/espressif/cache/model`), the controllers' reset as the stand showed it, and a cache-side controller
whose transfers end some reads after its interface is closed, or never. The
stand fails a write that needs the controllers at rest and does not find
them so.
