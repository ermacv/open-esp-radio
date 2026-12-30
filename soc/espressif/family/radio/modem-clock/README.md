# Modem clock accounting

`oer-soc-espressif-family-radio-modem-clock` keeps which radio modules hold the
modem's clocks and derives each clock's edges from that, for every chip of the
family. From ESP-IDF (`components/esp_hw_support/modem/modem_clock.c`) it takes
facts alone: which module needs which clock, and the clocks' order. Radio modules (Wi-Fi, the PHY, its calibration, ...) request fixed sets of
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

A chip binding supplies:

- a `ModemClockTable`: its modules and its dependencies as two enums made
  set members by `oer_portable_values_bounded::members!` (the dependencies in the
  vendor device order; each place proven its position at build time), and
  each module's dependency `Set`;
- the physical action of each edge, as a `RegisterPort`: the modem maps are
  published before an acquire's first gate. None can refuse.

The crate performs no MMIO. The ESP32-S31 table is in
`oer_soc_espressif_esp32s31_knowledge::modem_clock`; the HAL's newtype implements the
family contract, and the chip's `drivers/radio/clocks` holds the accounting.
