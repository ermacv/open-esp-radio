# Clocks, stamps and alarms

How time is represented across the stack. The values are in `oer-portable-time-values`
(`portable/time/values`), the monotonic clock's ports in `oer-portable-time-contracts-clock`
(`portable/time/contracts/clock`), and the radio ports' clock vocabulary in `oer-protocols-radio-contracts-installation` (`protocols/radio/contracts/installation`); measured
facts about the Wi-Fi stamp are cataloged as
`HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03` in
[hil-open.toml](../soc/espressif/esp32s31/registers/evidence/hil-open.toml).

## Three kinds of time object

- A **clock** reads "now" in its domain and nothing else: `oer_portable_time_contracts_clock::Clock<D>`,
  the image's monotonic time where it names no other. No port gives the clock of its radio domain.
- A **stamp** is a value the hardware recorded when an event happened. It
  carries its domain and the generation of its clock relation
  (`oer_protocols_radio_contracts_installation::RadioStamp<D>`).
- An **alarm** wakes something at an instant of its domain. An executor wait
  is an alarm of monotonic time (`oer_portable_time_contracts_clock::Timer`). A hardware timer of a MAC
  or PHY (station TBTT, the TSF timers) is an alarm of
  its own domain, armed through a port or driver operation, never an
  `oer_portable_time_contracts_clock::Timer`.

## A counter's ticks

A free-running counter (a hart's `mcycle`, a port's bus clock, the counter a test
lends) counts its own steps and no microseconds. What it says has two types of
`oer-portable-values-counter`, both of which name it:

- `Reading<C>`: where the counter `C` stood, at 32 bits, or `Reading<C, u64>`. It
  wraps at that width, so a reading has no order and no epoch: `since` gives the span
  between two. A hart's low word wraps in 13.4 s at 320 MHz; a span that can be longer
  is read at 64 bits, and `narrow` says when a record's 32 bits cannot hold it.
- `Ticks<C>`: a span. `SignedTicks<C>` is one with its sign: how far one reading lies
  after another, or before it.

A reading goes where its counter goes. Each hart has its own cycle counter, and
`oer_portable_machine_riscv::HartCycles` is no `Send` type: neither are its readings,
so a reading of one hart does not meet another's. Spans do, where one clock drives both
harts.

A span is a time only by its counter's rate: `oer-portable-time-values`'s
`CounterRate<C>` holds the counter's
`Hertz` and is bound to it as the rate is adopted (`CycleCounter::new`). The rounding
stands in the operation's name: a limit goes up (`ticks_up`, `micro_up`, `time_up`), a
measurement down (`time_down`).

`SettleCounter`, on which a driver's settle is counted, names its counter the same way.
A bare count is the counter's register, a word of a cell, or a field of a record that
crosses the link.

## Domains

| Domain | Counted by | Type | Relation to monotonic time |
| --- | --- | --- | --- |
| Monotonic CPU time (`Monotonic`) | the system timer, as an image's executor reads it (`oer-soc-espressif-family-platform-executor`) | `oer_portable_time_values::Instant` | itself |
| The boot's (`Boot`) | the system timer from its own zero, before the image has a clock | `oer_soc_espressif_family_boot::wait::BootInstant` | the image's lies 2^31 µs later on the same counter; nothing converts one to the other |
| ESP32-S31 Wi-Fi MAC local time | the MAC's local time register (`RadioAccess::mac_local_time`) | `Ieee80211Stamp`, of a received frame (`RxMeta::timestamp`) | none in the code: no port says a frame's time yet; the port compares two readings of it, a frame's and a key's removal (`MacTime`) |
| A settle's counter (`SettleTime`) | the counter a driver's settles are counted on: on a chip the hart's cycles, at the adopted rate | `oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PollSpan`, a poll's length; it has no instants | none: a poll's time and a wait's do not add |
| An interface's TSF | the MAC's TSF of that interface | `TsfInstant` | an access point's: by the instant of its zero, which its start answers (`TsfIs::Running` of `oer-protocols-ieee80211-contracts-lower-mac`); a station's: none in the code |
| FTM, one of each side | the counter that a side takes an exchange's times on | `FtmInstant` and `FtmSpan` of `FtmResponderClock` or `FtmInitiatorClock`, picoseconds modulo 2^48 | the answering side's span to ours, as if both ran at one rate: `FtmExchange::round_trip` of `oer-protocols-ieee80211-core-roles-sta`, the one place |

## Rules

- A sans-IO protocol takes time as values of its own domain. A deadline it
  returns for the executor is a monotonic `Instant`; an instant it returns for
  a hardware alarm stays in that alarm's domain, and the driver arms it.
- A length that a source gives (a settle, a bound) has no clock: it is a `Duration`, and the
  clock that counts it takes it in one named function (the boot's `on_its_clock`, and back in
  `remaining`).
- Domains do not mix at the type level: a port's instants are
  `DomainInstant<D>` of its domain `D`, a coordinate in its owner's epoch.
  Raw microseconds establish no relation between clocks.
- Arithmetic belongs to `oer-portable-time-values`: `DomainDuration<D>` spans add only
  to instants of the same domain. Checked operations return `None` outside
  the represented range; nothing wraps, narrows or clamps, but for the explicit
  saturation of a domain whose instants are deadlines (`Deadlines`: the image's and
  the boot's). `DomainWindow` is
  non-empty and half-open; touching windows do not overlap.
- An interface's TSF crosses by the instant of its zero: the port that starts it reads the
  image's clock right behind the write, and the two go at one rate for as long as it runs.
  The instant lies later than the zero by that read, never before it.
- Only a relation owner's `GenerationSource` makes a `Generation`.
- Time-exact work stays in its domain and does not go through monotonic time.
- The hot path only records: a received frame carries its stamp as the port says it
  (`RxMeta::timestamp`), and no clock is read on reception but the MAC's own, behind a key's
  removal. A consumer that needs
  the reception time converts the stamp.
- Hardware counters and alarms belong to their driver and reach the layers
  above as readings of what is clocked (`RadioAccess::mac_local_time`, of an open MAC) or port
  operations.
- Nothing on the chip reads a global clock: every layer reads and waits through the
  `oer-portable-time-contracts-clock` ports, takes its timer from its owner or caller, and is
  tested with `oer-portable-time-model`. The program lends the first one
  (`soc/espressif/family/platform/executor`).
