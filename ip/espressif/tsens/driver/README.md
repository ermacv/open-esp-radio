# Espressif's temperature sensor (driver)

`oer-ip-espressif-tsens-driver`: the sensor off and on, with the moment from
which it can be read. It names no chip. The unit's block (`../block`) has the words, the ranges and
the vendor's two waits; a chip gives what the sensor stands on as the block's `Supply`: its clock,
its reset and the analog side. On the ESP32-S31 it is the root's `SensorSupply`.

- `TemperatureSensor` is the sensor off with what it stands on: a power-on borrows it. Taking it opens the sensor's clock
  and writes the switch-off once, which shuts it: the words lie in the LP domain, which keeps them over a
  program's reset, and a store into the sensor's block is lost behind a shut clock.
- `Powered` is made by a power-on and knows when the sensor is ready: 200 us behind it. Its end
  switches the sensor off and gives `TemperatureSensor` back, for a later power-on. The sensor's words are
  reached by the proof of its clock alone (the block's `ShutSensor`).
- `Powered::settled` waits for what is left, by the timer it is lent, and gives `Settled`. That
  is the one way to a reading, and it holds the sensor alone.
- `Powered::settled_by` is the same for a start, which has no executor: the hold it is lent spends
  what is left. The ESP32-S31's bootstrap reads the sensor so, beside the search of the PSRAM's read point.
- An operation that reads takes `Settled`. If it wrote the range, the 300 us behind that begin when
  `Settled` is let go, not at the write: a little later than they could, so that a plain
  function needs no clock.

**Inside an operation the vendor's steps stay.** A registration reads the sensor eight times, the
last four 72 to 220 us apart. Where the temperature crosses an end of its range just between
two of them, the next is made before the 300 us are over, as the vendor's own is.
