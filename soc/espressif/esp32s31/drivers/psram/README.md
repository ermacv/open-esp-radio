# ESP32-S31 PSRAM driver

The board's octal PSRAM, brought up cold once by the bootstrap over the
PSRAM's IP blocks (`ip/espressif/spi-mem-s`'s controller and MMU, `ip/espressif/spi1-mem-s`'s command
port, `esp32s31/ip/iomux-mspi-pin`'s pads) and the clock tree's (`esp32s31/ip/hp-sys-clkrst`,
`esp32s31/ip/pmu`, `esp32s31/ip/hp-alive-sys`), mapped into its MMU window from its first page
and lent as one `&'static mut [u8]`.

`bring_up` is lent the devices (`PsramDevices`) and takes the
PSRAM MMU (`PsramMmu`, its one fixed-place owner) by value. It maps
the PSRAM's size through the family's `mmu::map`, makes the mapped memory, its
one unsafe site ([docs/unsafe.md](../../../../../docs/unsafe.md)), gives it to
the data cache's engine, which drops its lines and gives it back, and retires
the MMU's owner. Every failure before
the loan gives the owner back (`NotMapped`); one while the lines are dropped
keeps the memory, since the engine may still drop them. No public function makes a
slice from a range; the chip UI twins in `tests/chip-ui` hold it.

The memory PLL is powered with its calibration let run, and the end of the one that it makes
by itself is waited for; its running out stops nothing. Then the profile's analog values are
written over the bus the bootstrap lends (`MemoryPllAnalog`), each wait of each transaction
bounded (`psram-mpll-analog`). The calibration's end is asked once more
(`psram-mpll-calibration`, a typed boot failure) and the calibration stopped, the PLL has a
hold to be at its rate (`psram-mpll-rate`), and the controller's function clock is opened
before any command leaves. The driver's own page says where this departs from the vendor's
order.

**The read point** ([`read_point`](src/read_point.rs)) is searched for at each start, behind the
size and before the cache can reach the die. Test data, each block its own, are written through
the command port at the clock of the reads, and read back at each of the 31 points of the
vendor's walk over the pads' delays (`ReadPoint` of `esp32s31/ip/iomux-mspi-pin`) until the first
error. Behind each change of the pads the driver reads the die once for nothing: the first read behind
one may be wrong, the cache's too (`HW_S31_PSRAM_READ_BEHIND_A_CHANGE_20261227`). The longest run is the window, and its middle the point; a window narrower than the
profile's least refuses the start (`PsramStartFailure::ReadWindow`) with what was found. The
vendor goes on in that case, at an end of the walk. The phase of the strobe stands at the one he
keeps on our boards. The least width and the number of blocks (`ReadSearch`) are the bootstrap's.

**Out of its clocks under its program** ([`unclocked`](src/unclocked.rs)): `Unclocked` is a guard. Made of the lent
devices, it holds the pads, takes the controllers to the crystal, shuts their clocks and switches the memory PLL off; its end brings them back,
over and over until the PLL comes. The die keeps its content by its supply alone, with no half sleep
(`HW_S31_PSRAM_RESTS_UNDER_ITS_PROGRAM_20270102`). The module says who may hold it and why no dirty line of the data cache
wants to go meanwhile. The chip's start gives a program the devices (`Chip::adopt_with_psram`).

The profile (`PsramProfile::octal`) takes the board's size, the memory
PLL's analog values and the search. The PHY's supply is the level computed for 1.8 V, or one the
composition gives (`PsramProfile::with_supply`): where a level comes from the driver does not
know. The two bus clocks' divider (the memory
PLL's 500 MHz over the PSRAM's 250 MHz, divided in a const item) and the
latencies are the driver's. The window's base is the chip facts' rendered
`[memory] psram-window` (`oer-soc-espressif-esp32s31-knowledge`), its entries and page
field the unit's.

The bring-up is built for the chip and for the tests; its tests run it over
the register journal, the PSRAM answered by the command port's model.
