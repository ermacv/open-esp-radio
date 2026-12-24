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
controller; the image reaches them only as the hart's `PendLines` (hart
0's in `Hardware`, hart 1's from its `LaunchPermit`), which gives the pend
handle of a line fixed at build (`LinePend`) and nothing else: no clear,
no index made at run time, no access to the part. `fatal_view`
observes hart 0's routes and lines in hart 0's fatal path only: hart 1's
routes have no claimed observer and its lines are reachable only from it. Ordinary blocks are `peripherals::<block>`:
`aes`, `analog_bus`, `cache_counters`, `efuse`, `entropy`, `reset_cause`, `software_interrupt`,
`system_timer`, `timg0_alarm`, `timg1_alarm`, `usb_serial_jtag` and `watchdog`. `system`
holds what lies below every block: the reset root (`root`), ownership
(`owner`), the harts (`cores`), the platform port (`platform`), the memory map's
windows and the statics of the DMA window (`memory`; the `dma_static!` macro is
exported at the crate root) and the bootstrap's owners (`boot`). `power` holds the
modem clock accounting (`clock`), the platform clocks it holds (`platform`),
the radio's clients (`radio`) and the PMU sleep (`sleep`). `radio` holds the shared domain
(`domain`), the modem (`modem`), coexistence (`coex`), the PHY's registers
(`phy`) and Wi-Fi's hardware (`ieee80211`). The root drops the PAC's owners of their
blocks at its claim, as it drops the PMU wake observer, and the shared radio
drops the Bluetooth and IEEE 802.15.4 baseband words; the domain keeps no
BTBB membership and no Bluetooth low-power timer clock.

Production files that wait, poll or run on deadlines are a per-file list
with exact marker counts in `oer-tools-test-layers`
([layer tests](../../../../tools/test/layers/README.md)): the boot policy and waits in
`system::boot`, the Wi-Fi cold start in `radio::ieee80211`, and the entropy read gap in
`peripherals/entropy.rs`. The list only shrinks; no
new file joins it. The scan does not find driver code without such a marker.

Wi-Fi's level (`radio::ieee80211::client`) is one guard over what lends the
radio's domain, the PHY's guard: `WifiOff::on` powers Wi-Fi up and holds its
modem clocks for the length of a body, and every way out of the body takes them
down. The body is given the MAC's part, whose type says what its block is, and
gives it back at rest: a MAC whose core is open comes back only through its
halt and its block's reset.

The reset of the Wi-Fi MAC's block is that level's to ask (`WifiOn::first_reset`, and
`WifiOn::reset_halted` after every stop): the domain pulses `RST_WIFIMAC` in the
shared reset word and writes back the PHY's and the shared radio's words inside
the block. The MAC at its reset is the proof: it alone is prepared
(`ResetMac::prepare`), and the ring's release borrows it.

No owner of common power exists. Wi-Fi's power-up is its own three things:
its power gate, its low-power clock (at its reset values after its power-down)
and its baseband-and-MAC reset, at every power-up. Every
field the radio's modules share is written only by the modem clock
accounting, at its first hold and its last release: the modem's register bus
clock, the active ICG code and the ICG maps are its edge of "any holder"; the
analog-I2C master's source select goes with that master's gate; every gate of
`CLK_CONF1` and `MODEM_CONF` is its device's. A platform gate's last release
writes its known value at rest. The 160 MHz reference's gate is not the radio's
to close, since the console's PLL chain hangs on it: a hold opens it and no
release writes it. The registration's epoch and Wi-Fi's low-power clock choice live in
`oer-soc-espressif-family-radio-power`.
`oer-soc-espressif-family-radio-phy` owns analog-I2C power/reset readback decisions,
PBus mode/completion order and short settles. The analog bus's whole
transactions, the retained wake's parallel pairs among them, are the
analog bus's IP block (`oer-soc-espressif-esp32s31-ip-i2c-ana-mst-block`): each byte is routed at compile time, a byte of a
block no host serves failing the build. PHY calibration
configuration/restore machines and other cross-block calibration operations
remain here; the no-wait scan does not classify them as atoms.

The radio domain answers each coexistence event's priority from the family's
vendor table ([`oer-soc-espressif-family-radio-coex`](../../family/radio/coex/README.md)),
which no code changes; Wi-Fi's cold initialisation publishes those
priorities to its MAC. Coexistence timer 5 carries the PHY grant-protect
request (`coex::PhyGrantProtect`), with the priority of event 48, checked
against the timer's field at compile time; no other coexistence timer is
programmed. The request is a guard (`PhyGrantProtect::protect` gives
`PhyGrantProtected`): its making programs the timer, its end disables it,
and it borrows the request's place, so it does not nest and outlives no
operation.

`Root::into_bootstrap` returns unstarted owners without installing the console,
opening the timer clock or checking its latch. The family cold-start runner
performs those steps through the S31 boot binding. `into_runtime` also returns
unstarted owners without register access or installation. Its `RuntimePort`
implements the family boot adoption driver's owned adapters. That driver owns
clock adoption, installation order and watchdog arming; the runtime binding
connects its `PlatformParts` to the staged runner. `PlatformParts` also serves
isolated verifier sessions, without a staged handoff or runtime dependency.
A ready staged `Runtime` exists only after driver arming and board/context adoption.
The split's `RuntimeCpuClock` holds the clock tree's and the CPLL divider's
IP devices privately and implements only the family's read/publish adoption
port over their read atoms, with no CPU-clock programming port. The
adoption samples it in place and hands it to the port's finish, which
rests the clock tree's keeper (`BootClocks`) in `Hardware::clocks` for the
composition to lend (the flash controller's reset); the CPLL divider's
partition ends there. `Hardware::flash` holds the flash's two
controllers' partitions (`SPI0`, `SPI1`) at rest, which the runtime does
not write. PSRAM controller, cache and MMU owners are retired.
Refused console and core-control installation keep their existing reason names.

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

The watchdog owners retain both timer groups' clock/reset words. Runtime
startup selects XTAL and enables TIMG0 T0 through a private watchdog operation
that changes only `T0_SRC_SEL/T0_CLK_EN`; it preserves group reset, APB, T1 and
watchdog clocks. MWDT0 keeps that authority inside `StoppedMainWatchdog`.
`Hardware::timg0_alarm` adopts two disjoint owners without writes:
`Timg0AlarmProgram` owns T0 configuration, alarm, load and the whole ENA word;
`Timg0AlarmInterrupt` owns the whole RAW/ST words and only T0 CLR. Both lack
group-reset access. The words are the unit's divisions (`ip/espressif/timg`),
and so are the states of T0's configuration word; the divider, one count a
microsecond of the crystal, is the HAL's. The program owner can travel in the actor's transaction
bundle: the actor can arm before depositing it, and the handler can rearm
while holding it.
Only the interrupt owner is bound permanently to the handler. They share no
software state or lock; each transition takes its own owner's `&mut`.

`Hardware::timg1_alarm` is the same pair for TIMG1 T0, with the same
operations, and `alarm_at`, which moves the alarm of the running counter to
an absolute target and enables it without a stop, reload or divider reset;
no product timer uses it. `Hardware::timg1_timer1` is TIMG1 T1's pair, with
`arm_after`, `alarm_at` and `disarm`: its program part holds T1's counter,
alarm and load words, and its interrupt part only T1's acknowledgement
strobe. The group's one enable word stays with T0's program part, which
opens T1's lane once (`open_timer1`) before T1's handler is bound; T1's
`disarm` stops its alarm instead of masking it, so no two owners write that
word. Runtime startup also selects XTAL and enables TIMG1 T0 and T1 in group
one's clock word, after the group's reset pulse.

`Hardware::cache_counters` owns the L1 cache's access counters of
instruction buses 0 and 1 and data buses 0 and 1 (the enable/clear word,
the overflow raw word and its clear strobes, every count, the L1 trace
enable they count under) and a read-only
observer of the configured cache and block sizes and the L2 bypass; no
product owner uses them. Adoption writes nothing. `start` turns the L1
trace on, stops every bus, clears the selected buses' counts and overflow
bits, then enables the selection in one write that sets no clear lane;
`snapshot` reads every count, then the overflow bits; `geometry`
decodes the one-hot size words and adds the fixed L1 ways. The L2 counters'
enables are debug-only in the vendor header and stay unclaimed.

`arm_after` takes a
positive relative microsecond interval within generated counter geometry.
It stops and masks T0, reloads zero, starts an increasing XTAL/divider40 one-shot
and unmasks delivery. It does not acknowledge an existing cause. `disarm`
only stops and masks; RAW remains for the handler's IRQ owner to observe and
acknowledge separately. The IRQ owner's `acknowledge` samples RAW/ST and
strobes only T0 CLR, leaving sibling causes, programming and ENA unchanged.
Zero and out-of-range input return `InvalidDelay` before MMIO. Separate
comparator observations at stopped count10000 cover equal/below targets;
zero-delay arming remains outside this API.

SOURCE for stop/load-zero/T0LOAD-strobe/start: ESP-IDF 4d80c1b2,
`components/esp_hal_timg/esp32s31/include/hal/timer_ll.h:236-239` (counter),
`:293-297` (reload value), `:319-322` (software reload).
SOURCE: `HW23_S31_TIMG0_RELOAD_20261027`,
`HW23_S31_TIMG0_COMPARATOR_20261027` and `HW7_S31_TIMG0_20261026` in
`ip/espressif/timg/facts/sources.toml`: LOAD strobes reset both counter halves; rearm retains
pending. These facts do not establish exact comparator or IRQ latency.
No image binds the alarm's interrupt today.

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

Timer group zero's frequency counter is the IP block
`oer-ip-espressif-timg-block` (`FrequencyCounter`), and its target word is
`CalibrationClock` of `oer-soc-espressif-esp32s31-ip-hp-sys-clkrst-block`: the split makes
both for the bootstrap, whose binding lends them to the chip's low-power
clocks' driver.

The brownout detector is the IP block `oer-soc-espressif-esp32s31-ip-lp-ana-block`: the
split makes its device (`BrownoutDetector`) for the bootstrap, whose binding
lends it to the chip's brownout driver.
`boot::AnalogBus` is the bootstrap's analog bus, off: the master, its
command memory and the master's clock (`boot::AnalogMasterClock`).
`AnalogBus::on` switches the clock on and lends the master as
`boot::AnalogBusOn`, whose end switches the clock off; the bootstrap's
runner lends that to the brownout's driver and, for its whole start, to the
PSRAM's, each of which is lent the master from it (`AnalogBusOn::master`).
The bus names nothing of the boot: each wait of a field's write is a poll of
the user's wait under the deadline. The clock tree (`boot::BootClockTree`, its IP
devices, which the bootstrap lends to the CPU clock's, the PSRAM's and the
flash's drivers) is no user of the bus; the PSRAM's driver writes
`boot::MEMORY_PLL_IR_CAL_EXT_CAP` (3) through it before the memory PLL is
powered. The brownout's threshold field is the detector's IP block's
(`THRESHOLD`); its level is the bootstrap profile's const. Order and timeout
live in `oer-soc-espressif-esp32s31-drivers-brownout`; the chip's waits,
thresholds and actions live in `oer-soc-espressif-esp32s31-bootstrap`.

`boot::RadioPower` holds the PMU's radio words and puts the radio's power at its
power-on value at every start: the RF circuits off (`PMU.RF_PWC`), the baseband's
analog bus off (`PMU.HP_ACTIVE_HP_CK_POWER`, bit 22, by that word's owner) and the
modem's gates by the code of a modem that sleeps (`PMU.HP_ACTIVE_ICG_MODEM` and its
two updates). The software reset keeps all three, and a program that leaves the
radio off would run with them on. The vendor's start never writes the first and
switches the other two on. The step follows the bootstrap's last use of the analog
bus, whose clock's map is empty under that code.

`boot::Soc` owns the core-control, access-filter and TRNG parts and implements
`drivers::{cores,access_control,entropy}` ports. The family SoC-init driver
keeps containment → APM filters → TRNG and its single initial deadline check.
The chip profile supplies TRNG noise selectors and health-test settings.
`drivers::cores` also owns runtime status, park/run/stall confirmation and
fatal peer-stop/reset preparation. HAL `cores` retains the affine owner,
CAS election, `ClaimCell` quarantine, masked fatal proof and final system-reset
trigger. Its containment port only clears ROM entries; the launch port
(`drivers::cores::release`, boot word last, and `retire_boot_address`) is
reached only through `Cores::start_secondary`, which consumes the runtime
root's one-shot `LaunchPermit` and gives the hart's grant. Confirmation counts at most 10,000 completed status reads, with a fence
before sampling and after success, and no peripheral takeover authority.

`oer-soc-espressif-family-drivers-system-timer` owns latch settling and LO/HI/LO verification: 64
VALID polls per settle and 16 verification rounds, preserving the unverified
floor. HAL implements only strobe/VALID/LO/HI atoms. The executor reaches the
owned counter through the family's `contracts/platform` and its binding requires the
family's latch port. The generic `Monotonic::start_initial_latch_check` explicitly
names the initial bounded check, before a `BootDeadline` exists. The reset
bootstrap binding calls it after opening the timer clock; the runner starts its common
deadline over the returned monotonic clock.

The platform clock words the radio needs (`HP_SYS_CLKRST.REF_160M_CTRL0`
and `MODEM_LPCON.CLK_CONF`) are the radio owner's alone at run time: the
build's only writers of them are `power::platform`'s, on the radio's level
(the PAC gives each word to one part). The root
gives their parts to the radio's shared registers; the split and the reunion
write no register. Each platform clock is taken by the edges of one modem
clock dependency, which come once on and once off, so a clock is held or
free, and nothing counts or is kept. A release writes a known value: the
analog-I2C master's and coexistence's gates closed, the master's source
select at its reset value. The 160 MHz reference's gate is not the radio's
(the console's PLL chain hangs on it, below): its hold opens it and its
release writes nothing. Wi-Fi's power gate is opened first by
Wi-Fi's power-up and closed last by its power-down.

### The PLL chain's users

The bootstrap sets up the PLL chain (the PLLs, the CPU's clock, the cache's
and PSRAM's clocks); nothing takes it down today. Its users and what each
holds:

| User | Holds | What dies without it | After a chip reset | `SOURCE:` |
|---|---|---|---|---|
| The USB Serial/JTAG console | the 48 MHz from the BBPLL (`CNNT_SYS.SYS_HP_USB_DEVICE_CTRL`, analog `0x66/05` `I2C_BBPLL_EN_USB`), and the 160 MHz reference's gate being open | the console: in a power turn that closed `REF_160M_CTRL0.REG_REF_160M_CLK_EN` among its writes, the console went down and the gate's opening did not bring it back; which write took it down is not established. A closure of about 1 ms alone, with the radio down, kept it (`HW_S31_REF160M_SHORT_CLOSURE_CONSOLE_20261129`) | back: a reset over RTS (`CHIP_USB_UART_RESET`) brings the console back; a reset of the core alone was not tried | `HW_S31_REF160M_GATE_HOLDS_CONSOLE_20261128` (`registers/evidence/hw-radio-rest.toml`) |
| PSRAM | the MPLL, for the image's whole life: the bootstrap maps PSRAM over it and never unmaps it, and nothing writes its power fields at run time: `PMU.HP_ACTIVE_HP_CK_POWER` is a part of its own, whose owner (`oer-soc-espressif-esp32s31-ip-pmu-block`'s `ActivePower`) gives the bootstrap's stage the PLLs' power and the radio's stage the front end's alone | stage two's code and stacks, which run from PSRAM | set up again by the bootstrap | ESP-IDF 4d80c1b2 `esp_clk_tree.c` `esp_clk_tree_mpll_acquire`; esp-hal 1f646c5 `soc/esp32s31/clocks.rs:265-321`; the PAC's part `PmuActiveCkPower` |
| The radio | the 160 MHz reference's gate (opened at its hold, never closed by it) and the analog-I2C master's clock (opened at its hold, closed at its release); both were open at boot (`0x102` and `0x4`) | the modem PLL source and the PHY's analog I2C | — | `power::platform`; HW_S31_RADIO_POWER_ON_WORDS_20261128 |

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

The temperature sensor is a device beside the radio's partitions
(`TemperatureDevice`, handed out by the radio's split in
`ProtocolPartitions::sensor` and given back by its reunion): its own blocks,
`LP_PERI_CLKRST.TSENS_CTRL`, `LP_TSENS` and the SAR's analog-I2C power and
reset word `PMU.ANA_PERI_PWR_CTRL` (the PAC's `TemperatureSensorPeripherals`).
Its owner powers it and lends the powered sensor to what reads it:

- `power_on` is the override's first acquire: SAR-I2C reset held, its named
  1 µs settle (`SAR_I2C_RESET_SETTLE`), the bus powered, reset released,
  then TSENS clocked, reset pulsed and enabled. `power_on_for_registration`
  opens the PHY's readout path first (`phy_tsens_read_init`'s four writes);
- the power-on gives `PoweredTemperature`, whose reader
  (`TemperatureReader`) gives the sensor's atoms: its code (one read of the
  control word) and its DAC field read and written over the analog bus
  (`read_dac`, `write_dac`, a `SensorDac` code built in a const item). The
  reading procedure (`phy_tsens_temp_read`: the range, the selection, the
  prime after a reset) is the PHY's driver over those atoms; a PHY
  operation is lent the powered sensor for its own length;
- `PoweredTemperature::switch_off` gives `SwitchedOffTemperature`, whose
  `power_on` gives the powered sensor again (RF closed between a close and a
  wake). Both share one destructor, the switch-off: TSENS disabled, its
  clock, the SAR's power, the SAR's reset held, which leaves the word at
  zero, the value the power-on begins from; the switched-off sensor let go
  writes it again.

The sequence assigns no literal zero to analog69.04. SOURCE:
`peripherals/temperature_sensor.rs`, pinned ESP-IDF `phy_override.c::phy_set_tsens_power`,
`sar_tsens_ctrl.c`, `sar_periph_ctrl_common.c` and S31 `regi2c_ctrl_ll.h`.

## Modem PLL and transmit queue facts

The modem's clock changes its source in two whole-word stores of `MODEM_CONF`:
to the PLL `0x05 → 0x1d`, to the crystal `0x0d → 0x25`. The first switches both
sources off and leaves the selector, the second moves it and switches the target
on, so the two never run together at the selector
(`ESP_IDF_B30AD8BA_S31_MODEM_CLOCK_SOURCE`). The predicate of the open gate is
`0x1d` (`ESP_IDF_4D59230D_S31_MODEM_PLL_GATE`).

Ordinary legacy, HT and HE queue preparation sets CONTROL bit 22. The
queue identity is `MacTxQueueIndex`, a closed four-value domain checked against
the generated ordinary-queue geometry. Raw input is admitted with `new`;
fixed identities use `constant`, checked during monomorphization. Bank selection
and event acknowledgement match that domain exhaustively.
The reserved-TXOP-slot adjustment is a known vendor difference, documented in
the old driver (`chips/esp32s31/radio/ieee80211/backend/README.md`, "TX control bit 22", at the tag `legacy-wifi-2026-11-20`)
(`VENDOR_WIFI_TXOP_DESCRIPTOR_CLASS`).
FE `+0x8d0[21:20]` remains opaque: its nonzero sample contributes diagnostic
and RX-saturation observations, while estimator completion uses READY.

## Wi-Fi MAC interface contexts

The S31's MAC by what it has once and what it has an interface context, as
the port contract's model of interfaces reads it
([the contract's interfaces](../../../../protocols/ieee80211/contracts/lower-mac/README.md#interfaces)).
Each row is the HAL atom's, with its `SOURCE:`.

| Thing | How many | Per what | Atom and `SOURCE:` |
| --- | --- | --- | --- |
| Interface contexts | three: Station, AccessPoint, Context2 | the selector (`MacInterface`) | `registers/rx/policy.rs`: SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_init` and `hal_mac_rx_set_policy` |
| Receive policies (queues) | four | queues zero to two are also interface contexts; queue three has none (`COLD_RECEIVE_QUEUE_INTERFACES`) | `registers/rx/policy.rs`: as above |
| An address pair with its receive-policy enable | one a context | context | `registers/interface_address.rs`: SOURCE(esp32s31,esp32c5): complete pinned `libpp.a[hal_mac.o]::hal_mac_set_addr` |
| A crypto control word (the SPP mode, the profile) | three | context; selector three has none (`MacCryptoInterface`) | `registers/crypto.rs`: SOURCE: complete `libpp[hal_crypto.o]::hal_crypto_enable`; `BLOB_MAC_CRYPTO_INTERFACE_PROFILES_20261104` |
| Key entries | a table | each records its context | `registers/crypto.rs`: SOURCE: complete `wDev_Insert_KeyEntry` (interface one for the access point's keys) |
| Receive Block Ack entries | a table, with extra ones for the access point | each records its context | `registers/block_ack.rs`: SOURCE: complete `libpp[hal_ampdu.o]::hal_agreement_add_rx_ba` and `hal_agreement_add_extra_softap_rx_ba` |
| The transmit descriptor | one a frame | carries the selector (`MacInterface`) | `registers/tx.rs`: SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_set_plcp0` |
| Promiscuous reception | receive policy three | the radio | `registers/sniffer.rs`: SOURCE: `OPEN_DRIVER_PROMISCUOUS_RX_FRONTIER`, complete `BLOB_LIBPP_HAL_SNIFFER_ENABLE` |
| TSF | the station's; the access point's | contexts zero and one | `registers/tsf.rs`: SOURCE: complete `libpp.a[hal_tsf.o]` (`hal_set_sta_tsf`, `hal_enable_sta_tsf`); `registers/softap_tsf.rs`: SOURCE: complete `libpp.a[hal_mac.o]::hal_mac_tsf_reset` |
| Transmit queues, the DMA arenas, the channel | once | the radio | the port's design: `radio/ieee80211/dma/README.md` |

Not established: whether context two has a TSF of its own, and what the
vendor programs for it beyond its key profile; the note that the vendor's
NAN key profile uses context two rests on
`BLOB_MAC_CRYPTO_INTERFACE_PROFILES_20261104` alone.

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

`RadioHardware::split` builds the radio domain in the place its owner gives
and returns its handle (`Occupied<RadioDomain<B>>`) with the protocol
partitions, the PHY's state right, `PhyStateRight<ChipPhy>`, and the analog
bus, `AnalogBus` (the master `I2C_ANA_MST` and the PHY's command memory),
a device beside the radio's partitions; the reunion takes the handle and
every partition, empties the place and cannot refuse. A PHY's registration
is lent the bus for its whole life, because the PHY's take-down writes over
it: the module holds it and lends it inside `PhyHardware`.
The radio domain carries no state of an upper layer: the PHY's state has its
own owner. The PHY's place is made from its module: `RadioDomain::phy_module`
holds the domain, the PHY's right and the bus, with no write. Whether
`PERIPH_PHY_MODULE`'s modem clocks are held is the domain's accounting's to
know, and no value outside the module says it: `PhyModule::clocked` holds
them (a hold of what is held writes nothing) and lends the view `Clocked`,
the one that lends the PHY's registers; a view let go leaves them held, and
`Clocked::release` alone switches them off (RF's close and the take-down).
The take-down is one frame of the module's,
`PhyModule::take_down`: it holds the clocks, lends
the registers to the caller's writes, then releases the calibration
module's clocks and, last, the PHY module's; its body is lent the
registers, not the module, so it cannot keep the clocks held or release
them, and no caller has a release to forget. A registration's or a
wake's calibration is a level of that view's, `Clocked::calibrating`:
a guard that holds the PHY calibration module's clocks, lends the registers, and whose destructor releases them whatever
the calibration's outcome; the hold and the release are the module's own,
no caller's. The domain, the module and
the loans take a placement (the chip's by default): `test-support`'s
`registers::journal::with_phy_module` places a domain over a journal
whose clock words answer what was written, so a host test runs the
frame and the PHY's take-down over it.
The PHY's registers are lent by `Clocked` for one operation:
`hardware` gives `PhyHardware` (the register partition and its route
state) and `loan` gives `PhyLoan` (the same with the grant-protect request);
at rest, while no guard holds the PHY's place, its owner reads them
through `PhyModule::registers_at_rest`. No loan leaves a request programmed
(the grant-protect request is a guard that ends with its scope) and no loan
leaves a field to write back: a calibration
that changes a field the registration set writes the registration's value
back at its own end (`power_detector::restore_txdc_calibration` writes
`baseband::POWER_DETECTOR_REGISTRATION_TABLE` and `_CALIBRATION`; the
Bluetooth TX-power control's `Restore` writes the byte the registration's
analog configuration wrote), and the RX-DCO control field is cleared and
left at the value a stand run found it to hold (`rx_dco::clear_control`,
`rx_dco::leave_control`).
The right comes back for the reunion only through that take-down. A channel operation takes the
domain's loan and the sensor alone: the MAC is quiet around it, which is its
own owner's to see to (`WifiMacHal::quiet`). Letting a loan go gives nothing
back, because nothing left the domain.

## The ECC accelerator

`Hardware::ecc` has the unit's words and its status (`ip/espressif/ecc`,
source 57), and the power of its memories (`EccMemories`). Its gate and its
reset are lent by `Hardware::crypto_clocks` (`EccClock`). The driver is
`oer-soc-espressif-esp32s31-drivers-ecc`.

## Typical AES

`Hardware::aes`, transferred through the root's adoption resources, owns the
unit's `Accelerator` (`ip/espressif/aes`) and its interrupt's part. Its gate
and its reset are operations of the crypto clocks (`Hardware::crypto_clocks`,
a device of `esp32s31/ip/hp-sys-clkrst`), set up once from their source, whose owner
lends AES a view of its own (`AesClock`). `into_polled` keeps the interrupt's part unbound: it tells the end of a transfer by
DMA alone, and nothing transfers by DMA. `AesPolled::on` takes the clock.
`oer-soc-espressif-esp32s31-drivers-aes` owns the sequence and waits.
The atoms' sources are in `ip/espressif/aes/facts/sources.toml`.
