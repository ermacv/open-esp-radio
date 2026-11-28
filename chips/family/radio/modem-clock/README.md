# Modem clock accounting

`oer-chips-family-radio-modem-clock` is the reference-count accounting of
ESP-IDF's `components/esp_hw_support/modem/modem_clock.c`, which every chip
shares. Radio modules (Wi-Fi, the PHY, its calibration, ...) request fixed sets
of modem clock dependencies. `ModemClockCounts` keeps one `u8` count of holders
for each dependency and names a physical edge only when a count goes from zero
to one or from one to zero, visiting the dependencies lowest vendor device
first. It reproduces the vendor's
exception of a dependency whose count another owner keeps: it has its edge on
every request. The vendor's second exception, the Wi-Fi clock dependencies kept
on while Wi-Fi is initialized (`modem_clock_configure_wifi_status`), is not
carried: in the vendor Wi-Fi is initialized only while its own module holds
every one of those dependencies, so the rule changes no edge.

The accounting cannot refuse, and keeps no lease, slot or identity. Each
module's hold is its owner's token, one a module: an enable takes it and a
release gives it back, so a release always follows its acquire. The chip
counts at build time the holders each dependency can have and checks them with
`holders_fit`; the counts step with `wrapping_` operations under that proof.

A chip binding supplies:

- its vendor device order as a `ModemClockDependency` table, whose indices it
  proves equal to their positions at build time;
- its module dependency sets as `DependencySet`s;
- the physical action of each edge, through `execution`'s `RegisterPort`:
  sources are acquired before device gates and released after gates close,
  and the modem maps are published before an acquire's first gate. None can
  refuse.

The crate performs no MMIO. The ESP32-S31 table is in
`oer_chips_esp32s31_knowledge::modem_clock`; the HAL's newtype implements the
family contract, and the HAL's radio domain holds the counts.
