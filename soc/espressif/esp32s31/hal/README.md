# ESP32-S31 HAL

Owners and hardware atoms over the thin PAC (docs/architecture.md,
"Layers"): the reset root and its partitions, typestate, register atoms,
fixed sourced vendor write series, interrupt routing, implementations of the
family drivers' register ports and of the platform contracts, and the typed
DMA addresses with the placement of statics in their window. A sequence that waits, polls, retries or decides on a read value
is driver code. The analog bus is the IP block
`oer-soc-espressif-esp32s31-ip-i2c-ana-mst-block`: its device (the master and the
command memory) and its whole transactions. Each transaction is a plain
function lent the master by `&mut` and given its caller's wait by value; each of its waits (an idle
host before a command's start, the command's completion) is a copy of it,
counted from its own start, so a byte takes two and a field write four. The
wait's kind and bound stay the caller's (the PHY's 20 µs observation
settle, the boot's `bod-threshold` poll under the boot deadline). An address reaches a transaction routed
by construction, a `Request` made in a const item.

`root` claims the chip and splits its partitions. `platform` holds the chip
bindings: the hart geometry, core control, each hart's interrupt grant and
controller and the family platform contracts (`platform::Port`); `cores`
holds the fatal path's stop, the software reset and the secondary launch.

The CLIC is context-relative: each hart reaches its own at one address
(`HW1_S31_CLIC_20261026`), and the PAC claims its parts once per hart. The
root pairs each hart's CLIC parts with that hart's route bank in one
`InterruptGrant` (hart 0's in `InterruptBlocks`, hart 1's in the
`LaunchPermit`, which the launch hands to hart 1). A grant reads and writes
nothing until `into_controller`, which takes the proof of its own hart
(`OnHart`); the controller (`InterruptController`, hart 1's
`Hart1Controller`) is `!Send`. The staged runtime calls it in each hart's
handoff. Hart 0's level bits are set when the root splits the partition on
the boot hart, hart 1's when hart 1 makes its controller. Each hart's
pending bytes lie in one static place that its grant holds for its
controller; the image reaches them only as hart 0's `PendLines` (in `Hardware`), which gives the pend
handle of a line fixed at build (`LinePend`) and nothing else: no clear,
no index made at run time, no access to the part. Beside them lies hart 1's way to hart 0's
pending bytes, its window (`CLIC_OTHER`), by which a level's task of hart 0 is woken from hart 1. Ordinary blocks are `peripherals::<block>`:
`aes`, `analog_bus`, `efuse`, `entropy`, `reset_cause`, `software_interrupt`,
`system_timer`, `temperature_sensor`, `timer_group` and `usb_serial_jtag`. `system`
is above every other module and joins them: the reset root (`root`), the harts (`cores`), the platform port (`platform`), the memory map's
windows and the statics of the DMA window (`memory`; the `dma_static!` macro is
exported at the crate root) and the bootstrap's owners with the console's early writer (`boot`). `places` says where each
block lies. `power` holds the
modem clock accounting (`clock`) and the PMU sleep (`sleep`). `radio` holds the radio's root and its split (`partitions`), the radio's clocks
(`clocks`), what an operation of the PHY is lent (`owner`), the PHY's registers
(`phy`) and Wi-Fi's hardware (`ieee80211`). The root drops the PAC's owners of their
blocks at its claim, as it drops the PMU wake observer, and the shared radio
drops the Bluetooth and IEEE 802.15.4 baseband words; the domain keeps no
BTBB membership and no Bluetooth low-power timer clock.

The modules use each other in one direction: `types`, `places` and `power`, then `peripherals`,
then `radio`, then `system`.

Production files that wait, poll or run on deadlines are a per-file list
with exact marker counts in `oer-tools-test-layers`
([layer tests](../../../../tools/test/layers/README.md)): the boot policy and waits in
`system::boot`, and the entropy read gap and the looks behind a new start in
`peripherals/entropy.rs`. The list only shrinks; no
new file joins it. The scan does not find driver code without such a marker.

Wi-Fi's level (`radio::ieee80211::client`) is one guard over what lends the
radio's clocks (`LendsRadio`), which the session is over the PHY's guard: `WifiOff::on` powers Wi-Fi up and holds its
modem clocks for the length of a body, and every way out of the body takes them
down. Behind the clocks it closes the WDEVPWR interrupt bank, whose enable lies
outside the reset of the MAC's block. The body is given the MAC's part, whose type says what its block is, and
gives it back off (`MacAtRest`), with no operation: a MAC whose core is open comes back only through its
halt and its block's reset.

The reset of the Wi-Fi MAC's block is that level's to ask (`WifiOn::first_reset`, and
`WifiOn::reset_halted` after every stop): the clocks lend the line `RST_WIFIMAC`, and in the same operation whoever has words inside
the block writes them back (`LendsRadio::write_back`, the PHY's by `PhyPartition::write_back_in_the_mac`). The MAC at its reset is the proof: it alone is prepared
(`ResetMac::begin_cold_start`), and the ring's release borrows it.

No owner of common power exists. Wi-Fi's power-up, written only while its
module's clocks are held (`WifiClocked`), is its own two things:
the clock gate of its power's block (`CLK_WIFIPWR_EN`) and its low-power clock (at its reset values after its
power-down). The baseband is reset at its clock's first hold and the MAC by
`WifiOn::first_reset`, each before its first use. Every
field the radio's modules share is written only by the modem clock
accounting, at its first hold and its last release: the modem's register bus
clock, the active ICG code and the ICG maps are its edge of "any holder"; the
analog-I2C master's source select goes with that master's gate; every gate of
`CLK_CONF1` and `MODEM_CONF` is its device's. A gate's last release
writes its known value at rest. The 160 MHz reference that the PLL's source comes from is not
the radio's: the bootstrap opens its gate, with the PLL (`hold_baseband_pll`), and nobody closes it.
The radio runs by its share of it (`Share<Reference160, Radio>`), which `RadioHardware::split` takes
and the reunion gives back.
Wi-Fi's low-power clock is the 32 kHz crystal where the RTC's slow clock runs from it, and the slow
oscillator otherwise.
The analog bus's whole
transactions, the retained wake's parallel pairs among them, are the
analog bus's IP block (`oer-soc-espressif-esp32s31-ip-i2c-ana-mst-block`): each byte is routed at compile time, a byte of a
block no host serves failing the build. PHY calibration
configuration/restore machines and other cross-block calibration operations
remain here; the no-wait scan does not classify them as atoms.

Wi-Fi's cold initialisation publishes four priorities of the coexistence to its MAC, a
constant of the family's vendor table
([`oer-soc-espressif-family-radio-coex`](../../family/radio/coex/README.md)). Coexistence timer 5 carries the PHY grant-protect
request, an operation of the block's unit (`ip/espressif/coex`); no other
coexistence timer is programmed. The block's clock is the coexistence module's, which the
PHY's module does not hold: `Clocked::protecting` holds it for a pass, a guard as
`calibrating` is, and its loan alone lends the request. Under Wi-Fi, whose
module holds the same clock, neither its hold nor its release writes.

`Root::into_bootstrap` returns unstarted owners without setting up the console,
opening the timer clock or checking its latch. The family cold-start runner
performs those steps through the S31 boot binding. `into_runtime` also returns
unstarted owners without register access or installation. Its `RuntimePort`
implements the family boot adoption driver's owned adapters. That driver owns
installation order and watchdog arming; the runtime binding
connects its `PlatformParts` to the staged runner. `PlatformParts` also serves
isolated verifier sessions, without a staged handoff or runtime dependency.
A ready staged `Runtime` exists only after driver arming and board/context adoption.
`Hardware::clocks` is the clock tree a program is entered with (`Clocks`): its own bootstrap
switched it on, so a program reads none of its words back, and the harts' rate is a constant
(`Clocks::HARTS`). `Clocks::running` gives the tree's shares out, one a holder: the flash, the
console, the radio, the voltage's loop and the crypto blocks. A share (`Share`, of the
`HP_SYS_CLKRST` block's crate) is the right to run from one node, and all of them together are
the proof that nobody does. The tree has no operation: no code of a program reaches
the words that move the harts' clock or a PLL. `Hardware::flash` holds the flash's two
controllers' partitions (`SPI0`, `SPI1`) at rest, with the word of their clock and reset,
which the runtime does not write. The PSRAM's devices (`ProgramMemory`) go to the platform, which keeps them and lends
them to nobody; the caches' clocks end with the split.
A refused core-control installation keeps its reason name. The console has none to refuse: it is
one value, the early writer (`EarlyConsole`) until its driver's device is made of it.

The HAL keeps no PSRAM owner: its root hands the bootstrap the PSRAM's
devices (`PsramParts`: the cache's controller, the command port, the pads and
the PSRAM MMU, each of its IP block), and the PSRAM's driver
(`soc/espressif/esp32s31/drivers/psram`) brings the PSRAM up, maps it and lends its
bytes once. It keeps no flash owner either: the root hands the bootstrap
the flash's two controllers (`boot::FlashParts`: the cache-side controller
with the flash MMU, and the command port, each of its IP block), which the
flash's driver (`soc/espressif/esp32s31/drivers/flash`) owns, takes and tunes. The flash and PSRAM windows and the MMU's page are the chip
knowledge's render of the facts (`oer-soc-espressif-esp32s31-knowledge`'s
`memory`), which the HAL's `system::memory::map` gives as layout regions.

A timer group is shut while nobody uses it (`TimerGroup0Clock`, `TimerGroup1Clock` of `ip/hp-sys-clkrst`),
and its registers are given out shut. The start opens each group, stops its main watchdog and shuts the group; group
one is reset first, group zero never, since a reset gives the watchdog its flash boot protection back.
The alarms are the timer group's own operations (`ip/espressif/timg`: `Alarm`, off, `AlarmOn`,
its guard, and `AlarmInterrupt`, the handler's part). `peripherals::timer_group` holds what the chip
says of them: the two instances, and the crystal that drives each group's timer 0, whose cycles in a
microsecond are the divider. `Hardware::timg0_alarm` and `timg1_alarm` are the alarms with their groups shut: `take`
opens the group for the image's life, its timer 0 from the crystal and no other clock of it, for the alarm lies in the
interrupt table from then on. Group zero's alarm is a level task's timer, group one's the
profiler's, and a T1 has no owner.

The system timer and the random generator run since the bootstrap. The adoption reads the clock word of each once,
before the first read of the counter, and compares it with what the bootstrap opened: equal, it writes nothing;
different, the system timer is set up as the bootstrap does it, and the generator is a stopped one, which the first draw
starts. `Hardware::found` says which, and the program's start tells a gate that was found shut as an error. The system
timer stands open for the image's life, for every context reads its counter.

`Hardware::cache_counters` is the L1 cache's access counters, a device of the chip's cache block
(`esp32s31/ip/cache`, `counters`), each field named by what the stand saw it count. No product owner
uses them, and adoption writes nothing. The L2 counters' enables are debug-only in the vendor header
and stay unclaimed.

## Platform clocks

LP-fast's source selector is the IP device `LpFastClock` of
`oer-soc-espressif-esp32s31-ip-lp-aon-clkrst-block`, which the split makes for the
bootstrap. `oer-soc-espressif-esp32s31-bootstrap` generates the selection
from `lp-fast-source` in tracked chip/profile facts (currently XTAL) and
supplies its sourced 3 µs settle; `oer-soc-espressif-esp32s31-drivers-lp-clocks`
writes the selector and holds the settle under the common boot deadline, as
the vendor's `rtc_clk_fast_src_set` writes and waits; it does not read the
selector back. Every neighboring field of `ROOT_CLK_CONF` is preserved. The
runtime's PHY receives the same part, `LpAonRadioClock`, through the
separate runtime root. RC_FAST has no startup profile.

The modem's clocks are kept by two IP blocks, whose devices the radio domain holds and
writes by the set of the modules that are held:
`oer-soc-espressif-esp32s31-ip-modem-syscon-block` has the gates of the modem's blocks, their
maps, their resets, each lent to its block, and the Wi-Fi baseband's settings, which are the
PHY's; `oer-soc-espressif-esp32s31-ip-modem-lpcon-block` has the low-power side's gates, the
source of Wi-Fi's low-power clock and the PHY's tick. The bootstrap opens
the analog bus's gate and selects its source by the same two devices, for as long as it needs the bus.

Timer group zero's frequency counter is the IP block
`oer-ip-espressif-timg-block` (`FrequencyCounter`), and its target word is
`CalibrationClock` of `oer-soc-espressif-esp32s31-ip-hp-sys-clkrst-block`. The bootstrap opens the group before its
first word of it, for the watchdog's stop, and shuts it behind the count. The split makes
both for the bootstrap, whose binding lends them to the chip's low-power
clocks' driver.

The bus monitor is the IP block `oer-soc-espressif-esp32s31-ip-bus-monitor-block`: it
switches on the recorder of a hart's program counter and the record of its lock-up, and
reads that record. The root reads it at the start (`Root::lockup`) and gives the owner with
what hart 1 is brought up with, beside the block's gate. `Hardware::counters` reads where a
hart that is recorded runs, from either hart.

The brownout detector is the IP block `oer-soc-espressif-esp32s31-ip-lp-ana-block`: the
split makes its device (`BrownoutDetector`) for the bootstrap, whose binding
lends it to the chip's brownout driver. The program gets it running (`Hardware::brownout`,
`BrownoutOn`): its start compares the control words with the driver's and writes them anew only
where they differ, and the driver switches it off and on.
`boot::AnalogBus` is the bootstrap's analog bus, off: the master, its
command memory and the master's clock (`boot::AnalogMasterClock`).
`AnalogBus::on` switches the clock on and lends the master as
`boot::AnalogBusOn`, whose end switches the clock off; the bootstrap's
runner lends that to the brownout's driver, which is lent the master from it
(`AnalogBusOn::master`).
The bus names nothing of the boot: each wait of a field's write is a poll of
the user's wait under the deadline. The clock tree (`boot::BootClockTree`, its IP
devices, which the bootstrap lends to the CPU clock's and the PSRAM's
drivers) is no user of the bus. The clock and reset of the flash's controllers, of the
PSRAM's and of the caches go with each of them. The brownout's threshold field is the detector's IP block's
(`THRESHOLD`); its level is the bootstrap profile's const. Order and timeout
live in `oer-soc-espressif-esp32s31-drivers-brownout`, with mode 0's settings, which both stages
read; the chip's waits and threshold live in `oer-soc-espressif-esp32s31-bootstrap`.

The PMU's unit puts (`RadioSupply::rest`) the radio's power at its
power-on value at every start: the RF circuits off (`PMU.RF_PWC`), the baseband's
analog bus off (`PMU.HP_ACTIVE_HP_CK_POWER`, bit 22, by that word's owner) and the
modem's gates by the code of a modem that sleeps (`PMU.HP_ACTIVE_ICG_MODEM` and its
two updates). The software reset keeps all three, and a program that leaves the
radio off would run with them on. The vendor's start never writes the first and
switches the other two on. The step follows the bootstrap's last use of the analog
bus, whose clock's map is empty under that code.

`boot::Soc` owns the core-control and access-filter parts and the generator of random
numbers and implements `drivers::{cores,access_control,soc}` ports. The family SoC-init driver
keeps containment → APM filters → TRNG and its single initial deadline check.
`peripherals::entropy` has the generator, its one set-up (`PROFILE`) and the program's owner,
which stops it at a failed health test and starts it again at the next draw.
`drivers::cores` also owns runtime status, park/run/stall confirmation and
fatal peer-stop/reset preparation. HAL `cores` retains the affine owner,
CAS election, the seal of a `ClaimCell`, masked fatal proof and final system-reset
trigger. Its containment port only clears ROM entries; the launch port
(`drivers::cores::release`, boot word last, and `retire_boot_address`) is
reached only through `Cores::start_secondary`, which consumes the runtime
root's one-shot `LaunchPermit` and gives the hart's grant. Confirmation counts at most 10,000 completed status reads, with a fence
before sampling and after success, and no peripheral takeover authority.

The system timer is a unit (`ip/espressif/systimer`): its block has the registers, its
`access-order` latch settling and LO/HI/LO verification: 64 VALID polls per settle and 16 verification rounds,
preserving the unverified floor. HAL says its place, its counter's rate and its clocks. The executor reaches the
owned counter through the family's `contracts/platform` and its binding requires the
family's latch port. The generic `Monotonic::start_initial_latch_check` explicitly
names the initial bounded check, before a `BootDeadline` exists. The reset
bootstrap binding calls it after opening the timer clock; the runner starts its common
deadline over the returned monotonic clock.

The gates of the modem's low-power side (`MODEM_LPCON.CLK_CONF`) are the radio owner's alone at
run time (the PAC gives the word to one part); the split and the reunion write no register. The
analog-I2C master's and the coexistence's go by the edges of one modem clock dependency each, which
come once on and once off, so nothing counts or is kept; a release writes a known value, the gate
closed and the master's source select at its reset value. Wi-Fi's (`CLK_WIFIPWR_EN`) is opened first by
Wi-Fi's power-up and closed last by its power-down, both while Wi-Fi's clocks
hold the modem's register bus open.

### The PLL chain's users

The bootstrap sets up the PLL chain (the PLLs, the CPU's clock, the cache's
and PSRAM's clocks); nothing takes it down today. Its users and what each
holds:

| User | Holds | What dies without it | After a chip reset | `SOURCE:` |
|---|---|---|---|---|
| The USB Serial/JTAG console | the 48 MHz from the BBPLL (`CNNT_SYS.SYS_HP_USB_DEVICE_CTRL`, analog `0x66/05` `I2C_BBPLL_EN_USB`), and the 160 MHz reference's gate being open | the console: in a power turn that closed `REF_160M_CTRL0.REG_REF_160M_CLK_EN` among its writes, the console went down and the gate's opening did not bring it back; which write took it down is not established. A closure of about 1 ms alone, with the radio down, kept it (`HW_S31_REF160M_SHORT_CLOSURE_CONSOLE_20261129`) | back: a reset over RTS (`CHIP_USB_UART_RESET`) brings the console back; a reset of the core alone was not tried | `HW_S31_REF160M_GATE_HOLDS_CONSOLE_20261128` (`registers/evidence/hw-radio-rest.toml`) |
| PSRAM | the MPLL, for the image's whole life: the bootstrap maps PSRAM over it and never unmaps it, and nothing writes its power fields at run time: `PMU.HP_ACTIVE_HP_CK_POWER` is a part of its own, whose owner (`oer-soc-espressif-esp32s31-ip-pmu-block`'s `ActivePower`) gives the bootstrap's stage the PLLs' power and the radio's stage the front end's alone | stage two's code and stacks, which run from PSRAM | set up again by the bootstrap | ESP-IDF 4d80c1b2 `esp_clk_tree.c` `esp_clk_tree_mpll_acquire`; esp-hal 1f646c5 `soc/esp32s31/clocks.rs:265-321`; the PAC's part `PmuActiveCkPower` |
| The flash after its tuning, the console, the radio, and the automatic voltage on a chip that carries its calibration | the BBPLL, held on every chip by its ties, its 480 MHz gate and its two bits of the active state (`BootProfile::hold_shared_pll`), for the image's whole life | the flash's reads and the console; and the loop that drives the regulators of the harts and of the LP system: they would stay at its last codes | started again by the bootstrap, whose first write on the supply gives the regulators back to the PMU's register | ESP_IDF_B30AD8BA_S31_PVT_LOOP, ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE |
| The radio | the 160 MHz reference, which the bootstrap opens with the BBPLL and nobody closes, and the analog-I2C master's clock (opened at its hold, closed at its release) | the modem PLL source and the PHY's analog I2C | the reference is opened again by the bootstrap | `BootClocks::open_reference_160m`; HW_S31_RADIO_POWER_ON_WORDS_20261128 (both open at boot, `0x102` and `0x4`) |

The modem's code during sleep (`PMU.HP_SLEEP_ICG_MODEM`) is the one word a
light sleep with the radio up asks of the radio's owner; it is the sleep
owner's word today and no sleep runs with the radio up.

- BBPLL, the 160 MHz output's parent, stays powered for the whole image
  (the flash clock and the USB Serial/JTAG console run on it; ESP-IDF
  4d80c1b2 `esp_clk_tree.c:404-408`).
- The analog-I2C master's reset is not pulsed: no ESP32-S31 ESP-IDF path
  calls `regi2c_ctrl_ll_master_reset` (ESP-IDF 4d80c1b2
  `esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h:43-53`).

## TSENS and peripheral SAR-I2C

The temperature sensor is a device beside the radio's partitions, handed out by the radio's split
(`ProtocolPartitions::sensor`, `sensor_supply`) and given back by its reunion; the bootstrap has it
from `Root::into_bootstrap`. It is the unit `ip/espressif/tsens`: its words, the table of its
ranges and, in the unit's driver, its power-on, its switch-off and when it can be read.

The HAL gives what it stands on here, `SensorSupply`, the unit's `Supply`, whose guard `SensorOn`
has the one proof that the sensor's clock is open (`SensorClocked`):

- the analog side (`SarSide` of `ip/pmu`), the SAR's analog-I2C power and reset word
  `PMU.ANA_PERI_PWR_CTRL`: SAR-I2C reset held, its named 1 µs settle (`SAR_I2C_RESET_SETTLE`), the
  bus powered, reset released; off, the word is at zero, the value the power-on begins from;
- the sensor's clock and reset (`SensorClock` of `ip/lp-periclkrst`), `LP_PERI_CLKRST.TSENS_CTRL`.

And the byte of its range on the analog bus: `SensedHardware` lends an operation the PHY's
registers with the unit's `Reader` beside them, and `SensorAccess` has the sensor's code, one read
of its control word, and its DAC field read and written over the bus, a `Range` of the unit written
as a field. A write tells the reader, from which the driver counts the range's wait. The reading
procedure (`phy_tsens_temp_read`: the range and the selection) is the PHY's driver over those
atoms.

The sequence assigns no literal zero to analog69.04. SOURCE:
pinned ESP-IDF `phy_override.c::phy_set_tsens_power`,
`sar_tsens_ctrl.c`, `sar_periph_ctrl_common.c` and S31 `regi2c_ctrl_ll.h`.

## Modem PLL and transmit queue facts

The modem's clock changes its source in two whole-word stores of `MODEM_CONF`:
to the PLL `0x05 → 0x1d`, to the crystal `0x0d → 0x25`. The first switches both
sources off and leaves the selector, the second moves it and switches the target
on, so the two never run together at the selector
(`ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`). The predicate of the open gate is
`0x1d` (`ESP_IDF_4D59230D_S31_MODEM_PLL_GATE`).

Ordinary legacy, HT and HE queue preparation sets CONTROL bit 22. The
queue identity is the unit's `MacTxQueueIndex`
([the MAC's page](../../../../ip/espressif/wifi-mac/block/README.md)).
The reserved-TXOP-slot adjustment is a known vendor difference, documented in
the old driver (`chips/esp32s31/radio/ieee80211/backend/README.md`, "TX control bit 22", at the tag `legacy-wifi-2026-11-20`)
(`VENDOR_WIFI_TXOP_DESCRIPTOR_CLASS`).
FE `+0x8d0[21:20]` remains opaque: its nonzero sample contributes diagnostic
and RX-saturation observations, while estimator completion uses READY.

## Wi-Fi MAC interface contexts

What the MAC has once and what it has for each interface is its unit's page's
([the MAC's contexts](../../../../ip/espressif/wifi-mac/block/README.md#interface-contexts)).
Two things beside it are the chip's:

| Thing | How many | Per what | Where and `SOURCE:` |
| --- | --- | --- | --- |
| TSF | the station's; the access point's | contexts zero and one | in `MODEM_PWR` ([its block](../../../../ip/espressif/modem-pwr/block/README.md)): `tsf.rs`: SOURCE: complete `libpp.a[hal_tsf.o]` (`hal_set_sta_tsf`, `hal_enable_sta_tsf`); `softap_tsf.rs`: SOURCE: complete `libpp.a[hal_mac.o]::hal_mac_tsf_reset` |
| Transmit queues, the DMA arenas, the channel | once | the radio | [the MAC's unit](../../../../ip/espressif/wifi-mac/block/README.md#the-transmit-half) |

Not established: whether context two has a TSF of its own.

## Wi-Fi watchdog and interrupt evidence

Baseband initialization follows ROM `phy_bb_wdg_cfg`: it sets watchdog control
low16 to `0xaa` and control30, then enables `WIFI_BB+c40[31]`, the hardware
BB reset action on timeout. It preserves the independent interrupt-enable gate
at [30]; [29] is the timeout-clear request. The extent of the hardware BB reset
has not been measured. These fields do not establish a counter run gate or a
complete source123 interrupt/status/acknowledgement lifecycle.
SOURCE: `ROM_REV0_BB_WATCHDOG_LANES_20261026` in the register evidence.

Power source122 STATUS hides masked TSF timer0/1 events while RAW retains them;
a retained positive sample can clear them under the mask. A fresh zero STATUS
sample cannot clear hidden RAW. The masked clear-all transaction also clears
local timer0 pending. These stand facts do not qualify TBTT, beacon or opaque
lanes, nor simultaneous set/clear priority.
SOURCE: `HW8_S31_WIFI_TSF_MASK_20261026`.

`RadioHardware::split` gives each part to its owner (`RadioPartitions`): the radio's clocks
(`RadioClocks`), the PHY's partition (`PhyPartition`), Wi-Fi's, the sensor, and the analog
bus, `AnalogBus` (the master `I2C_ANA_MST` and the PHY's command memory),
a device beside the radio's partitions; the reunion takes them all
and cannot refuse. The clocks are the set of the held modules, eight octets, and pass by value. A PHY's registration
is lent the bus for its whole life, because the PHY's take-down writes over
it: the module holds it and lends it inside `PhyHardware`.
None of them carries a state of an upper layer: the PHY's state has its
own owner. The PHY's place is made from its module: `PhyModule::over`
borrows the clocks, the PHY's partition and the bus, with no write; whoever holds that partition by `&mut` is
the one who may use the PHY. Whether
`PERIPH_PHY_MODULE`'s modem clocks are held is the clocks' accounting's to
know, and no value outside the module says it: `PhyModule::clocked` asks
it, switches them on where they are off, and lends the view `Clocked`,
the one that lends the PHY's registers; a view let go leaves them held, and
`Clocked::release` alone switches them off (RF's close and the take-down).
The take-down is one frame of the module's,
`PhyModule::take_down`: it has the clocks on, lends
the registers to the caller's writes, then releases the PHY module's clocks; its body is lent the
registers, not the module, so it cannot keep the clocks held or release
them, and no caller has a release to forget. A registration's or a
wake's calibration is a level of that view's, `Clocked::calibrating`:
a guard that holds the PHY calibration module's clocks, lends the registers, and whose destructor releases them whatever
the calibration's outcome. Its loan says so in its type (`WithCalibration`,
`radio::owner::CalibrationAccess`): what reaches the baseband's receive block,
which answers no load without those clocks, takes no other.

The registers of a block whose gate the facts name are given out shut (`mmio`'s `Shut`), and each owner of a gate has a
value that opens them (`radio::places` says of which blocks):

| Proof | Made by | Opens |
|---|---|---|
| `ModemBusHeld` | the accounting's first hold of anything, which opens the modem's register bus; its last release takes it | the clocks' low-power side (`MODEM_LPCON`), and the gates and resets of `MODEM_SYSCON` |
| `WithPhy` | the loan of the PHY's module | the front end, the tick in `MODEM_LPCON` and the baseband's word of `MODEM_SYSCON` |
| `WithCalibration` | the calibration guard's loan | the baseband's receive block |
| `WithCoexistence` | the loan of a pass's guard (`Protecting`) | the PHY's timer of the arbiter |
| `WifiBusHeld` | the calibration guard's loan, and Wi-Fi's level (`WifiOn::over_and_bus`) | the words in the MAC's block that Wi-Fi shares with the PHY, and the MAC's reset line in `MODEM_SYSCON` |
| `WifiPowered` | Wi-Fi's level as it comes up | the MAC, by value for the length of its states |
| `WithMac` | a MAC with its clocks on | Wi-Fi's words of `MODEM_PWR`, the receiver of the low rates |

A device of the PHY's is lent by value for as long as the loan is borrowed (`radio::phy::pbus` and those beside it). The
MAC goes through its states by value: that it is at rest before its clocks go is held by its level, whose body has to
give it back, and a body that is let go drops it before the level's guard ends.

The hold and the release are the module's own,
no caller's. The domain, the module and
the loans take the place of their blocks (`Places`, the chip's by default), and each is put together
by one constructor whatever the place is. On the chip its parts are the PAC's one claim. Over a journal they
are what the PAC gives under its `test-support` (`hooked`), and
[`testing/radio`](../testing/radio/src/lib.rs) lends the result to a test, so a host test runs the
frame and the PHY's take-down over it. A loan of the PHY's registers is made outside the guards by
`PhyHardware::opened` alone, which asks for one value that shows every clock: no value on the chip does,
and over a journal any.
The PHY's registers are lent by `Clocked` for one operation:
`hardware` gives `PhyHardware` (the register partition) and `loan` gives `PhyLoan` (the same with the grant-protect request);
at rest, while no guard holds the PHY's place, a diagnostic reads the front end's settings through
`PhyModule::read_front_end`, which holds the module's clocks for the reading and lends nothing that
writes. No loan leaves a request programmed
(the grant-protect request is a guard that ends with its scope) and no loan
leaves a field to write back: a calibration
that changes a field the registration set writes the registration's value
back at its own end (the front end's `restore_txdc_power_detector` writes its
`POWER_DETECTOR_REGISTRATION_TABLE` and `_CALIBRATION`; the
Bluetooth TX-power control's `Restore` writes the byte the registration's
analog configuration wrote), and the RX-DCO control field is cleared and
left at the value a stand run found it to hold (`ReceiveDcOffset::clear_control`,
`ReceiveDcOffset::leave_control`).
The right comes back for the reunion only through that take-down. A channel operation takes the
domain's loan and the sensor alone: the MAC is quiet around it, which is its
own owner's to see to (the MAC's unit's `Open::quiet`). Letting a loan go gives nothing
back, because nothing left the domain.

## The ECC accelerator

`Hardware::ecc` has the unit's words and its status (`ip/espressif/ecc`,
source 57), and the power of its memories (`EccMemories`). Its gate and its
reset are lent by `Hardware::crypto_clocks` (`EccClock`). `EccSupply` puts the clock and the
power together as the unit's `Supply`, by which its driver, `oer-ip-espressif-ecc-driver`,
switches it on. The guard, `EccOn`, has the proof that the gate is open (`EccClocked`), and it
is made behind the memories' power: the facts name the gate alone, so that this second condition is held
by its one maker.

## Typical AES

`Hardware::aes`, transferred through the root's adoption resources, owns the
unit's registers (`ip/espressif/aes`), shut, and its interrupt's part. Its gate
and its reset are operations of the crypto clocks (`Hardware::crypto_clocks`,
a group of `esp32s31/ip/hp-sys-clkrst`), made with the share of the 240 MHz reference; on, it is
a guard, which lends AES a view of its own (`AesClock`) and switches the group off at its end. `into_polled` keeps the interrupt's part unbound: it tells the end of a transfer by
DMA alone, and nothing transfers by DMA. `AesSupply` is the clock as the
unit's `Supply`; its guard `AesOn` opens the gate, lends the proof of it and closes it. The unit's driver, `oer-ip-espressif-aes-driver`, owns the sequence and waits.
The atoms' sources are in `ip/espressif/aes/facts/sources.toml`.

## Typical SHA

`Hardware::sha` owns the unit's registers (`ip/espressif/sha`), shut, and its interrupt's part, which
`into_polled` keeps unbound as AES's. Its gate and its reset are `ShaClock`, a view that the
crypto clocks lend, and `ShaSupply` is that clock as the unit's `Supply`, with the guard `ShaOn`. The unit's driver,
`oer-ip-espressif-sha-driver`, owns the sequence and waits.
