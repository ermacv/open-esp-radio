# ESP32-S31 PHY architecture

This crate owns S31 RF algorithms, calibration state and the PHY's
procedures over the hardware. It consumes typed HAL operations; it does not link the vendor PHY
library. Protocol runtimes own their MAC, descriptors, interrupt routes and
connection state. In the built tree a probe holds the shared radio domain
and calls the PHY's lifecycle, retune and tracking itself.

The [chip overview](../../../README.md) links protocol and coexistence scopes.
The [tracking contract](src/tracking/README.md) is the
canonical reference for demand, admission, cancellation and restoration.

## Terminology and phases

| Term | Meaning in this module |
| --- | --- |
| Initial calibration | Measurements and hardware setup performed during cold registration, before a protocol receives its operational radio owner. |
| Calibration results | Retained measurements and derived configuration. Having these values does not prove that hardware currently contains them. |
| Restore / replay | Re-establishing hardware from retained results after an invalidating power/reset transition. It is distinct from measuring new results. |
| Runtime tracking | The service of observing operating conditions, deciding which RF parameters need attention and executing admitted updates. It is an umbrella term, not a PLL-only operation. |
| Compensation | Computing and publishing an adjustment from an existing calibration model, such as temperature-dependent power/gain or analog-I2C band selection. It can still change hardware used by active traffic. |
| Recalibration | Repeating selected measurements or searches, such as common DCODE/RX gain or class TXDC/PWDET calibration. It does not necessarily repeat the full cold graph. |
| Maintenance | The execution interval and ownership transaction around tracking or another disruptive PHY operation. Demand for maintenance is not permission to execute it. |
| Packet reception adaptation | Per-frame AGC, carrier/frequency correction and channel estimation in the receive path. These are not the runtime temperature-tracking scheduler. |

RFPLL capacitor correction is named by its actual operation; it must not be
confused with complete frequency initialization or a proof of PLL lock.
Likewise, restoring MAC baseband enable is not restoring a protocol's DMA,
interrupt or connection epoch.

```mermaid
flowchart TD
    Power[Unique powered radio] --> Init[Cold registration and initial calibration]
    Init --> Registered[Registered PHY state and physical owner]
    Registered --> Role[Protocol operation]
    Role --> Demand[Read-only tracking demand]
    Demand --> Admission[Composition admits maintenance]
    Admission --> Track[Selected compensation or recalibration]
    Track --> Restore[Restore protocol hardware and checked release]
    Restore --> Role
    Track --> Fault[Failed epoch retained; reset required]
    Restore --> Fault
```

[Registration](src/target_port/registration.rs) calibrates in full every
time: no retained calibration seeds it. The registered state's results are
read through the guard as a diagnostic snapshot (`calibration_snapshot`).
Runtime tracking is not a substitute for reset or retained-sleep wakeup
replay.

## Owners and dependencies

| Owner | Responsibility | Boundary |
| --- | --- | --- |
| [Calibration](src/target_port/registration.rs), [analog](src/analog.rs), [RX](src/rx.rs), [TX](src/tx.rs) | Finite measurements, searches, ordered hardware actions and their results | No network sockets or protocol scheduling policy |
| [PHY state](src/state.rs) | Configuration, calibration results and temperature references | Values do not grant register access |
| [The one owner](src/owner.rs) and its [target operations](src/target_port/owner.rs) | The state's place, the registered handle, the proofs of RF open and closed, and when a tracking pass is due | The registered state has its own type; RF open and closed are proofs the operations take and give |
| [Tracking](src/tracking.rs) and [waits](src/wait.rs) | The tracking pass's measure, decide and execute; the PHY's waits on the caller's timer | No independent RF arbitration |
| [Target port](src/target_port.rs) and [registers](src/registers.rs) | Driver sequences over the PHY's own registers and the atoms of their blocks | Hardware access is borrowed from the admitted owner |
| [Hardware coex control](../../../../family/radio/coex/README.md) | Recovered timer requests, PTI, clock conversion and withdrawal accounting | Programmed timer identity is not an RF grant |

```mermaid
flowchart TD
    W[Its owner: the PHY's place and the radio domain] --> L[Radio domain]
    T[The owner's tracking timer] --> L
    P[tracking_due over the PHY state] --> T
    L --> E[PHY procedures]
    E --> H[HAL / semantic PAC]
    H --> RF[Shared RF / PLL / analog buses / baseband]
    E --> G[Grant-protect request]
    G --> C[Hardware coex timer bank]
```

PHY supplies the algorithms and the state; its one owner runs registration,
close, wake, the channel and tracking; coex supplies the hardware arbitration
mechanism. The domain lent to an operation by `&mut` serializes the PHY's
register access. Tracking brackets RF-sensitive regions with a grant-protect request
instead of pausing protocols. A coex timer reply or PTI is never an ownership
proof for the shared PHY, and the request bracket does not prove exclusive RF
access.

The Wi-Fi airtime scheduler selects packet service within a MAC epoch. It does
not own the shared RF resource and cannot independently admit PHY maintenance.

## Power lifecycle boundary

The PHY's life is its guard's, `Phy`, whose destructor is the PHY's
take-down. Within it RF's state lies in the PHY's place, and the guard lends
the view of the state it is in: `RfOpen`, `RfClosed`, or `Rf::Out` when an
operation failed or was let go.

```mermaid
stateDiagram-v2
    [*] --> Open: register (the guard made over the PHY's place)
    Open --> Closed: close
    Closed --> Open: wake
    Open --> Open: a channel, a tracking pass
    Open --> Out: an operation's failure or its future let go
    Closed --> Out: a wake's failure or its future let go
    Open --> [*]: the guard's end
    Closed --> [*]: the guard's end
    Out --> [*]: the guard's end
```

The take-down holds the PHY's module clock (a no-op where RF is
open), makes the close's edges,
writes the PHY's own power, enable and reset fields off and
releases the calibration's module and, last, the PHY's module, so the next
registration holds them once.

RF close runs the current-vendor pre-close temperature observation and the
complete finite `phy_close_rf` graph: it disables hardware frequency control
and AGC, closes the RF and frontend/baseband domains
and publishes both retained analog close images. Any failure, the
temperature observation's among them, leaves RF out.

Retained wake executes the complete current-vendor wake parent in recovered
order within the registration: frontend/baseband and
analog-I2C power, retained frequency publication, channel and TX-cap state,
PBUS boundaries, PHY and AGC register updates, CKGEN reset, then restoration
of hardware frequency control, BBPLL, force-TX/RX and baseband mode. Every
started failure leaves RF out.


### The registers and their loan

The chip's root gives the PHY's partition as the PAC has it (`PhyPartition`), and `PhyRegisters` is made of it once: the
registers of the PHY's operations, the analog bus, which its take-down writes over too, the timer of its request to the
arbiter and the word that it writes back in the MAC's block. Its partition is not reached through it, so whoever holds
it by `&mut` is the one who may use the PHY, by the operations of `registers` alone. `into_partition` gives it back for the
root's reunion. `PhyModule::over` borrows it and the radio's clocks, with no write.

`PhyModule::clocked` switches `PERIPH_PHY_MODULE`'s clocks on where they are off and lends the view `Clocked`; a view let go
leaves them held, and `Clocked::release` alone switches them off (RF's close and the take-down). The clocks' guard is the
HAL's ([`hal`](../../../hal/README.md)), and a loan keeps its proofs beside the registers. The view lends for one operation:

- `hardware`, the registers and the bus (`PhyHardware`);
- `calibrating`, a level: the calibration module's clocks held, and released at its end whatever the outcome. Its loan says
  so in its type (`WithCalibration`, `registers::access::CalibrationAccess`): what reaches the baseband's receive block, which
  answers no load without those clocks, takes no other;
- `protecting`, a level: the arbiter's clock held, its loan (`PhyLoan`) with the grant-protect request;
- `sensed`, the registers with the powered temperature sensor's `Reader` beside them (`SensedHardware`). `SensorAccess` has
  the sensor's code, one read of its control word, and its DAC field read and written over the bus, a `Range` written as a
  field. A write tells the reader, from which the sensor's driver counts the range's wait.

A device of the PHY's is lent by value for as long as the loan is borrowed (`registers::pbus` and those beside it). At rest,
while no guard holds the PHY's place, a diagnostic reads the front end's settings through `PhyModule::read_front_end`, which
holds the clocks for the reading and lends nothing that writes. No loan leaves a request programmed, and none leaves a field
to write back: a calibration that changes a field that the registration set writes the registration's value back at its own
end (the front end's `restore_txdc_power_detector` writes its `POWER_DETECTOR_REGISTRATION_TABLE` and `_CALIBRATION`; the
Bluetooth TX-power control's `Restore` writes the byte that the registration's analog configuration wrote), and the RX-DCO
control field is cleared and left at the value that a stand run found it to hold (`ReceiveDcOffset::clear_control`,
`ReceiveDcOffset::leave_control`).

Under `test-support`, `hooked` puts the same values together over a journal, for this package's tests and for those above it.

### The one owner

The PHY is a guard (the rule *A level is a guard*). Its parts rest in one
place in the owner's frame, `PhyPlace`: the `PhyModule` (the
radio's clocks and `PhyRegisters`, each borrowed), the
PHY's state, the timer and RF's state. `PhyPlace::place` makes it where it lives: the
PHY's take, which writes no register: the grant-protect request is a guard
that lives inside a tracking pass alone, so none is programmed at the take.
A registration resets the PHY's baseband before its writes: it holds the
calibration's clocks, whose first hold pulses `RST_WIFIBB`. Wi-Fi's start pulses
it again under the registered PHY, whose words keep their values
(`HW_S31_BASEBAND_RESET_AFTER_REGISTRATION_20261218`).

A registration borrows the place and gives the guard, `Phy`: that borrow,
one word, whose destructor is the take-down. So the borrow is the
proof that the PHY is down: while the guard lives the place is borrowed and a
second registration does not compile (the chip-ui case
`no_second_registration_while_a_guard_lives`); when it ends, its
take-down has run, and the place is free for the next. The guard is made
before the registration's first write, the hold of the PHY module's
clocks; the take-down runs inside the module's frame
(`PhyModule::take_down`), whose last write releases them, so the PHY's
take-down has no release to leave out (a host case over a journal-placed
domain holds it: `journal_tests/take_down.rs`). The
registration captures nothing as found: what it writes it writes whole,
its state among it. So every way out of the PHY's life takes it down
once, in the reverse of its set-up: a failed registration, its future let go,
or the guard's end. No path of failure is written, and no fact is stored of
how far a set-up came.

A take-down's own wait can run out as well, and then a field stays on that it
would have switched off. So a registration does not lean on the end before it:
ahead of its first calibration it writes the eight fields that a calibration
could meet on, or not written, each at its known value and without a look at what
stands there (`target_port/known_values.rs`). The journal tests of
`journal_tests/behind_a_failure.rs` make a wait run out at each stage and hold
the next registration against one that nothing failed before.

RF's state lies in the place and nowhere else: open or closed, with the
channel tuned last, or out. `Phy::rf` lends the view of the state it is in,
and a view has that state's operations alone (the chip-ui cases
`no_close_of_closed_rf` and `no_view_beside_a_view`). An operation takes its
view and gives the view of the state it left RF in. Before its first write
the place says that RF is out, and only the operation's success says
otherwise: after a failure or a future let go `Phy::rf` answers `Rf::Out`, no
operation is offered, and the PHY stays up until the guard's end. So a
failed operation does not take the PHY from under a MAC that still runs: the
MAC's stop comes first and the guard's end after it. That nothing is offered
is a run-time answer and not a refusal of the compiler
(`a_failed_pass_leaves_the_phy_up_and_offers_nothing`).

Whether the PHY module's clocks are held is the domain's accounting's, and
the place holds no value for it. The PHY's registers are reached through
`PhyModule::clocked`, which switches the clocks on where they are off and lends the view; only its `release` switches them off, and only the
close and the take-down call it. The journal tests of `journal_tests/owner.rs`
hold, an operation a case, which clock words each writes: the registration
and the wake hold them, the close and the guard's end release them, and no
other operation writes one.

The radio's clocks, `RadioClocks`, hold the words by which the modem is clocked and
their accounting; while the PHY is registered they are reached
through the guard (`clocks()`), and the PHY's registers through the view of
open RF alone (`hardware()`). So nothing else holds either while a guard lives, and
the reunion, which takes both by value, does
not compile then. The accounting keeps which modules are held. Each hold is a guard's: Wi-Fi's level's,
the calibration's, the pass's; the PHY's own is this guard's, inside which RF closes and opens
again, so there the clocks are a state that `PhyModule::clocked` asks of the accounting. Wi-Fi's level stands on the guard, by the session's word for it (`OnPhy`, the port's `LendsRadio`), so the PHY does not
end while Wi-Fi is on.

The operations (`target_port::owner`):

- `register` borrows the place and gives the guard, RF open. As ESP-IDF's calibrating first
  `esp_phy_enable`, it holds the `PHY` and `PHY_CALIBRATION` modules, runs
  over the state and releases `PHY_CALIBRATION` after calibration,
  whatever its outcome. The call is its acceptance point;
- `close` takes `RfOpen` and gives `RfClosed`: the temperature
  observation and `phy_close_rf` run and `PHY` is released, as the last
  `esp_phy_disable` does; the sensor's switch-off after it is the sensor's
  owner's. The registration stays;
- `wake` takes `RfClosed` and gives `RfOpen`: `PHY` and `PHY_CALIBRATION`
  are held again, `phy_wakeup_init` restores the retained registration
  without calibration and `PHY_CALIBRATION` is released, whatever its
  outcome;
- `select_channel` takes `RfOpen` and gives the next
  on the new channel; a failure leaves RF out, so no view is left on a
  channel the hardware does not hold (the chip-ui case
  `no_view_after_a_channel_selection`). It writes the PHY's own word in the MAC's block, which is Wi-Fi's: it takes the
  proof that Wi-Fi's register bus is open (`WifiBusHeld`), which Wi-Fi's level lends, and so does `track`, whose common
  branch restores the channel. It touches nothing else of the MAC: who
  runs a MAC quiets it first and lets it run again after
  (the port's `run::RunUp::quiet`);
- `track` takes `RfOpen` and gives the next with its outcome: one pass of `phy_param_track_tot`, Wi-Fi's
  only. As the vendor's periodic timer, it runs under the PHY lock alone
  (the guard's domain) and brackets its RF-sensitive regions with the
  grant-protect request, a guard of the coexistence's block (`grant_protect::Requested`)
  whose end releases it. The pass's instant is recorded in the state. A frequency-memory entry whose corrected capacitor code leaves 0
  to 511 is not written, and the pass's RFPLL outcome counts it
  (`entries_out_of_range`): that entry keeps the tuning it had;
- `measure_temperature` borrows `RfOpen`: a sensor read whose wait ran
  out leaves RF open, and nothing of the pass has run.

Every other operation that can fail gives its leaf cause and leaves RF out.
The guard and each view read the registered state (`state`); a view gives
its `calibration_snapshot`. A
tracking pass is measured, decided by the application's policy on the
measurement, and executed by `track` (`src/tracking/README.md`).

`MODEM_SYSCON.WIFI_BB_CFG` is the PHY's word, as at the vendor, where every
writer of it is a `phy_*` function (`registers::modem_baseband` lends it). The
PHY's open sets `WIFI_ENABLE` inside the registration and the wake and again
at their end, and the close clears it at its start and again inside
`phy_xpd_rf_new`: the second writes are ESP-IDF's adapter's, marked
`REDUNDANT:` at their sites. No other owner writes the word.

The take-down, the guard's destructor, has no wait but the bounded settles
of its analog writes and no refusal. In the reverse of the set-up's order
it holds `PHY` (so the registers are clocked), makes each edge of `phy_close_rf`, writes the
PHY's own fields that hold power, an enable or a reset to their named off
values (`registers::own_fields`: `WIFI_BB_CFG.WIFI_ENABLE` and the MAC's baseband interface,
the baseband's analog-I2C power `HP_ACTIVE_HP_CK_POWER.HP_ACTIVE_XPD_BB_I2C`;
`RF_PWC.XPD_RF_CIRCUIT` is the close's), leaves configuration (the AGC
update mode, the 40 MHz state, the tick's target) to the next take, and
releases `PHY_CALIBRATION` and `PHY`. What its bounded writes did is the
place's diagnostic record of the last take-down
(`PhyPlace::last_take_down`), which a probe reads.

`owner::tracking_due(&PhyState, now, period)` answers whether a pass is due: at once
after a registration, and otherwise once more than the caller's period (the vendor's is `TRACKING_PERIOD`)
(1 s, ESP-IDF's `PHY_TRACK_PLL_PERIOD_IN_US`) has passed since the last
pass. The owner asks after every registration and every wake, as the vendor
asks at every enable, and keeps its own timer for the next instant.

An operation that waits on the timer is a plain `async fn`; the others are
plain functions. Letting an operation's future go leaves RF out, and the PHY
goes down with its guard; letting a registration's future go takes the PHY
down, since the future holds the guard. No product path lets an operation on
hardware go; a stand run checks the take-down after a registration let go. A
guard is never forgotten (`mem::forget`). No function of the PHY's path fails
to return. The chip UI cases (`tests/chip-ui`) show that an operation keeps
its view for its length, that a view an operation took serves no other, that
one view is lent at a time and a state's operations are its own, that no
second registration runs while the guard lives, that the
channel's registers need the PHY's right, that the reunion does not
compile while the guard lives, and that no guard is forged.

#### The invariants of the PHY's guard

| # | Invariant | Rests on | After a guard is forgotten (`mem::forget`) |
|---|---|---|---|
| 1 | no memory is read or written by hardware or a handler through the PHY's state | no `unsafe` in the crate; no address of the state taken; no DMA into it | holds |
| 2 | the parts are never lost | they rest in the owner's frame; the guard only borrows | holds |
| 3 | the PHY's hardware is up exactly while a guard exists | the guard is made in one piece with the first write; its destructor | **does not hold:** up, with no guard |
| 4 | one registration at a time | the borrow of the right and the domain | **does not hold:** a second one builds over hardware that is up |
| 5 | the reunion only with the PHY down | the borrow | **does not hold** |
| 6 | a registration is as the first, whatever it finds | the take: the registration's opening makes the HAL's state idle with its hardware and writes what it sets whole; not the previous take-down | holds; the take finds what the forgotten guard left and makes it idle. A warm reset that kept hardware up is the same case |
| 7 | the order of operations | every operation moves its state's view, and RF's state lies in the place | holds for what exists |
| 8 | the take-down is right from any point | its writes depend on no leaf; its analog writes are bounded | by reasoning; the stand samples it from RF open, from RF closed and from inside a registration let go. With the analog bus dead it rests on reasoning alone: the close's three analog-I2C writes, each two bounded polls, so no more than six settles of 20 µs; no stand means made that bus fail |

`mem::forget` of a guard breaks 3 to 5 and nothing of memory. Nothing in
the tree forgets a guard, and the rule says none does.

## Conditions and cadence

The tracking pass reports what it committed (`PhyParamTrackingOutcome`).
The state keeps the last reading of the sensor without its moment: a pass is decided on a
reading made for it (`Measured`, used once). A due pass is not an instruction to
perform all heavy calibration: each child decides from its own references.
No hourly/daily calibration schedule or qualified maximum thermal deferral
is implemented.

## Runtime sequence and timing

A completed common RX calibration carries
[`PhyRxGainDcQuality`](src/rx/gain_calibration/quality.rs) alongside its
coefficients. It identifies convergence for every shared/Wi-Fi baseband gain
and the five `phy_rxdc_fine_cal` radio searches after Wi-Fi gain zero.
Exhausting a baseband search retains its initial pair; fine searches retain
their last correction. These vendor-compatible outcomes complete the transaction,
but do not mean every search converged. Completion flags describe lifecycle;
quality remains a separate result. A skipped DC branch has no new quality.

The source-derived tracking graph contains optional RFPLL work, Wi-Fi's
analog-I2C, power and calibration, followed by temperature sampling. Decisions in this graph use retained temperature;
the final sample must not be interpreted as the input to every preceding
decision. Temperature sampling can itself adjust the sensor's analog range.

`tracking_due` changes nothing while it answers. A pass records its instant
in the state when it ends; a pass that does not end records none, so the
next answer is still due. The period is the vendor's source interval, not a
measured maximum thermally safe deferral.

Nothing calibrates before the owner's `register`, which runs the
registration's procedure ([`registration`](src/target_port/registration.rs),
`register_chipv7_phy` as one text inside its three levels) over the state
it lent; every registration calibrates in full. A wake after RF close restores the
retained registration without calibration. `EmbassyClock` uses the timer
service of the executor that runs the session: its alarm, on the application's
level, acknowledges and pends, and the executor dispatches its timers. The power
detector's conversions run in the same task, on the same timer.

The parameter-tracking graph selects individual operations internally; no
protocol selects them as independent maintenance transactions. Active-traffic
publication of individual compensation classes is not a qualified execution
mode.

The RX gain is one plain procedure, [`rx::gain::rx_gain`](src/rx/gain.rs),
called whole by cold registration and by common tracking. It runs in the
caller's poll without yielding: every wait is a bounded settle or poll on the
settle counter, and it writes the coefficient tables into the place its caller
lends. Tracking lends a copy and publishes it to the state by one assignment
only after an outcome with its DC tables; a fault leaves the state's tables as
they were. Its levels (the shared field, a bank's RX-on, the PBUS debug mode)
are run by one scope, [`scope::within`](src/scope.rs), as are the other
receive leaves' (the crystal duty's set-up, the RX DCO control's clearing,
the saturation check's debug mode). A level is its set-up and its take-down;
the scope makes the guard before the set-up's first write, its destructor
runs the take-down once on every way out, a set-up that failed in its middle
included, and the scope answers the set-up's fault, else the body's, else
the take-down's, else the body's answer. No procedure holds a level's
guard.
Other required 1–20 us hardware settles are `oer_portable_time_contracts_settle` holds on
the settle counter the caller gives beside its timer (`wait::PhyTimer`):
on the chip, the HAL's `CycleCounter` at the CPU rate the runtime handover adopted.
A timer made with `PhyTimer::counted` tells its tally (`wait::WaitTally`)
of every wait as it ends, by kind (`Waited`: a spun or a timed settle),
with the time asked and taken by the image's clock, and of every poll that `Polled` names,
but one that a sample's failure ended, with its time by the settle's counter
(`wait::PollSpan`, another clock's); `PhyTimer::new`'s tally counts nothing and reads no
clock for it. A poll bounded in samples is one value
(`wait::poll::BoundedPoll`): its loop and the longest time it holds are read of it.
The transmit leaves are plain procedures in the same form, called whole by
cold registration, the Bluetooth TX gain and the transmit tracking branch:
the TX calibration environment and the power attenuation
([`tx::calibration`](src/tx/calibration.rs)), the TX capacitance's search
and its root, the power control point and the TX power
([`tx::power`](src/tx/power.rs)), the power detector's reference codes
([`tx::power_detector`](src/tx/power_detector.rs)), the TX DC offset
([`tx::dc_offset`](src/tx/dc_offset.rs)) and the TX DC through the power
detector ([`tx::dc_power_detector`](src/tx/dc_power_detector.rs)). Their
levels (the calibration environment, the PBUS debug mode, the TX DC entry,
the detector's path) are run by [`scope::within`](src/scope.rs). Each power-detector conversion is [`tx::sar::convert`](src/tx/sar.rs),
lent the registers and the settle counter: the tone armed, a settle of
1 µs, the SAR triggered, a settle of 2 µs, then readiness read, up to forty times, a microsecond held between each two, 39 µs
of holds, of a tone's conversion and of a reference's alike. The
ROM reference (`phy_pwdet_tone_start`) supplies the 1/2 µs minima and no
readiness deadline; the forty samples are ours, from the stand's measurement.
A read precedes the bound's end, so a sample that reads ready succeeds,
and the bound ends only the not-ready case, a `PhyFault` with `SarReady`
in the record, with no result read. Nothing of a conversion yields.
The IQ calibrations are plain procedures in the same form, called whole by
the baseband initialization of cold registration: the TX IQ's linear and
mismatch powers, its cover, its loopback, its calibration in both forms and
its root ([`tx::iq`](src/tx/iq/procedure.rs)), and the RX IQ's estimates, its
cover, its RF calibration, its data, its gain
search and its root ([`rx::iq`](src/rx/iq/procedure.rs)). Their levels are
run by [`scope::within`](src/scope.rs): the TX IQ's correction mode and,
inside it, in the Initial form the first tone path's control word and the TX
calibration's environment, in the Loopback form one level that holds the word
and sets up PBUS's debug mode, the loopback and its seven gain forces in the
vendor's order, and takes down the calibration's exit, the word and the
loopback in the vendor's order; the RX IQ's one level of the root's status,
the receive path and the loopback, the correction mode inside it, and two
calibration tones, each its vendor's start with the stop that belongs to it:
the gain search's the library's `phy_start_tx_tone_step_new(1)` and
`phy_stop_tx_tone_new`, the RF calibration's the ROM's
`phy_start_tx_tone_step(1)` and `phy_stop_tx_tone(1)`. Neither stop restores
the TX gain compensation its start cleared; as the vendor's, its next writer
is the registration's `ConfigureI2cTxRate`. The gain search writes the
loopback TX-IQ word (the vendor's `LB_TXIQ`) as TX IQ stored it and reads no
D-code. A level whose set-up fails in its middle is taken down
whole, so no fault leaves a level up. Both forms read the tone word where
their level is made and write it back at its take-down, so no calibration
leaves the word owed to the PHY's take-down. That value read for its
take-down is debt: what removes it is the table of the word's fields'
readers after the write-back and a stand reading of the word in the
calibration's region. Where each fault leaves PBUS's
mode, the loopback, the tone and the correction modes is held by a test of
each fault point.
Interrupts remain enabled and the physical owner remains held until terminal
restoration. The registration's settles longer than 20 us wait on
the caller's `oer_portable_time_contracts_clock::Timer` through `wait::delay`; the wake, the close and the
tracking pass never do.

Direct PBus, analog-I2C and TX-DC/PWDET status observations use a named
20 µs observation settle on the settle counter, including a final observation
after the limit is seen. This is a readiness policy, not a minimum delay or a
20 µs bound on a whole transaction. Timeout remains a typed failure.
The synthesizer's readiness, in the channel's selection and in the wake alike, is
polled each microsecond, 10 000 times at the most (`FREQUENCY_READY`): some 20 µs
on a board.

The temperature read ([`analog::temperature`](src/analog/temperature/procedure.rs))
is a plain function, `phy_tsens_temp_read` whole: the sensor's DAC read,
the code sampled, the temperature
computed in its range and the range's DAC written when the temperature lies
outside it. It runs over the atoms of the powered sensor its owner lends to
the operation (`registers::SensorAccess`: the code, the DAC
field's read and write over the bus) and needs no RF open: the
registration, the close, the channel's selection and a tracking pass each
take `Settled` (`ip/espressif/tsens/driver`), the sensor behind its wait and held
alone, and the PHY keeps none of it. The registration reads it eight times, the last
four 72 to 220 µs apart: a reading there may come within the 300 µs behind a change of
the range, as the vendor's own does. Each bus call is one
analog-bus transaction, each wait one 20 µs observation settle. A DAC read
from the bus outside the sensor's table is a `PhyFault`, the record
holding `TemperatureDac` and its code (zero, which the byte reads while the sensor's
analog side has no power, among them), and nothing is sampled or written. The final
temperature child of parameter tracking, the close's observation and the
registration's reads call it. The sensor's power is its owner's: powered
before a registration (as ESP-IDF's override does inside the vendor's
`phy_tsens_read_init`, whose own opening of the readout is not made: `cargo vendor-run pair tsens-read-init`), switched
off after a close and powered again before a wake.

The tracking pass ([`target_port::pass`](src/target_port/pass.rs)) is a
plain function: each child (the RFPLL's capacitor correction, the Wi-Fi
PHY-I2C band, the TX power's gain, the calibration tracking and the
temperature) is a plain function, its levels taken down on every way out,
and none waits on the timer.

The channel ([`target_port::channel`](src/target_port/channel.rs),
`phy_chip_set_chan`) is one plain function, called whole by the registration's
baseband, `select_channel` and the calibration
tracking's restore, each at the depth of forced TX/RX it holds. Three
scopes hold its levels (`scope::within`): the AGC off (its
take-down the DC memory's clear and the AGC's enable), inside it the
forced TX/RX its depth selects, inside that the BBPLL calibration. The
vendor runs the same take-downs on success and on failure, so both traces
are the vendor's. It reads the TX chain's places by reference, writes the
temperature it reads and the request it tunes into the state. A request
(`ChannelRequest`) holds a frequency of the PHY's table (`TableFrequency`)
and a width (`PhyChannelWidth`); a caller converts its own channel kind
where it holds it; the channel refuses nothing before its writes. With
channel 14's option on (`Channel14Mic::On`, the registration's choice)
every switch also writes channel 14's field and publishes the TX gain
again, as `phy_chan14_mic_cfg_new` does, and the tuned channel answers
its power cap (`PhyState::channel_power_cap`), which the owner of the
MAC's per-rate table applies when it builds it
(`PhyTxTargetPowerProfile::pair`). Its frequency step is
`set_table_frequency`; its two TX-capacitance transactions are whole
analog-bus transactions (`analog::i2c::write_byte`, `read_byte`). Every
wait in it is a spun settle, so its longest stretch is the whole channel,
said at its site with what it holds off: the longest one measured and the
frequency's ready poll at its bound, since a poll that runs out ends the
channel. A tracking pass says its own the same way.

Wi-Fi temperature-band tracking (T3) is a plain function: its two field
writes run in order, each one whole analog-bus transaction
([`analog::i2c::write_field`](src/analog/i2c.rs)) of two commands, each
command two waits (an idle host before its start, then its completion), each
wait a 20 µs observation settle counted from its own start, the settle's one
measured wait; only both writes done allow the retained band to commit. A field
write's value is a const item, placed in its field at compile time
(`routed!`). The same procedure serves the RX gain, the TX
calibration and the TX IQ loopback. A write that runs out is written to the
PHY's diagnostic record.

The PHY's diagnostic record ([`record`](src/record.rs)) keeps the last wait
of its hardware that ran out (a PBUS force test or an analog-bus
transaction, with its site) and a saturating count since the registration
began; a guard reads it as `state().record()`. A fault is one value
([`fault::PhyFault`](src/fault.rs)),
and every procedure and every operation of the owner (the registration,
the close, the wake, the tracking, a channel) answers it as it is: its
cause, transaction and site are the record's.

The PBUS procedures ([`analog::pbus`](src/analog/pbus.rs)) are whole: a force
test (one command, then its observations in one 20 µs wait begun after the
publication, the first observation the wait's first attempt; the command is
withdrawn whichever way the wait ends), the clear (twelve force tests
between the debug and work modes) and the force-TX/RX pair (`ForceTxRx`:
two phases of one word, each followed by a 1 µs settle, no observation).

The RFPLL and frequency procedures are whole too. The direct frequency
([`analog::rfpll::set_frequency`](src/analog/rfpll/procedure.rs)) programs
the SDM, polls the lock at most 100 times 20 µs apart (a lock not seen goes
on, written to the record as `RfpllLock`, and the outcome says so) and runs
the capacitor search; the table frequency (`set_table_frequency`) switches
to a built table's frequency and polls its ready flag at most 10 000 times
a microsecond apart, a `PhyFault` with `FrequencyReady` in the record when
it never comes. The
D-code and the clock generator's reset are [`analog::dcode`](src/analog/dcode.rs)'s;
the table, the capacitor correction of all 85 entries, the frequency's
publication and the channel frequency's initialization are
[`analog::frequency`](src/analog/frequency/procedure.rs)'s. Each is lent the
registers, the settle counter and the record, and ends in its outcome or in
one `PhyFault`; a parent's failure carries that fault, and the record keeps
the transaction and the site.

Diagnostics retain bounded timing and command observations and report only
after the root returns. Overflow or incomplete event pairing invalidates the
report; observer time and interrupts remain included.

No PHY procedure checks CPU admission: each runs to its end, its waits
bounded settles and polls, and the caller's level holds it off for that long.

The timing mechanisms have different scopes:

| Mechanism | Meaning | Enforcement / limitation |
| --- | --- | --- |
| Vendor minimum settle | Wait at least the required time after a hardware action | Named 1–20 µs settles count cycles on the counter beside the caller's timer; longer settles use the timer. Preemption can lengthen them. |
| Readiness deadline | Our bound for observing completion or giving up on busy hardware | Direct observations use 20 µs; SAR gives up after forty samples, 39 µs of holds, and accepts any ready sample. These are not vendor maximum delays. |
| RF admission | Decide whether the shared RF transaction may start | Pending tracking state and the owned PHY transaction; grant-protect brackets request hardware arbitration. No hard-window calendar, grant proof or one-period deferral bound. |

Finite execution limits are separate from those timing mechanisms:

| Mechanism | Established bound | Limitation |
| --- | --- | --- |
| [Direct bus polling](src/wait/poll.rs) and [the PHY's fault](src/fault.rs) | Finite observations per PBus/I2C operation; typed failure on exhaustion | Requires each MMIO access to return; nested operations have separate observation budgets |
| [DC/IQ estimator](src/calibration/estimator.rs) | Finite readiness samples, then measurement/start cleanup on missing-ready | Cleanup and settle calls must themselves return |
| [Calibration procedures](src/target_port/calibration.rs) | Finite gain-state loops | Loop counts do not bound IRQ interference or a stalled bus access |
| [RFPLL search](src/analog/rfpll/procedure.rs) | Both search directions terminate after finite samples, including unrecognized status values | Each sample invokes synchronous bus and settle operations |

The BLE radio owner arms the independent SoC deadline service around
physical lifecycle transactions and keeps the radio domain until checked restoration.
The board/application supplies explicit engineering budgets; PHY owns no timer
or reset peripheral. Hardware reset does not by itself establish a qualified
RF-cessation bound. A pending-future timeout, observed calibration maximum and
finite loop count cannot establish that stronger guarantee either. Failed or
expired work cannot manufacture runnable ownership.

Timing qualification must cover the complete action-to-hardware path, including
the procedures' waits, readiness retries, failure cleanup and the selected
runtime adapter. Every wait of at most 100 us requires hot-path classification,
with waits of at most 20 us reviewed first. Record the required minimum,
first-read placement, retry predicate and bound, implementation mechanism, and
measured elapsed time separately. Include variable-duration waits whose range
can enter this interval. A compiled semantic comparison alone does not qualify
these timing properties. Vendor references must include the linked firmware
and its ROM callees: ESP-IDF can override archive leaves, including the I2C
critical-section hooks. Code-placement comparisons require an aligned wait
baseline first.

CPU waiting time, RF exclusion and unavailable packet service are different
quantities. Async hardware waits can release the CPU while the radio remains
unavailable. The procedures use bounded hardware observations where
there is no owned completion interrupt. Moving those observations to a timer
does not make a long calibration harmless to traffic.

RX-gain host oracles exercise the same program and pure search arithmetic as
production. The frozen leaf/outcome projection exists only in tests;
hardware vendor comparison runs the real program through the validation owner.
There is no per-leaf child future or nested RX action/binding/completion path.
Every DC/IQ estimator
consumes the same root operation budget, while the fixed outer calibration
graph has its own finite structural bounds. Budget exhaustion cannot produce a
complete coefficient set, and failure retains the recovered cleanup and
outer-control restoration sequence.

The fixed bank encodings are generated at compile time and shared as read-only
data. Measured DC coefficients remain in the procedure that measured them,
and entry encoding borrows them. Compile-time budgets cover the largest values
the procedures keep.

RX diagnostics record only the root interval, its single-poll execution, three
disjoint direct phases and clock-free path counts. They do not install callbacks
inside the minimum-search loop. Search traces and elapsed hardware timing
remain separate measurement scopes.

Observed idle tracking maxima do not establish RF exclusion, packet delivery
or a worst-case hold bound. Grant-protect intervals time the request, not an
independently observed grant.

## Restoration and failure

The physical operation owns register access across all nested waits. The
protocol retains packet storage, DMA leases and its paused runtime. MAC or
baseband writes inside calibration cannot manufacture a resumable protocol
epoch. Release checks and the exact RX/IRQ handoff establish that boundary.

A pending demand wait is cancellable without starting hardware work. An
abandoned execution ends its borrows and loses the proof it took; the owner
has nothing to call. A failed execution returns its
typed failure and has consumed its proof, without automatic rollback. Holding
a CPU critical section across async waits is not the exclusion model.

Calibration completion, restoration completion and measured RF quality are
distinct outcomes. The existing branch flags establish the first, while
protocol restoration establishes the second. Neither proves EVM, calibrated
radiated power, sensitivity or sustained thermal stability.

## Source and validation boundary

The pinned `libphy` in [vendor artifacts](../../../vendor/artifacts.toml) supplies
the recovered parent order and child algorithms. Host and compiled vendor
comparisons check semantic state and ordered effects under modeled inputs;
they do not establish RF quality, physical exclusion or elapsed hardware timing.
What a test on the journal cannot show stands in
[its page](../../../../../../portable/machine/model/README.md#what-a-record-cannot-show):
an expectation by the author of a procedure repeats that author's misreading, so a
procedure's order and values are the vendor's only where the vendor's own ran beside it
(`cargo vendor-run`). The scenario `wifi-port` runs registrations, passes, channels and
take-downs on three boards, and judges no calibration.
[Tracking](src/tracking/README.md) and [RFPLL](src/tracking/rfpll/README.md)
describe the production algorithms and their terminal obligations.

## The vendor's sequence and a departure from it

Every procedure follows the vendor's trace: its order tests hold the bus's
sequence to the vendor's, to the transaction, on two journals, and hold
nothing of the code's structure. The vendor's trace is the one sequence known
to work on undocumented hardware. A deliberate departure changes what is
compared, by its kind; the vendor's trace stays the reference only where the
code follows it, and the departed part's reference is a stand record. One
departure stands today: the baseband's failure path
(`target_port/baseband.rs`, its `DEPARTURE`, kind 2 on failure paths only),
held by host tests on the device models.

| Kind | Example | The claim about the hardware | Host test | Stand |
|---|---|---|---|---|
| 1. The same trace | every procedure | none | two journals, the vendor's order | none |
| 2. The same state, another trace | two fields of one byte written in one transaction | the hardware does not need the state between | the journal against our own literal expectation; a second run of the vendor's order on a second model, the models' final states compared | builds alternated (A, B, A, B, A) from a verified power cycle: the registers' snapshot after the procedure, and its outcome (the lock, the calibration's codes) |
| 3. The same result, another algorithm | a search along a parabola in place of a sweep | the algorithm's premise (the response is unimodal) on every board, channel and temperature | a property over a family of device models: the result equals the exhaustive search written in the test, an oracle of its own; the count of measurements is at most the declared bound | first the whole curves recorded, the premise's proof; then builds alternated: the codes found and the radio's quality |

- **A model cannot say that a departure is safe.** It reads as written; the
  analog part may need the state between. The host tests of kinds 2 and 3
  hold the code to our claim; the claim is the stand's.
- **Kind 3 rests on "measure, decide, execute".** A faster search changes
  "decide" alone: which point is measured next, a pure function with no bus,
  held by the property. One measurement and the result's write stay the
  vendor's atoms, with their trace tests. A heavy branch is therefore cut
  into the three from its first writing, and the unit of trace equality is
  the atom, not the procedure.
- **Adverse models are part of a kind 3 test**: a flat response, two minima,
  noise, a minimum at the edge. The outcome is a result or a handled error.
  What the search does when its premise fails is decided for each case with
  the owner; a silent return to the exhaustive search is a fallback, not
  written without that word.
- **A departure is recorded at its site**: its `SOURCE:` names the stand run
  and says in one line what the vendor does. There is no list of departures.
- **Each departure changes on-hardware behaviour** and has the owner's word
  before its code.
- **Its costs are said with it:** a departed procedure no longer follows a
  vendor's update mechanically, and its premise may fail on a board the
  stand does not hold.

### An operation that looks redundant

Where the vendor's sequence holds an operation that looks redundant (a
write of a value the hardware already holds, a read whose result nothing
uses, a step a later step replaces, a procedure for a radio that is not
there), our code keeps it and says so at its site:

    // REDUNDANT: <what looks redundant>. <the evidence, cited>.
    // <what is not known, and so why it stays>.

A mark changes nothing: the trace stays the vendor's. Each mark is a
question for the stand; removing the operation is a departure of the table
above, with the owner's word and its own run. The marks are the list:
`git grep -n "REDUNDANT:"`.
