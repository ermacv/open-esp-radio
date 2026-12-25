# ESP32-S31 temperature sensor (driver)

`oer-soc-espressif-esp32s31-drivers-temperature-sensor`: the sensor powered, with the moment from
which it can be read. The HAL has the device, its writes and the guard of its power; the unit
`ip/espressif/tsens` has the words, the ranges and the vendor's two waits.

- `TemperatureSensor` is the sensor off with the analog side it stands on. Taking it writes the
  switch-off once: the words lie in the LP domain, which keeps them over a program's reset.
- `Powered` is made by a power-on and knows when the sensor is ready: 200 us behind it. Its end
  switches the sensor off, as `SwitchedOff` does that keeps it for later.
- `Powered::settled` waits for what is left, by the timer it is lent, and gives `Settled`. That
  is the one way to a reading, and it holds the sensor alone.
- `Powered::settled_by` is the same for a start, which has no executor: the hold it is lent spends
  what is left. The bootstrap reads the sensor so, beside the search of the PSRAM's read point.
- An operation that reads takes `Settled`. If it wrote the range, the 300 us behind that begin when
  `Settled` is let go, not at the write: a little later than they could, so that a plain
  function needs no clock.

**Inside an operation the vendor's steps stay.** A registration reads the sensor eight times, the
last four 72 to 220 us apart. Where the temperature crosses an end of its range just between
two of them, the next is made before the 300 us are over, as the vendor's own is.
