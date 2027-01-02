# PHY tracking contracts

See the [PHY architecture](../../README.md) for initialization, runtime
terminology and the ownership relationship with protocol runtimes and coex.

This module owns the source-derived tracking algorithms, Wi-Fi's only. It
does not grant RF access, stop protocol runtimes, or implement coexistence.
A pass runs on the registered state with RF open (`RfOpen`), inside the
owned radio transaction. A network queue credit, scheduler pause or CPU
mutex alone is not permission to mutate the shared PHY.

## When a pass is due

`owner::tracking_due(&PhyState, now)` answers `Due` or `NotBefore(t)`: due at
once after a registration, whose state was never tracked, and otherwise once
more than `TRACKING_PERIOD` (1 s, ESP-IDF's `PHY_TRACK_PLL_PERIOD_IN_US`)
has passed since the last pass's end. It changes nothing while it answers.
The owner asks after every registration and every wake, as the vendor asks
at every enable, and arms its own timer for `t`. The instant reflects the
source interval, not a measured maximum safe deferral.

## Execution

`target_port::owner::track` runs one pass of `phy_param_track_tot` and
records its instant in the state when it ends. Protocols are not paused; the
tracking graph brackets RF-sensitive regions with the grant-protect request.

A pass is a plain function: it yields to no task of its level, and the levels
above enter it as ever. The exclusive mutable borrow of the PHY serializes the
actor's tracking and retunes. Neither it nor grant protection checks
a hard-window calendar or proves RF exclusion. There is no
protocol-selected maintenance of individual operations. See the
[execution and timing scopes](../../README.md#runtime-sequence-and-timing).

## Operations and hardware effects

The following effects are implemented source operations. They are not a list
of operations qualified for concurrent radio use. The pass
(`target_port::pass`) runs its children in order inside one borrow of the
radio's registers and grant; completing one child does not release it.

| Operation | Selection and effects | Commit / restoration boundary |
| --- | --- | --- |
| [The pass](../target_port/pass.rs) | Registered policy ([parameters](parameters.rs)) selects RFPLL, Wi-Fi I2C, power and calibration, and temperature children. Inhibited policy skips hardware children. | The vendor's critical section is the borrow the pass holds; the pass writes no hardware of its own. A child's failure ends the pass after that child's take-downs. Inhibited completion does not mean calibration data was refreshed. |
| [Power compensation](power.rs), its procedure [`tx_power`](../target_port/tracking.rs) | Computes a temperature decision; a changed gain base is written into the state, then Wi-Fi's gain is published under the BBPLL calibration, the grant protect and the forced TX/RX. | The state's gain base and tracking temperature are written at the vendor's point, before the publication. An unchanged decision does not publish gain. Live gain publication atomicity is not qualified. |
| [Wi-Fi I2C tracking](i2c.rs) | A temperature-band change executes two field writes, each one whole analog-bus transaction whose four waits are each an observation settle of its own. | The new band is written into the state only after both writes. No band change means no writes. The analog bus must have one transaction owner. Safe overlap with active TX/RX is not established. |
| [Temperature sampling](../analog/temperature.rs) | Reads PHY-I2C range and sensor code; may also write a new range. This is not an unconditional read-only operation. | The sensor transition carries matching completions. Concurrent sensor/range access is not qualified. |
| [RFPLL correction](rfpll/README.md) | One plain function: the thermal gate, then the grant and the hardware frequency control off as levels around the bounded capacitor search and, for a non-zero delta, the frequency memory's signed correction. Production runs it as the RFPLL child of the pass. | Journal tests hold the vendor's order, the take-downs after a failed search and the gate; timing and physical range limits remain unqualified. |
| [Common calibration](../target_port/tracking.rs) | A temperature threshold selects DCODE, RX-gain calibration and channel restoration. | The branch restores MAC baseband and TX gain compensation before committing the common reference or entering the transmit branch. |
| [Shared TX calibration](../target_port/tracking.rs) | A shared TX threshold selects software frequency control, forced gain/TX-RX state, TXDC/PWDET and Wi-Fi's gain publication. | The graph restores its baseband/control and gain-compensation state. This is not proof that every protocol's MAC, key, TSF or DMA context is unchanged. No selected branch means no hardware actions in this child. |

The TX power is one plain function. Its levels, each taken down once on
every way out (`scope::within`), are the vendor's: the BBPLL calibration
(`phy_bbpll_cal`) ⊃ the grant protect ⊃ the forced TX/RX
(`phy_wifi_set_tx_gain_new`) ⊃ the 32 records of Wi-Fi's bank from the table
memory's base. No wait leaves through the timer: the force's settles are
1 µs each. A compact generator keeps only arithmetic state, never a whole
image. Wi-Fi's middle gain table holds three values (0, 0x80, 0x100), each
with its row of the seed (`tx::gain::BasebandGain`).

The transmit branch measures where the synthesizer stands and serves every channel: its three rows of the TX DC are one a
baseband gain and none a channel, as the registration's, measured on channel 11 (`BLOB_LIBPHY_TX_DC_ROWS_OF_NO_CHANNEL_20261231`).
It may run on any channel. Its last step publishes the gain memory of the channel that it is given, so that has to be the
one the radio is on, or a change of the channel follows, which publishes its own. How far the best code moves with the
frequency was not measured.

Full cold registration belongs to
[the registration](../target_port/registration.rs), not the periodic
pass. A serializable calibration snapshot does not certify hardware
restoration.

A pass is three steps, each its own call:

1. **Measure.** `measure_temperature` reads the sensor once. That read is
   the vendor's last child of `phy_param_track_tot`; here it comes before
   the pass. The value goes into the state, where the children read it,
   and comes back as `tracking::Measured`.
2. **Decide.** The application's policy decides; the PHY holds no
   threshold. The policy reads `PhyState::tracking_inputs`: the measured
   temperature, each branch's shift from the temperature it last ran at
   (`TemperatureShift`, in degrees Celsius), and the time since the last pass.
   It answers a `TrackingDecision`, a `Branch::{Run, Keep}` for each of the
   RFPLL, the TX power's recomputation, the common branch and the transmit
   branch. `Measured::decide` joins the decision to its measurement. It
   uses the measurement once, so no decision can be made on a value kept
   from before.
3. **Execute.** `track` takes the `Decided` and runs the vendor's children
   in their order, each as the decision names it. The Wi-Fi PHY-I2C band is
   not part of the decision: it is a table of the temperature, written on
   every pass where the band changed.

Both calibration branches are decided before either runs, on the same
measurement. Each branch commits that measurement as its reference. The
common branch's channel restore still reads the sensor where the vendor's
does, but that reading decides nothing. The vendor commits it as the
transmit reference and decides the transmit branch on it; that difference
is stated in the pass's comparison.

```mermaid
flowchart TD
    measure[Measure the temperature] --> decide[The policy decides on the measurement]
    decide --> rfpll{RFPLL?}
    rfpll --> band[Wi-Fi PHY-I2C band, by its table]
    band --> power{TX power?}
    power --> common{Common branch?}
    common -- run --> rx[D-code, RX gain, channel restore]
    rx --> tx{Transmit branch?}
    common -- keep --> tx
    tx -- run --> txdc[TX DC through the power detector, gain]
```

## Current parent and grant boundaries

The pass follows `phy_param_track_tot` in the pinned esp-phy-lib:

```mermaid
flowchart LR
    owner[Exclusive physical owner] --> pll[Optional RFPLL]
    pll --> wifi[Wi-Fi I2C and power]
    wifi --> cal[One RX/TX calibration call]
    cal --> temp[Temperature acquisition]
    temp --> restore[Checked radio restoration]
```

The combined calibration call keeps one RX reference and one shared TX
reference. When RX channel restoration replaces the sample, TX demand is
reevaluated against that sample. Wi-Fi's TX result completes inside one
frequency/forced-gain envelope. Each result is written into the state's
place when its procedure gives it, and a branch's reference when the branch
has ended; a failed pass ends with its error and leaves the caller no PHY
(`owner::track`), so nothing half-written is read. Each measurement
branch explicitly disables Wi-Fi baseband: after DCODE and before RX gain
calibration, or after TX PBus clearing and before calibration bandwidth setup.
This register operation is not a substitute for physical maintenance admission.

The vendor RX branch and shared TX branch each acquire and release grant
protection separately, as does RFPLL. The pinned `libcoexist.a` (`fa152b3b`)
provides strong hooks that request/release an event through the coex timer
engine. OER follows those brackets: each calibration branch runs inside the
request's guard (programmed at its making; inside it a level whose take-down
restores the TX gain compensation, so the restore comes before the release),
the RFPLL and the TX power run inside one at the vendor's positions, and all
go through `PhyGrantProtectPort`, whose `protect` gives the guard. The pass's
guard (`Clocked::protecting`) holds the arbiter's clock and lends the timer of the request beside
the shared PHY, so the request is programmed in every configuration, including Wi-Fi alone. The
hooks do not themselves wait for a grant acknowledgement or prove MAC/DMA
quiescence. OER retains the exclusive mutable radio-domain borrow through the
complete call; the current pending-state admission supplies no additional
hard-window or exclusive-grant check. A failed calibration branch takes its
scopes down in the reverse of their set-up, the compensation's restore and the
grant's release last; the vendor has no failure path here (SOURCE: libphy
`phy_cal_param_track`, its root reads no child's answer).

The vendor composition combines archive request/event mapping with ROM release
and timer operations. Its initializer installs the new mapper in the callback
table used by ROM release. The PHY request selects event 48, timer 5 and request
kind 2 (hardware selector 0), with zero timing arguments; the arbiter reserves
timer 5 for it and lends only timers 0 through 4 to the coexistence policy. Neither zero timing
arguments nor a successful return establish an indefinite or exclusive grant.
`coex_status_get` delegates to a software-state accessor; it is not a hardware
grant acknowledgement. A physical protection proof needs independent hardware
observations of active exchanges and release.

The physical grant request has no nested-acquisition count. The shared owner
serializes it; independent callers cannot manufacture separate grant leases.
MAC, DMA and peer reception require their own completion proofs.

A failed pass returns no owner. Earlier completed power or RFPLL children
remain committed; the outer pass does not roll back already executed hardware
operations.

## Timing observations

The PHY keeps no recorder of its own: a measurement is an event under `oer_trace`
with its reader in a probe, added in one change with it. Default observers
require no clock or storage.

The vendor's temperature-tracking debug policy has no counterpart: a test
that forces a branch decides `Branch::Run` for it. The PHY has no code under
the debug-control class (`cfg(oer_debug_control)`).

The RX gain's recalibration calls `rx::gain::rx_gain_unless_busy`, the searches and the
publication of cold registration's `rx_gain`, under the exclusive PHY owner, over the state's
tables in their place. The policy says beforehand what it does about a channel that is busy
where the gain is calibrated, 2 484 MHz whatever channel the radio is on (`Busy`): go on as the
vendor's does, which does not listen, or listen for one estimate and keep the codes of the last
calibration. A branch that kept them stays due, so when it is asked for again is the policy's. Its waits are bounded settles and polls; it does
not yield. Journal tests hold the procedure's order and every way out.

A PHY delay (`wait::delay`) distinguishes minimum hardware settles
from bus-admission and readiness retry backoff. Named nonzero settles up to
20 µs use the synchronous short-delay backend, which counts `mcycle` at the
adopted CPU frequency with interrupts enabled. Longer settles and all retry
backoffs use the caller's `oer_portable_time_contracts_clock::Timer`, capturing the absolute deadline
when the wait is created. An elapsed timer deadline needs no wake registration;
a future deadline uses ordinary timer wake registration. Several completed
waits may permit more hardware steps in one poll. The maximum
poll observation must therefore be considered independently of total pause time.

## Physical ownership and errors

The vendor admission runs tracking with protocols active under the lease and
the grant-protect brackets. It does not establish that a smaller exclusion scope is safe for an operation
the vendor does not run that way. No active-radio operation is admitted based
only on its name or on a similar driver for another chip.

A CPU critical section does not stop DMA. The async target executor must not
hold a CPU critical section across timer waits. The outer owner instead
retains its exclusive radio-domain borrow until terminal completion or failure;
that borrow and the grant-protect request do not establish an RF quiet window.
A failed or abandoned tracking epoch cannot yield a ready owner without the
required reset/recovery.

A PHY operation may restore baseband enable bits. The caller must establish
its required postcondition after execution before publishing descriptor or
interrupt ownership. Existing `RxRingHalted` teardown rebuilds a new descriptor
epoch; it is not a transparent pause for outstanding upper-layer RX leases.

Source timestamps record the pass's execution. They are not
independent evidence of RF quality, completed calibration branches or an
externally granted radio interval. Temperature-reference commits and typed
child outcomes remain the algorithm's completion authority.

`PhyParamTrackingOutcome::calibration` reports the committed common and transmit
calibration branches, and of the common one what it heard and whether it kept its codes
(`CommonProgress`). A branch that the decision keeps is reported as not run. Wrong or incomplete child
completions cannot publish this progress. `wifi_i2c_changed` reports a
Wi-Fi PHY-I2C band change whose two field writes completed. These flags do
not measure RF quality.

The D-code is one plain function
([`analog::dcode::dcode`](../analog/dcode/procedure.rs)), run whole by the
calibration tracking's program: its waits are spun
settles and analog-bus windows. A
wait that runs out is written to the PHY's record at `TrackingDcode`.

D-code visits Wi-Fi channels 1, 5, 10 and 14 through the frequency-table
switch path. Each switch waits for channel readiness (at most 10 000 samples
a microsecond apart; a frequency never ready ends the D-code with a
`PhyFault`, `FrequencyReady` in the record) and updates NRX once before CKGEN reset and two
D-code reads. It does not perform a full capacitor search.
Channel readiness is not an analog lock measurement. The standalone tracking
RFPLL operation remains distinct from these channel switches.

RX gain recalibration visits 2484 MHz through the initialized frequency table,
using the same table-selection entry as D-code. Direct synthesizer programming
remains a separate entry for cold frequency-table construction. RX gain does
not run a capacitor search merely because its input is expressed in MHz.

The RX-gain root retains newly measured per-gain DC and the five fine radio DC
pairs of `phy_rxdc_fine_cal` until both gain banks are published. Each Wi-Fi
entry selects the fine pair of its baseband-bit population, saturated at the
last code; the shared Bluetooth/IEEE 802.15.4 bank uses fixed baseband DC with
its own per-gain radio DC. The fine searches follow Wi-Fi gain zero, each
starting from the previous pair after its code is acknowledged. A timeout
cannot advance a search to measurement.

Every `phy_force_txrx_off_new` pair is one level, `ForceTxRxPair`, at the
depth its caller names (`ForceTxRxDepth`), for the vendor's nesting count: the
common branch and the TX envelope each enter at the outermost depth (force,
then release), their nested channel and gain children force again at their
end, and deeper pairs touch no hardware. `phy_close_rf` does not force TX/RX. Parent semantic state is committed only after the
complete calibration child, including channel and baseband restoration.

The channel and runtime gain regeneration use the current S31 Wi-Fi coefficient
profile from `phy_wifi_get_tx_tab_new`, with provenance beside the source
constants. Wi-Fi adds its independent signed-byte adjustment to the gain base;
Bluetooth/IEEE 802.15.4 retains a separate subtractive attenuation input.
The Wi-Fi adjustment belongs to semantic Wi-Fi state and its calibration
snapshot. Gain calculation, calibrated coefficient selection and gain-memory
publication remain separate boundaries. Matching their effects does not
establish RF power accuracy or qualify the enclosing RXCAL/TXCAL parent.
The current archive initializes its additive adjustment to zero, but calibration
backup/recovery preserves it and init-parameter loading does not clear it.
Zero at startup is therefore not a lifetime invariant. The comparison exercises
restored synthetic values through the actual gain callback.
The production semantic state does not import this vendor calibration image.

The independent signed Wi-Fi gain adjustment survives runtime tracking and
snapshot replay. It is not a TXCAL result or a lifetime-zero invariant; RF-test
MAC power selection stays outside the tracking graph.

The tracking pass's TX-DC/PWDET child uses the current archive's Wi-Fi form
(registration also runs its BT/154 form) through one bounded target executor. Its initial TX-on prefix includes the final
selector-five PBus command before SAR configuration, followed by separate
per-row path and baseband-gain settings. The child restores its retained
power-detector fields before publishing measured DC rows. These measurements
do not update the independent Wi-Fi additive gain adjustment.

Compiled comparisons cover ordered control effects and calculated rows under
modeled peripheral inputs. They do not qualify physical SAR accuracy.

Each tone-SAR conversion waits for its ready bit within its own settle.
Exhaustion is a `PhyFault`, `SarReady` and its site in the record; it is distinct
from the global executor operation limit. A failed conversion cannot publish a measured sample. The enclosing TX-DC root
propagates this failure through its cleanup without publishing DC coefficients.

Runtime TX DC/PWDET reports five separate timer groups: PBus, search settling,
tone arming, SAR triggering and root setup/cleanup. PBus waits distinguish a
busy command start from waiting before a completion-edge read. SAR ready and
not-ready counters consume existing status completions. Repeated not-ready
samples are synchronous polls in the finite calibration executor, not timer
waits; these counters reveal that work without adding reads or changing retries.

RX gain and cold registration retain unobserved delay factories. Diagnostics-off observers do
not request deadline measurements. Lateness includes delay-future construction,
executor resumption, timer polling and timestamp sampling; it is not a pure
scheduler-latency measurement. Instrumentation still has a cost, especially
for microsecond waits. Wait times lie inside the enclosing operation/poll/gap
intervals and must not be added to those parent totals.
