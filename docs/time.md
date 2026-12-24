# Clocks, stamps and alarms

How time is represented across the stack. The values are in `oer-portable-time-values`
(`portable/time/values`), the monotonic clock's ports in `oer-portable-time-contracts-clock`
(`portable/time/contracts/clock`), and the radio ports' clock vocabulary in `oer-protocols-radio-contracts-installation` (`protocols/radio/contracts/installation`); measured
facts about the Wi-Fi stamp are cataloged as
`HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03` in
[hil-open.toml](../soc/espressif/esp32s31/registers/evidence/hil-open.toml).

## Three kinds of time object

- A **clock** reads "now" in its domain and nothing else: `oer_portable_time_contracts_clock::Clock`
  for monotonic time. No port gives the clock of its radio domain.
- A **stamp** is a value the hardware recorded when an event happened. It
  carries its domain and the generation of its clock relation
  (`oer_protocols_radio_contracts_installation::RadioStamp<D>`).
- An **alarm** wakes something at an instant of its domain. An executor wait
  is an alarm of monotonic time (`oer_portable_time_contracts_clock::Timer`). A hardware timer of a MAC
  or PHY (station TBTT, the TSF timers) is an alarm of
  its own domain, armed through a port or driver operation, never an
  `oer_portable_time_contracts_clock::Timer`.

## Domains

| Domain | Counted by | Type | Relation to monotonic time |
| --- | --- | --- | --- |
| Monotonic CPU time (`Monotonic`) | the system timer, as an image's executor reads it (`oer-soc-espressif-family-platform-executor`); the two radio probes read it through `oer-portable-time-embassy` | `oer_portable_time_values::Instant` | itself |
| ESP32-S31 Wi-Fi MAC local time | the MAC's local time register (`MacLocalTime`) | `Ieee80211Stamp`, of a received frame (`RxMeta::timestamp`) | none in the code: no port says a frame's time yet |
| An interface's TSF | the MAC's TSF of that interface | `TsfInstant` | an access point's: tied to the image's clock at its start, without a drift (`TsfLink` of `oer-protocols-ieee80211-core-roles-ap`); a station's: none in the code |
| FTM | the exchange's timestamps | `FtmTimestampPs`, 48-bit picosecond wire values | none |

## Rules

- A sans-IO protocol takes time as values of its own domain. A deadline it
  returns for the executor is a monotonic `Instant`; an instant it returns for
  a hardware alarm stays in that alarm's domain, and the driver arms it.
- Domains do not mix at the type level: a port's instants are
  `DomainInstant<D>` of its domain `D`, a coordinate in its owner's epoch.
  Raw microseconds establish no relation between clocks.
- Arithmetic belongs to `oer-portable-time-values`: `DomainDuration<D>` spans add only
  to instants of the same domain. Checked operations return `None` outside
  the represented range; nothing wraps, narrows or clamps, but for the
  monotonic domain's explicit saturation for deadlines. `DomainWindow` is
  non-empty and half-open; touching windows do not overlap.
- Time crosses domains only through `ClockRelation<A, B>` (identical, or
  affine within a drift bound), a `RelationSample<A, B>` of back-to-back
  readings with its uncertainty and generation, and one projection both ways
  whose uncertainty is a span of the target domain.
- Only a relation owner's `GenerationSource` makes a `Generation`.
- Time-exact work stays in its domain and does not go through monotonic time.
- The hot path only records: a received frame carries its stamp as the port says it
  (`RxMeta::timestamp`), and no clock is read on reception. A consumer that needs
  the reception time converts the stamp.
- Hardware counters and alarms belong to their driver and reach the layers
  above as read-only capabilities (`MacLocalTime`) or port operations.
- Only adapters, the executor binding (`soc/espressif/family/platform/executor`, the time
  driver) and the firmware depend on `embassy-time`, dev dependencies
  included; every lower layer reads and waits through the `oer-portable-time-contracts-clock` ports,
  takes its timer from its owner or caller, and is tested with
  `oer-portable-time-model`.
