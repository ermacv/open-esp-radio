# Espressif coexistence priorities

`oer-soc-espressif-family-radio-coex` holds the coexistence event priority table the
Espressif chips share, recovered from ESP32-S31 esp-coex-lib `fa152b3b`: the
four-bit priority domain (`CoexPti`) and the vendor's cold table of 49 events
(`PRIORITIES`), equal in the pinned ESP32-S31
and ESP32-C5 archives. SOURCE: pinned `libcoexist.a`
([vendor pins](../../../esp32s31/vendor/artifacts.toml)).

It owns no register and keeps no state. No code of this tree changes the
table: a chip takes the priority of an event at its build (`priority::<EVENT>()`). On the
ESP32-S31 Wi-Fi's cold initialisation publishes four of them to its MAC, and the PHY's
grant-protect request on timer 5 takes the priority of event 48
([`oer-soc-espressif-esp32s31-root`](../../../esp32s31/root/README.md)).

`CoexPti` admits only the four-bit domain, so a value that a field receives
needs no runtime range check. A priority is a request to
the hardware arbiter, never a grant.
