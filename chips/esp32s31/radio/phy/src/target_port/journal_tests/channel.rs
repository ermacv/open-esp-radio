//! The channel's program on the journal over the devices' models: its
//! whole trace against the vendor's order written out, at each depth of
//! forced TX/RX its callers hold, and a fault inside its scopes with the
//! take-downs that follow, which are the vendor's own.

use oer_chips_esp32s31_hal::radio::{
    domain::PhyHardware,
    phy::{
        devices::{
            AnalogAsWritten, AnalogMaster, FrequencyReadiness, FrequencySynthesizer, HostScript,
            PbusScript, PhyDevices, WifiBaseband,
        },
        registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
    },
};
use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;
use oer_tools_test_journal::{Answers, AsWritten, JournalLog};

use crate::{
    PhyConfig, PhyState, RomShortDelay,
    analog::pbus::PhyForceTxRxDepth,
    calibration::cold::PhyColdI2cRequest,
    channel::{ChannelRequest, PhyChipChannelFailure as Failure, TX_CAP_ADDRESS, Tuned},
    record::WaitSite,
    target_port::{
        NoopPhyTargetObserver,
        channel::{Stop, bus, channel},
    },
};

type Hardware<'a, 'b, A> =
    PhyHardware<'a, JournalPlacement<'b, A, oer_tools_test_journal::Unmarked>>;

/// Channel 11 at the primary bandwidth.
const REQUEST: ChannelRequest = ChannelRequest {
    channel_or_frequency: 11,
    cbw: 0,
};

/// The three depths of forced TX/RX a caller holds: none (a selected or
/// switched channel), one (the registration's and the tracking's restore),
/// two (no caller today; the pairs touch no hardware).
const DEPTHS: [PhyForceTxRxDepth; 3] = [
    PhyForceTxRxDepth::OUTERMOST,
    PhyForceTxRxDepth::OUTERMOST.nested(),
    PhyForceTxRxDepth::OUTERMOST.nested().nested(),
];

/// The models of a channel with the bus's hosts as `hosts` says and the
/// synthesizer as `ready` says: PBUS idle, the baseband enabled, the
/// analog registers as written.
fn models(hosts: HostScript, ready: FrequencyReadiness) -> PhyDevices<AsWritten> {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(hosts, AnalogAsWritten::new(0)),
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, ready);
    devices
}

/// Every wait over at its first read.
fn ready() -> PhyDevices<AsWritten> {
    models(
        HostScript::Idle(HostIdle::AtFirstRead),
        FrequencyReadiness::After(0),
    )
}

/// `run` over the chip's blocks of `log`, TSENS acquired, from a new
/// state: its answer, and the state after it.
fn over<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl AsyncFnOnce(&super::Stepping<'_>, &mut Hardware<'_, '_, A>, &mut PhyState) -> T,
) -> (T, PhyState) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = super::Stepping(log.time());
    let mut state = PhyState::new(PhyConfig::production());
    let answer = with_hardware(log, memories, |hardware: &mut Hardware<'_, '_, A>| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        super::run(run(&timer, hardware, &mut state))
    })
    .expect("each memory holds its block's window");
    (answer, state)
}

/// The program at `depth`: its answer.
fn program<A: Answers>(log: &mut JournalLog<A>, depth: PhyForceTxRxDepth) -> Result<Tuned, Stop> {
    over(log, async |timer, hardware, state| {
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            depth,
            REQUEST,
        )
        .await
    })
    .0
}

/// `phy_chip_set_chan`'s Wi-Fi path written out, step by step (SOURCE:
/// libphy `phy_chip_set_chan`; rev0 ROM `phy_set_channel_rfpll_freq_new`,
/// `phy_set_txcap_reg`, `phy_wifi_set_tx_gain_new`): the AGC's disable,
/// the pair's force its depth selects, the BBPLL calibration's enable;
/// the temperature, the frequency, the BSS bandwidth, the RX
/// compensation, the TX capacitance, the NRX at the channel's own
/// frequency, the TX gain and its nested pair's release, the TX
/// capacitance read back into the command memory, the channel's
/// bandwidth, the RX compensation again; then, whatever the steps
/// answered, the BBPLL calibration's disable, the pair's release, the DC
/// memory's clear and the AGC's enable.
async fn vendor_order<A: Answers>(
    timer: &super::Stepping<'_>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
    depth: PhyForceTxRxDepth,
) -> Result<(), Stop> {
    use oer_chips_esp32s31_hal::radio::phy::{agc, frequency, i2c};
    let validated = REQUEST.validate(false).map_err(Stop::Failure)?;
    agc::disable(hardware);
    if let Some(force) = depth.enter() {
        crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
    }
    i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Enabled);
    let steps: Result<(), Stop> = async {
        let temperature = crate::analog::temperature::temperature(
            timer,
            hardware,
            state.record_mut(),
            WaitSite::ChannelTemperature,
        )
        .map_err(|fault| Stop::Failure(Failure::Temperature(fault)))?;
        state.apply_temperature_outcome(temperature);
        crate::analog::rfpll::set_table_frequency::<RomShortDelay, _>(
            timer,
            hardware,
            validated.frequency,
            state.record_mut(),
            WaitSite::ChannelFrequency,
        )
        .map_err(|fault| Stop::Failure(Failure::Frequency(fault)))?;
        frequency::configure_bss_cbw(hardware, 0);
        agc::configure_rx_compensation(hardware);
        let capacitance = state.tx_results().capacitance().capacitance;
        bus::<RomShortDelay, _>(
            timer,
            hardware,
            PhyColdI2cRequest::write_byte(
                TX_CAP_ADDRESS,
                crate::channel::tx_cap_value(11, capacitance),
            ),
        )
        .await?;
        frequency::configure_nrx_frequency(hardware, 2_462);
        let image = crate::channel::wifi_tx_gain_image(state.tx_results(), 11, 0);
        crate::hardware::publish_phy_tx_gain_memory(hardware, false, &image);
        if let Some(force) = depth.nested().leave() {
            crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
        }
        bus::<RomShortDelay, _>(
            timer,
            hardware,
            PhyColdI2cRequest::read_byte(TX_CAP_ADDRESS),
        )
        .await?;
        // The analog registers read as written: the byte read back is the
        // one the write put there, which the command memory takes.
        frequency::publish_tx_cap(hardware, crate::channel::tx_cap_value(11, capacitance));
        frequency::configure_channel_cbw(hardware, 0);
        agc::configure_rx_compensation(hardware);
        Ok(())
    }
    .await;
    i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Disabled);
    if let Some(force) = depth.leave() {
        crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
    }
    agc::clear_dc_memory(hardware);
    agc::enable(hardware);
    steps
}

/// The program's journal and the vendor order's over `make`'s models at
/// `depth`: none when they are the same; each answer checked by `answers`.
fn compared(
    make: impl Fn() -> PhyDevices<AsWritten>,
    depth: PhyForceTxRxDepth,
    answers: impl Fn(&Result<(), Stop>),
) -> Option<oer_tools_test_journal::Difference<oer_tools_test_journal::Unmarked>> {
    oer_tools_test_journal::compare_runs(
        make,
        |log| answers(&program(log, depth).map(|_| ())),
        |log| {
            let (answer, _) = over(log, async |timer, hardware, state| {
                vendor_order(timer, hardware, state, depth).await
            });
            answers(&answer);
        },
    )
}

#[test]
fn the_success_trace_is_the_vendor_s_at_each_depth() {
    for depth in DEPTHS {
        let difference = compared(ready, depth, |answer| assert_eq!(*answer, Ok(())));
        assert_eq!(difference, None, "{depth:?}");
    }
}

/// The models with the bus's hosts idle for the first `commands` commands
/// and busy from then on.
fn bus_stuck_from(commands: usize) -> PhyDevices<AsWritten> {
    models(
        HostScript::StuckFrom(commands),
        FrequencyReadiness::After(0),
    )
}

/// The fewest commands for which the program passes its temperature and
/// stops at the TX capacitance's write (the temperature reads and writes
/// the bus first).
fn stuck_at_the_tx_capacitance() -> PhyDevices<AsWritten> {
    let commands = (0..64)
        .find(|commands| {
            let mut log = JournalLog::new(bus_stuck_from(*commands));
            matches!(
                program(&mut log, PhyForceTxRxDepth::OUTERMOST),
                Err(Stop::Failure(Failure::I2cTimedOut { .. }))
            )
        })
        .expect("the TX capacitance's write follows the temperature's commands");
    bus_stuck_from(commands)
}

/// A fault inside the three scopes, at its first step (the temperature's
/// bus never idle), in its middle (the frequency never ready) and late
/// (the TX capacitance's bus never idle): each ends the program with the
/// three take-downs in the reverse of their set-up, the trace the
/// vendor's at every depth, and the program's answer that fault.
#[test]
fn a_fault_inside_the_scopes_takes_all_three_down_as_the_vendor_does() {
    type Case = (
        &'static str,
        fn() -> PhyDevices<AsWritten>,
        fn(&Result<(), Stop>) -> bool,
    );
    let cases: [Case; 3] = [
        (
            "temperature",
            || models(HostScript::StuckFrom(0), FrequencyReadiness::After(0)),
            |answer| matches!(answer, Err(Stop::Failure(Failure::Temperature(_)))),
        ),
        (
            "frequency",
            || {
                models(
                    HostScript::Idle(HostIdle::AtFirstRead),
                    FrequencyReadiness::Never,
                )
            },
            |answer| matches!(answer, Err(Stop::Failure(Failure::Frequency(_)))),
        ),
        ("TX capacitance", stuck_at_the_tx_capacitance, |answer| {
            matches!(answer, Err(Stop::Failure(Failure::I2cTimedOut { .. })))
        }),
    ];
    for (name, make, fault) in cases {
        for depth in DEPTHS {
            let difference = compared(make, depth, |answer| {
                assert!(fault(answer), "{name} at {depth:?}: {answer:?}");
            });
            assert_eq!(difference, None, "{name} at {depth:?}");
        }
    }
}

/// The places a run's accesses went to.
type Place = (
    oer_tools_test_journal::Region,
    usize,
    oer_tools_test_journal::Direction,
);

fn places<A: Answers>(log: &JournalLog<A>) -> std::vec::Vec<Place> {
    log.accesses()
        .iter()
        .map(|access| (access.region, access.offset, access.direction))
        .collect()
}

/// The take-downs alone at the outermost depth, on a journal of their
/// own: the BBPLL calibration's disable, the pair's release, the DC
/// memory's clear and the AGC's enable.
fn take_downs() -> std::vec::Vec<Place> {
    let mut log = JournalLog::new(ready());
    over(&mut log, async |timer, hardware, _state| {
        use oer_chips_esp32s31_hal::radio::phy::{agc, i2c};
        i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Disabled);
        crate::analog::pbus::force_txrx::<RomShortDelay, _>(
            timer,
            hardware,
            crate::analog::pbus::ForceTxRx::Release,
        );
        agc::clear_dc_memory(hardware);
        agc::enable(hardware);
    });
    let acquired = {
        let mut log = JournalLog::new(ready());
        over(&mut log, async |_timer, _hardware, _state| {});
        places(&log).len()
    };
    places(&log)[acquired..].to_vec()
}

/// The fault's trace ends with the take-downs, as the comparison with the
/// vendor's order says, and the program stopped its steps at the fault.
#[test]
fn a_fault_ends_in_the_take_downs_and_nothing_after_its_step() {
    let mut log = JournalLog::new(models(
        HostScript::Idle(HostIdle::AtFirstRead),
        FrequencyReadiness::Never,
    ));
    let answer = program(&mut log, PhyForceTxRxDepth::OUTERMOST);
    assert!(
        matches!(answer, Err(Stop::Failure(Failure::Frequency(_)))),
        "{answer:?}"
    );
    let trace = places(&log);
    let tail = take_downs();
    assert!(
        trace.len() >= tail.len() && trace[trace.len() - tail.len()..] == *tail,
        "{:?}\n{:?}",
        &trace[trace.len().saturating_sub(tail.len() + 2)..],
        tail
    );
    // Its unready samples are reads: it writes fewer words than a run that
    // tunes.
    let writes = |places: &[Place]| {
        places
            .iter()
            .filter(|(_, _, direction)| *direction == oer_tools_test_journal::Direction::Write)
            .count()
    };
    let mut success = JournalLog::new(ready());
    assert!(program(&mut success, PhyForceTxRxDepth::OUTERMOST).is_ok());
    assert!(writes(&trace) < writes(&places(&success)));
}

/// A request the profile refuses writes nothing.
#[test]
fn a_refused_request_writes_nothing() {
    let mut log = JournalLog::new(ready());
    let answer = over(&mut log, async |timer, hardware, state| {
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            PhyForceTxRxDepth::OUTERMOST,
            ChannelRequest {
                channel_or_frequency: 14,
                cbw: 0,
            },
        )
        .await
    })
    .0;
    assert_eq!(answer, Err(Stop::Failure(Failure::UnsupportedChannel(14))));
    let acquired = {
        let mut log = JournalLog::new(ready());
        over(&mut log, async |_timer, _hardware, _state| {});
        places(&log).len()
    };
    assert_eq!(places(&log).len(), acquired);
}

/// The program writes what it tuned and the temperature it read into the
/// state, and answers what it tuned; a fault after the temperature keeps
/// the temperature written and the channel not.
#[test]
fn the_program_writes_the_tuned_channel_and_its_temperature() {
    let mut log = JournalLog::new(ready());
    let (answer, state) = over(&mut log, async |timer, hardware, state| {
        state.apply_tuned(Tuned { channel: 3, cbw: 1 });
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            PhyForceTxRxDepth::OUTERMOST,
            REQUEST,
        )
        .await
    });
    assert_eq!(
        answer,
        Ok(Tuned {
            channel: 11,
            cbw: 0
        })
    );
    assert_eq!(
        (
            state.current_wifi_channel(),
            state.current_wifi_channel_bandwidth()
        ),
        (11, 0)
    );
    let read = state.temperature_observation().value;

    let mut log = JournalLog::new(models(
        HostScript::Idle(HostIdle::AtFirstRead),
        FrequencyReadiness::Never,
    ));
    let (answer, state) = over(&mut log, async |timer, hardware, state| {
        state.apply_tuned(Tuned { channel: 3, cbw: 1 });
        state.apply_temperature_outcome(crate::analog::temperature::PhyTemperatureOutcome {
            temperature: read.wrapping_add(7),
            sensor_index: 2,
            next_dac: 15,
            found_dac: 15,
        });
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            PhyForceTxRxDepth::OUTERMOST,
            REQUEST,
        )
        .await
    });
    assert!(answer.is_err());
    assert_eq!(state.temperature_observation().value, read);
    assert_eq!(state.current_wifi_channel(), 3);
}

/// A timer over [`super::Stepping`] that keeps the longest stretch of the
/// run's time between two of its waits: from its making to the first, from
/// the end of each to the start of the next, from the last to its read.
struct Stretches<'t> {
    stepping: super::Stepping<'t>,
    since: core::cell::Cell<u64>,
    longest: core::cell::Cell<u64>,
    waits: core::cell::Cell<u32>,
}

impl<'t> Stretches<'t> {
    fn new(stepping: super::Stepping<'t>) -> Self {
        let since = oer_portable_clock::Clock::now(&stepping).as_micros();
        Self {
            stepping,
            since: core::cell::Cell::new(since),
            longest: core::cell::Cell::new(0),
            waits: core::cell::Cell::new(0),
        }
    }

    fn close(&self) {
        let now = oer_portable_clock::Clock::now(&self.stepping).as_micros();
        let stretch = now.saturating_sub(self.since.get());
        self.longest.set(self.longest.get().max(stretch));
    }

    /// The longest stretch, the last one closed now, and the waits.
    fn longest(&self) -> (u64, u32) {
        self.close();
        (self.longest.get(), self.waits.get())
    }
}

impl oer_portable_clock::Clock for Stretches<'_> {
    fn now(&self) -> oer_portable_time::Instant {
        oer_portable_clock::Clock::now(&self.stepping)
    }
}

impl oer_portable_clock::Timer for Stretches<'_> {
    fn wait_until(&self, at: oer_portable_time::Instant) -> impl Future<Output = ()> {
        self.close();
        self.waits.set(self.waits.get().saturating_add(1));
        let waited = oer_portable_clock::Timer::wait_until(&self.stepping, at);
        self.since.set(at.as_micros().max(self.since.get()));
        waited
    }
}

impl oer_portable_settle::SettleCounter for Stretches<'_> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.stepping.cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.stepping.sample()
    }
}

impl oer_portable_cooperate::CooperativeTimer for Stretches<'_> {
    fn should_yield(&self) -> bool {
        false
    }
}

impl crate::executor::wait::WaitTally for Stretches<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// The program at the outermost depth over `make`'s models: its longest
/// stretch between two timer waits, in the run's microseconds, and the
/// count of its timer waits.
fn stretch(make: impl Fn() -> PhyDevices<AsWritten>) -> (u64, u32) {
    let mut log = JournalLog::new(make());
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    with_hardware(log, memories, |hardware: &mut Hardware<'_, '_, _>| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        let timer = Stretches::new(super::Stepping(log.time()));
        let answer = super::run(channel::<RomShortDelay, _, _, _>(
            &timer,
            hardware,
            &mut NoopPhyTargetObserver,
            &mut state,
            PhyForceTxRxDepth::OUTERMOST,
            REQUEST,
        ));
        assert!(answer.is_ok(), "{answer:?}");
        timer.longest()
    })
    .expect("each memory holds its block's window")
}

/// The longest stretch's bound is its exact sum, and a run whose
/// frequency is ready at its last sample (its longest wait that still
/// tunes) has its longest stretch within it, past the frequency's own
/// bound: the opening stretch is the longest.
#[test]
fn the_longest_stretch_between_two_waits_is_the_opening_within_its_bound() {
    use super::super::channel::LONGEST_STRETCH;
    assert_eq!(LONGEST_STRETCH.as_micros(), 2 + 200 + (1 + 10 + 9_999));
    let at_once = stretch(ready);
    let last_sample = stretch(|| {
        models(
            HostScript::Idle(HostIdle::AtFirstRead),
            FrequencyReadiness::After(crate::analog::rfpll::FREQUENCY_READY_SAMPLES - 1),
        )
    });
    // Each settle past its limit by its last sample, a microsecond on this
    // counter (as the frequency's own bound test allows): the ready
    // samples' settles, the switch's two, the force's two and the
    // temperature's ten observation settles.
    let settles = u64::from(crate::analog::rfpll::FREQUENCY_READY_SAMPLES) + 2 + 2 + 10;
    assert!(
        last_sample.0 <= LONGEST_STRETCH.as_micros() + settles,
        "{last_sample:?}"
    );
    assert!(
        last_sample.0 >= crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros(),
        "{last_sample:?}"
    );
    assert!(at_once.0 < last_sample.0, "{at_once:?} {last_sample:?}");
    // The TX capacitance's two transactions wait on the timer, one
    // completion edge each when the bus is idle at once.
    assert_eq!(at_once.1, 2);
}
