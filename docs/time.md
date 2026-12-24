# Clocks, stamps and alarms

How time is represented across the stack. The values are in `oer-portable-time-values`
(`portable/time/values`), the monotonic clock's ports in `oer-portable-time-contracts-clock`
(`portable/time/contracts/clock`), and the radio ports' clock vocabulary in `oer-protocols-radio-contracts-installation` (`protocols/radio/contracts/installation`); measured
facts about the Wi-Fi stamp are cataloged as
`HIL_OPEN_MAC_LOCAL_TIME_RATE_2026_10_03` in
[hil-open.toml](../soc/espressif/esp32s31/registers/evidence/hil-open.toml).

## Three kinds of time object

- A **clock** reads "now" in its domain and nothing else: `oer_portable_time_contracts_clock::Clock<D>`,
  the image's monotonic time where it names no other, a port's `now()` for its radio domain.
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
| Monotonic CPU time (`Monotonic`) | the system timer, through `oer-portable-time-embassy` | `oer_portable_time_values::Instant` | itself |
| The boot's (`Boot`) | the system timer from its own zero, before the image has a clock | `oer_soc_espressif_family_boot::wait::BootInstant` | the image's lies 2^31 µs later on the same counter; nothing converts one to the other |
| ESP32-S31 Wi-Fi MAC local time | `WIFI_MAC_LOCAL_TIME` (`MacLocalTime`), widened by `MacTimeline` | `Ieee80211Instant`, `Ieee80211Stamp` | affine; its relation owner is the lower-MAC port backend, generations `Ieee80211ClockGeneration` |
| An interface's TSF | the MAC's TSF of that interface | `TsfInstant`, as `VifTsf` with its interface | affine to the port's radio clock (`TSF_RELATION`, `TSF_DRIFT` = 200 ppm: the AP's timer and the station's crystal), sampled by `TsfSample` |
| FTM | the exchange's timestamps | `FtmTimestampPs`, 48-bit picosecond wire values | none |

A TSF generation (`TsfGeneration`) starts with the epoch each relation owner
is created with (`LowerMacConfig::tsf_epoch` for the S31 core), so two owners
never share one, and jumps at: a channel change, an interface
(re)configuration, an AP TSF restart, a station TSF set beyond the relation's
bound, and a TSF crossing 2^64 (the TSF is never treated as modular). A
sample of another generation does not convert (`StaleSample`).

## Rules

- A sans-IO protocol takes time as values of its own domain. A deadline it
  returns for the executor is a monotonic `Instant`; an instant it returns for
  a hardware alarm stays in that alarm's domain, and the driver arms it.
- Domains do not mix at the type level: a port's instants are
  `DomainInstant<D>` of its domain `D`, a coordinate in its owner's epoch.
  Raw microseconds establish no relation between clocks.
- Arithmetic belongs to `oer-portable-time-values`: `DomainDuration<D>` spans add only
  to instants of the same domain. Checked operations return `None` outside
  the represented range; nothing wraps, narrows or clamps, but for the explicit
  saturation of a domain whose instants are deadlines (`Deadlines`: the image's and
  the boot's). `DomainWindow` is
  non-empty and half-open; touching windows do not overlap.
- Time crosses domains only through `ClockRelation<A, B>` (identical, or
  affine within a drift bound), a `RelationSample<A, B>` of back-to-back
  readings with its uncertainty and generation, and one projection both ways
  whose uncertainty is a span of the target domain. A port publishes its
  relation to monotonic time in `ClockInfo<D>::monotonic`, or `None`.
- Only a relation owner's `GenerationSource` makes a `Generation`.
- Time-exact work stays in its domain: the station follows the AP's TSF by
  the MAC local time between a beacon's stamp and now, not through monotonic
  time. A software handoff bound is monotonic: the HE Trigger and NDPA
  response windows count from the frame's executor handoff.
- The hot path only records: a received frame carries
  `RxTimes { handoff, stamp }` with the raw stamp, and no clock is read on
  reception. A consumer that needs the reception time converts the stamp.
- Hardware counters and alarms belong to their driver and reach the layers
  above as read-only capabilities (`MacLocalTime`) or port operations.
- Only adapters, the executor binding (`soc/espressif/family/platform/executor`, the time
  driver) and the firmware depend on `embassy-time`, dev dependencies
  included; every lower layer reads and waits through the `oer-portable-time-contracts-clock` ports,
  takes its timer from its owner or caller, and is tested with
  `oer-portable-time-model`.
