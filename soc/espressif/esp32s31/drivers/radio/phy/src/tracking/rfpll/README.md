# RFPLL capacitor correction

The RFPLL child of the tracking pass is one plain function,
[`target_port::tracking::rfpll`](../../target_port/tracking.rs). Its source
reference is `phy_rfpll_cap_track_new` and `phy_rfpll_cap_correct_track` of
the pinned esp-phy-lib `libphy.a` (`soc/espressif/esp32s31/vendor/artifacts.toml`).
This module keeps the decision alone: [`Request`](../rfpll.rs), the
temperature, the RFPLL's reference, the channel and the debug policy's
threshold.

```mermaid
flowchart TD
    gate{Temperature moved by the threshold?} -- No --> skip[No hardware, reference kept]
    gate -- Yes --> grant[Grant protect]
    grant --> off[Hardware frequency control off: calibration mode, 2 µs, boundary observed]
    off --> search[Capacitor search]
    search --> delta{Delta non-zero?}
    delta -- Yes --> memory[Correct the 85 frequency-memory entries, restore the channel index]
    delta -- No --> on
    memory --> on[Hardware frequency control on: idle mode]
    on --> release[Grant released]
    release --> commit[Temperature becomes the reference]
```

## The gate

The vendor admits work when the absolute difference between the signed
current and reference temperatures is **at least** the threshold. Debug bit
zero selects the caller's byte-sized override; a zero override admits even an
unchanged temperature. The default is 15 degrees Celsius. The difference is
evaluated without wrapping it back into a signed 16-bit temperature. A
skipped invocation reaches no hardware and keeps the reference.

## The levels

The grant protect and the hardware frequency control are levels
(`scope::within`): each is taken down on every way out, the frequency
control's first and the grant's last. The hardware frequency control's
set-up selects the baseband's calibration mode and its take-down the idle
mode, as `phy_dis_hw_set_freq_new` and `phy_en_hw_set_freq_new` do; the
take-down writes the known mode and restores no saved one.

The current archive uses the low two bits of `FREQUENCY_PARAMETER_1_STATUS`
at `0x20100028`; the ROM helpers instead change the disable bit of
`FREQUENCY_CONTROL` at `0x2010001c`. These operations are not
interchangeable.

## The search

[`analog::rfpll::track_cap`](../../analog/rfpll/procedure.rs) is
`phy_rfpll_cap_init_cal_track`: the initial code read, the search's enable,
each candidate written, its 5 µs settle and its status, downward from the
initial code and upward from the one above it, each direction at most thirty
samples and ended by two boundary observations, which need not be
consecutive. The selected code is the mean of the accepted candidates, or
the initial code if none was accepted, and is written last with no settle
after it. Each bus call is one analog-bus transaction, each wait an
observation settle of its own. A wait that runs out ends the search with a
`PhyFault`, the analog-bus transaction and its site `WaitSite::TrackingRfpll`
in the record; the
levels are taken down and the reference stays the one before.

The memory's correction
([`analog::frequency::cap_memory`](../../analog/frequency/procedure.rs)) runs
for a non-zero delta: its 85 entries, each read and written in place, then
the channel index's restoration, with no wait. It uses the layout installed
by OER's cold initialization: 85 entries, base 32, stride 7. The adjustment
retains the full signed intermediate before splitting data and write mode
for the typed PAC; underflow can propagate into the mode byte, as in ROM.
Matching that behavior does not qualify an out-of-range correction on
physical RF.

## The reference

After a completed correction, including a zero delta with no accepted
samples, the temperature becomes the reference. This says the procedure ran,
not that lock was achieved. The vendor publishes the reference before
restoring the hardware frequency control; OER writes it after both
take-downs, so a failed correction publishes nothing.

## Coverage

Journal tests hold the vendor's order written out, with the grant's two
edges, the memory's correction and the new reference; the gate's skip with
no access; and a search that runs out, with the take-downs and the record's
site. The search's own order, its mean and its fault are held beside it in
`analog::rfpll`. They do not qualify physical RF behavior or linked
coexistence grants.
