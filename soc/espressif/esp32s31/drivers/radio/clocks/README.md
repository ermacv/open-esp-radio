# The radio's clocks

`oer-soc-espressif-esp32s31-drivers-radio-clocks` holds the words by which the ESP32-S31's modem is clocked. The PHY's driver
and Wi-Fi's both stand on it and do not know each other. `RadioClocks` is made of the root's partition
(`RadioClockPeripherals`) and the radio's share of the 160 MHz reference, and gives both back (`into_parts`). It is the words and the
set of the held modules, eight octets, and passes by value.

## The accounting

Each module holds the clocks that the vendor lists for it (`modules`: which module needs which clock, and the clocks' order,
from ESP-IDF's `modem_clock_impl.c`), and a clock is on while any holder lists it (`held`).

Radio modules (Wi-Fi, the PHY, its calibration, ...) request fixed sets of
modem clock dependencies. `ModemClocks` keeps which modules are held, a place
for each, and derives every dependency's edge from that: a module's acquire
has the edges of the dependencies it lists that no other held module lists,
its release the same, visiting them lowest vendor device first. Each hold is a guard of the
chip's, so a module is held once and released once, and the accounting has no answer for
anything else. For every
module held once this is the vendor's count of each dependency, the
analog-I2C master's (which the vendor keeps in another owner) included. The
vendor's other exception, the Wi-Fi clock dependencies kept on while Wi-Fi is
initialized (`modem_clock_configure_wifi_status`), is not carried: in the
vendor Wi-Fi is initialized only while its own module holds every one of
those dependencies, so the rule changes no edge.

The accounting cannot refuse, and keeps no count, lease, slot or identity:
the set has a place for every module. The modem's power state is the edge of
"any holder": the set leaving empty publishes it, and the set reaching empty
withdraws it to known idle values. The publication opens the modem's register bus and gives the
chip's proof of it, which lies beside the set for as long as anything is held: each edge is lent
it, and the withdrawal takes it. Nothing found before a publication is kept.

No owner of common power exists. Wi-Fi's power-up, written only while its
module's clocks are held, is its own two things:
the clock gate of its power's block (`CLK_WIFIPWR_EN`) and its low-power clock (at its reset values after its
power-down). The baseband is reset at its clock's first hold and the MAC by
`WifiOn::first_reset`, each before its first use. Every
field the radio's modules share is written only by the modem clock
accounting, at its first hold and its last release: the modem's register bus
clock, the active ICG code and the ICG maps are its edge of "any holder"; the
analog-I2C master's source select goes with that master's gate; every gate of
`CLK_CONF1` and `MODEM_CONF` is its device's. A gate's last release
writes its known value at rest. The 160 MHz reference that the PLL's source comes from is not
the radio's: the bootstrap opens its gate, with the PLL (`drivers/baseband-pll`), and closes for this share and the voltage's loop's alone.
The radio runs by its share of it (`Reference`), which `RadioClocks::new` takes
and `into_parts` gives back.
Wi-Fi's low-power clock is the 32 kHz crystal where the RTC's slow clock runs from it, and the slow
oscillator otherwise.

Each hold is a guard's, so a module is held once and released once and neither can refuse:

| Guard | Module | Lives |
|---|---|---|
| `PhyHeld` (`hold_phy`) | the PHY's | while RF is open; let go it leaves the module held, and `release` switches it off |
| `CalibrationHeld` (`calibrating`) | the calibration's | a registration's or a wake's calibration |
| `CoexistenceHeld` (`protecting`) | the coexistence's | a pass that asks the arbiter for the air |
| `WifiHeld` (`switch_wifi_on`) | Wi-Fi's, with its power's gate and its low-power clock | Wi-Fi's level, which switches them off |

## What a held module shows

The registers of a block whose gate the facts name are given out shut (`mmio`'s `Shut`), and each owner of a gate has a
value that opens them (`places` says of which blocks of the chip):

| Proof | Made by | Opens |
|---|---|---|
| `ModemBusHeld` | the accounting's first hold of anything, which opens the modem's register bus; its last release takes it | the clocks' low-power side (`MODEM_LPCON`), and the gates and resets of `MODEM_SYSCON` |
| `WithPhy` | the loan of the PHY's module | the front end, the analog bus's master, the baseband before its receive block, the tick in `MODEM_LPCON` and the baseband's word of `MODEM_SYSCON` |
| `WithCalibration` | the calibration guard's loan | the baseband's receive block |
| `WithCoexistence` | the loan of a pass's guard (`Protecting`) | the PHY's timer of the arbiter |
| `WifiBusHeld` | the calibration guard's loan, and Wi-Fi's level (`WifiOn::over_and_bus`) | the words in the MAC's block that Wi-Fi shares with the PHY, the baseband's word that their write-back reads, and the MAC's reset line in `MODEM_SYSCON` |
| `WifiHeld` | the clocks as Wi-Fi's level comes up (`RadioClocks::switch_wifi_on`), which keeps it to its end | the MAC, by value for the length of its states |
| `WithMac`, the port's | a MAC with its clocks on | Wi-Fi's words of `MODEM_PWR`, the receiver of the low rates, the noise floor |

A proof is lent as `Held`, which has no size and lives as long as its guard is borrowed. Nothing outside this package makes
one but `every_clock_of_the_phy`, which asks for one value that shows every clock: no value on the chip does, and over a
journal any.

The MAC goes through its states by value: that it is at rest before its clocks go is held by its level, whose body has to
give it back, and a body that is let go drops it before the level's guard ends.

## Places

`ClockPlaces` says where these words lie, the chip's by default, and names the two blocks that the PHY and Wi-Fi both have
words in. Each driver's own trait (`PhyPlaces`, `MacPlaces`) adds the bounds of its blocks, and the session's is their sum.
Under `test-support`, `hooked` makes the clocks over a journal.
