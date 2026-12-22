# Radio power decisions

`oer-soc-espressif-family-radio-power` holds two decisions of the radio's power over
chip-owned ports. It has no chip, PAC, runtime, protocol driver, reset or
unsafe dependency.

- `clocks`: Wi-Fi's low-power clock choice. XTAL32K is chosen only for that
  RTC source; every other RTC selector, invalid values included, gives
  RC_SLOW. SOURCE: ESP-IDF 4d59230d `esp_perip_clk_init`.
- `epoch`: the registration's packed counter across route retirement.

No owner of common power exists. Wi-Fi's power-up is Wi-Fi's own three
things in the S31 HAL: its power gate, its low-power clock (selected at its
power-up, deselected to its reset values at its power-down) and its block's
reset. Every
field the radio's modules share is written only by the modem clock
accounting (`oer-soc-espressif-family-radio-modem-clock`), at its first hold and its
last release.
