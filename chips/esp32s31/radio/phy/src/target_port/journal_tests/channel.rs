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
    channel::{ChannelRequest, PhyChipChannelFailure as Failure, TX_CAP_ADDRESS},
    record::WaitSite,
    target_port::{NoopPhyTargetObserver, channel::channel},
};

type Hardware<'a, 'b, A> =
    PhyHardware<'a, JournalPlacement<'b, A, oer_tools_test_journal::Unmarked>>;

/// Channel 11 at the primary bandwidth.
const REQUEST: ChannelRequest = ChannelRequest {
    frequency: crate::analog::rfpll::table_frequency!(11),
    width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
};

/// Channel 3 at the bandwidth image 1: a state tuned before the program.
const CHANNEL_3: ChannelRequest = ChannelRequest {
    frequency: crate::analog::rfpll::table_frequency!(3),
    width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz40SecondaryAbove,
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
    over_on(PhyConfig::production(), log, run)
}

/// As [`over`], the state registered with `config`.
fn over_on<A: Answers, T>(
    config: PhyConfig,
    log: &mut JournalLog<A>,
    run: impl AsyncFnOnce(&super::Stepping<'_>, &mut Hardware<'_, '_, A>, &mut PhyState) -> T,
) -> (T, PhyState) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = super::Stepping(log.time());
    let mut state = PhyState::new(config);
    let answer = with_hardware(log, memories, |hardware: &mut Hardware<'_, '_, A>| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        super::run(run(&timer, hardware, &mut state))
    })
    .expect("each memory holds its block's window");
    (answer, state)
}

/// The program at `depth`: its answer.
fn program<A: Answers>(log: &mut JournalLog<A>, depth: PhyForceTxRxDepth) -> Result<(), Failure> {
    program_of(log, depth, REQUEST)
}

/// The program at `depth` for `request`: its answer.
fn program_of<A: Answers>(
    log: &mut JournalLog<A>,
    depth: PhyForceTxRxDepth,
    request: ChannelRequest,
) -> Result<(), Failure> {
    over(log, async |timer, hardware, state| {
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            depth,
            request,
        )
    })
    .0
}

/// One of the TX capacitance's two transactions, `byte` written when it
/// is some, read when none.
fn tx_cap<A: Answers>(
    timer: &super::Stepping<'_>,
    hardware: &mut Hardware<'_, '_, A>,
    state: &mut PhyState,
    byte: Option<u8>,
) -> Result<(), Failure> {
    const TX_CAP: crate::analog::i2c::Byte = routed_byte!(TX_CAP_ADDRESS);
    match byte {
        Some(value) => crate::analog::i2c::write_byte(
            timer,
            hardware,
            TX_CAP,
            value,
            state.record_mut(),
            WaitSite::ChannelTxCap,
        )
        .map_err(Failure::TxCap),
        None => crate::analog::i2c::read_byte(
            timer,
            hardware,
            TX_CAP,
            state.record_mut(),
            WaitSite::ChannelTxCap,
        )
        .map(|_| ())
        .map_err(Failure::TxCap),
    }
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
    request: ChannelRequest,
    mic: crate::Channel14Mic,
) -> Result<(), Failure> {
    use oer_chips_esp32s31_hal::radio::phy::{agc, baseband, frequency, i2c};
    agc::disable(hardware);
    if let Some(force) = depth.enter() {
        crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
    }
    i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Enabled);
    let steps: Result<(), Failure> = async {
        let temperature = crate::analog::temperature::temperature(
            timer,
            hardware,
            state.record_mut(),
            WaitSite::ChannelTemperature,
        )
        .map_err(Failure::Temperature)?;
        state.apply_temperature_outcome(temperature);
        crate::analog::rfpll::set_table_frequency::<RomShortDelay, _>(
            timer,
            hardware,
            request.frequency,
            state.record_mut(),
            WaitSite::ChannelFrequency,
        )
        .map_err(Failure::Frequency)?;
        frequency::configure_bss_cbw(hardware, request.width);
        agc::configure_rx_compensation(hardware);
        let capacitance = crate::channel::tx_cap_value(
            request.frequency,
            state.tx_results().capacitance().capacitance,
        );
        tx_cap(timer, hardware, state, Some(capacitance))?;
        // Every request here is on the channel grid: its MHz is its channel's.
        frequency::configure_nrx_frequency(hardware, u32::from(request.frequency.mhz()));
        let image = crate::channel::wifi_tx_gain_image(state.tx_results(), request.frequency, 0);
        crate::hardware::publish_phy_tx_gain_memory(hardware, false, &image);
        if let Some(force) = depth.nested().leave() {
            crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
        }
        tx_cap(timer, hardware, state, None)?;
        // The analog registers read as written: the byte read back is the
        // one the write put there, which the command memory takes.
        frequency::publish_tx_cap(hardware, capacitance);
        frequency::configure_channel_cbw(hardware, request.width);
        // Channel 14's branch, with its option on (`phy_chan14_mic_cfg_new`):
        // the field, 1 on channel 14 and 3 elsewhere, then
        // `phy_set_most_tpw`'s publication of the same image.
        if mic == crate::Channel14Mic::On {
            baseband::configure_channel_14_field(
                hardware,
                if request.frequency.mhz() == 2_484 {
                    baseband::PhyChannel14Field::Channel14
                } else {
                    baseband::PhyChannel14Field::OtherChannel
                },
            );
            crate::hardware::publish_phy_tx_gain_memory(hardware, false, &image);
            if let Some(force) = depth.nested().leave() {
                crate::analog::pbus::force_txrx::<RomShortDelay, _>(timer, hardware, force);
            }
        }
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
    answers: impl Fn(&Result<(), Failure>),
) -> Option<oer_tools_test_journal::Difference<oer_tools_test_journal::Unmarked>> {
    oer_tools_test_journal::compare_runs(
        make,
        |log| answers(&program(log, depth)),
        |log| {
            let (answer, _) = over(log, async |timer, hardware, state| {
                vendor_order(
                    timer,
                    hardware,
                    state,
                    depth,
                    REQUEST,
                    crate::Channel14Mic::Off,
                )
                .await
            });
            answers(&answer);
        },
    )
}

/// Each width at a channel it is defined on: the program's trace is the
/// vendor order's, its width's fields written where the vendor writes
/// them.
#[test]
fn each_width_s_trace_is_the_vendor_s() {
    use crate::{PhyChannelWidth, analog::rfpll::table_frequency};
    for request in [
        REQUEST,
        // Primary 6, the secondary above: the centre 2 447 MHz.
        ChannelRequest {
            frequency: table_frequency!(2_447),
            width: PhyChannelWidth::Mhz40SecondaryAbove,
        },
        // Primary 11, the secondary below: the centre 2 452 MHz.
        ChannelRequest {
            frequency: table_frequency!(2_452),
            width: PhyChannelWidth::Mhz40SecondaryBelow,
        },
    ] {
        let depth = PhyForceTxRxDepth::OUTERMOST;
        let difference = oer_tools_test_journal::compare_runs(
            ready,
            |log| assert_eq!(program_of(log, depth, request), Ok(())),
            |log| {
                let (answer, _) = over(log, async |timer, hardware, state| {
                    vendor_order(
                        timer,
                        hardware,
                        state,
                        depth,
                        request,
                        crate::Channel14Mic::Off,
                    )
                    .await
                });
                assert_eq!(answer, Ok(()));
            },
        );
        assert_eq!(difference, None, "{request:?}");
    }
}

/// With channel 14's option on, the branch's trace is the vendor's on a
/// switch to 14, a switch from 14 and a switch between two other channels;
/// the tuned channel's power cap is channel 14's on 14 alone.
#[test]
fn channel_14_s_branch_is_the_vendor_s_to_14_from_14_and_between_others() {
    use crate::{
        Channel14Mic::On, PhyChannelPowerCap, PhyChannelWidth, analog::rfpll::table_frequency,
    };
    let at = |frequency| ChannelRequest {
        frequency,
        width: PhyChannelWidth::Mhz20,
    };
    let (six, eleven, fourteen) = (
        at(table_frequency!(6)),
        at(table_frequency!(11)),
        at(table_frequency!(14)),
    );
    let on = PhyConfig::production().with_channel_14_mic(On);
    for (before, request, cap) in [
        (six, fourteen, PhyChannelPowerCap::Channel14Mic),
        (fourteen, six, PhyChannelPowerCap::None),
        (eleven, six, PhyChannelPowerCap::None),
    ] {
        let depth = PhyForceTxRxDepth::OUTERMOST;
        let difference = oer_tools_test_journal::compare_runs(
            ready,
            |log| {
                let (answer, state) = over_on(on, log, async |timer, hardware, state| {
                    state.apply_tuned(before);
                    channel::<RomShortDelay, _, _, _>(
                        timer,
                        hardware,
                        &mut NoopPhyTargetObserver,
                        state,
                        depth,
                        request,
                    )
                });
                assert_eq!(answer, Ok(()));
                assert_eq!(state.channel_power_cap(), cap, "{request:?}");
            },
            |log| {
                let (answer, _) = over_on(on, log, async |timer, hardware, state| {
                    state.apply_tuned(before);
                    vendor_order(timer, hardware, state, depth, request, On).await
                });
                assert_eq!(answer, Ok(()));
            },
        );
        assert_eq!(difference, None, "{before:?} -> {request:?}");
    }
}

/// Channel 14, then 6, with the option on: on 6 the maximum is the
/// application's again, nothing kept from 14 (the departure from the
/// vendor, whose maximum stays channel 14's).
#[test]
fn channel_14_then_6_leaves_the_application_s_maximum_on_6() {
    use crate::{
        Channel14Mic::On, PhyChannelPowerCap, PhyChannelWidth, PhyTxTargetPowerProfile,
        analog::rfpll::table_frequency,
    };
    let mut log = JournalLog::new(ready());
    let profile = PhyTxTargetPowerProfile::PRODUCTION;
    let (caps, _) = over_on(
        PhyConfig::production().with_channel_14_mic(On),
        &mut log,
        async |timer, hardware, state| {
            let mut caps = std::vec::Vec::new();
            for frequency in [table_frequency!(14), table_frequency!(6)] {
                let request = ChannelRequest {
                    frequency,
                    width: PhyChannelWidth::Mhz20,
                };
                let answer = channel::<RomShortDelay, _, _, _>(
                    timer,
                    hardware,
                    &mut NoopPhyTargetObserver,
                    state,
                    PhyForceTxRxDepth::OUTERMOST,
                    request,
                );
                assert_eq!(answer, Ok(()));
                caps.push(state.channel_power_cap());
            }
            caps
        },
    );
    assert_eq!(
        caps,
        [PhyChannelPowerCap::Channel14Mic, PhyChannelPowerCap::None]
    );
    // Rate 0's target, 0x50 quarter dBm in the production profile: on 14
    // under the cap 0x30, on 6 the application's own.
    assert_eq!(profile.pair(0, caps[0]).primary, 0x30 >> 2);
    assert_eq!(profile.pair(0, caps[1]).primary, 0x50 >> 2);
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
    bus_stuck_from(tx_capacitance_write_command())
}

/// The bus's command that is the TX capacitance's write: the fewest
/// commands idle for which the program passes its temperature and stops
/// at it (the temperature reads and writes the bus first).
fn tx_capacitance_write_command() -> usize {
    (0..64)
        .find(|commands| {
            let mut log = JournalLog::new(bus_stuck_from(*commands));
            matches!(
                program(&mut log, PhyForceTxRxDepth::OUTERMOST),
                Err(Failure::TxCap(_))
            )
        })
        .expect("the TX capacitance's write follows the temperature's commands")
}

/// The models whose bus completes the TX capacitance's write and is busy
/// from its read on: the command after the write's.
fn stuck_at_the_tx_capacitance_read() -> PhyDevices<AsWritten> {
    bus_stuck_from(tx_capacitance_write_command() + 1)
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
        fn(&Result<(), Failure>) -> bool,
    );
    let cases: [Case; 3] = [
        (
            "temperature",
            || models(HostScript::StuckFrom(0), FrequencyReadiness::After(0)),
            |answer| matches!(answer, Err(Failure::Temperature(_))),
        ),
        (
            "frequency",
            || {
                models(
                    HostScript::Idle(HostIdle::AtFirstRead),
                    FrequencyReadiness::Never,
                )
            },
            |answer| matches!(answer, Err(Failure::Frequency(_))),
        ),
        ("TX capacitance", stuck_at_the_tx_capacitance, |answer| {
            matches!(answer, Err(Failure::TxCap(_)))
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
    assert!(matches!(answer, Err(Failure::Frequency(_))), "{answer:?}");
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

/// With channel 14's option off, channel 14 runs the channel's whole
/// program as any channel, the vendor's trace without the branch, and puts
/// no cap on the power.
#[test]
fn channel_14_runs_the_program_and_tunes() {
    let fourteen = ChannelRequest {
        frequency: crate::analog::rfpll::table_frequency!(14),
        width: oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
    };
    let depth = PhyForceTxRxDepth::OUTERMOST;
    let difference = oer_tools_test_journal::compare_runs(
        ready,
        |log| {
            let (answer, state) = over(log, async |timer, hardware, state| {
                channel::<RomShortDelay, _, _, _>(
                    timer,
                    hardware,
                    &mut NoopPhyTargetObserver,
                    state,
                    depth,
                    fourteen,
                )
            });
            assert_eq!(answer, Ok(()));
            assert_eq!(state.current_wifi_request(), fourteen);
            assert_eq!(state.channel_power_cap(), crate::PhyChannelPowerCap::None);
        },
        |log| {
            let (answer, _) = over(log, async |timer, hardware, state| {
                vendor_order(
                    timer,
                    hardware,
                    state,
                    depth,
                    fourteen,
                    crate::Channel14Mic::Off,
                )
                .await
            });
            assert_eq!(answer, Ok(()));
        },
    );
    assert_eq!(difference, None);
}

/// The program writes what it tuned and the temperature it read into the
/// state, and answers what it tuned; a fault after the temperature keeps
/// the temperature written and the channel not.
#[test]
fn the_program_writes_the_tuned_channel_and_its_temperature() {
    let mut log = JournalLog::new(ready());
    let (answer, state) = over(&mut log, async |timer, hardware, state| {
        state.apply_tuned(CHANNEL_3);
        channel::<RomShortDelay, _, _, _>(
            timer,
            hardware,
            &mut NoopPhyTargetObserver,
            state,
            PhyForceTxRxDepth::OUTERMOST,
            REQUEST,
        )
    });
    assert_eq!(answer, Ok(()));
    assert_eq!(state.current_wifi_request(), REQUEST);
    let read = state.temperature_observation().value;

    let mut log = JournalLog::new(models(
        HostScript::Idle(HostIdle::AtFirstRead),
        FrequencyReadiness::Never,
    ));
    let (answer, state) = over(&mut log, async |timer, hardware, state| {
        state.apply_tuned(CHANNEL_3);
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
    });
    assert!(answer.is_err());
    assert_eq!(state.temperature_observation().value, read);
    assert_eq!(state.current_wifi_request(), CHANNEL_3);
}

/// The program at the outermost depth over `make`'s models, on a counter
/// of the run's time: the microseconds from its start to its end, the
/// whole channel, which waits on no timer (its counter is no timer).
fn stretch(make: impl Fn() -> PhyDevices<AsWritten>) -> u64 {
    let mut log = JournalLog::new(make());
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let mut state = PhyState::new(PhyConfig::production());
    with_hardware(log, memories, |hardware: &mut Hardware<'_, '_, _>| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        let counter = super::Stepping(log.time());
        let started = oer_portable_clock::Clock::now(&counter).as_micros();
        let answer = channel::<RomShortDelay, _, _, _>(
            &counter,
            hardware,
            &mut NoopPhyTargetObserver,
            &mut state,
            PhyForceTxRxDepth::OUTERMOST,
            REQUEST,
        );
        assert!(answer.is_ok(), "{answer:?}");
        oer_portable_clock::Clock::now(&counter)
            .as_micros()
            .saturating_sub(started)
    })
    .expect("each memory holds its block's window")
}

/// The longest stretch's bound is its exact sum, and a run whose
/// frequency is ready at its last sample (its longest wait that still
/// tunes) is the whole channel within it, past the frequency's own
/// bound.
#[test]
fn the_whole_channel_is_its_one_stretch_within_its_bound() {
    use super::super::channel::LONGEST_STRETCH;
    // Three force or release pairs of 2 µs, the temperature's 200, the
    // frequency's 1 + 10 + 9 999, the TX capacitance's write and read of
    // two 20-µs observation settles each.
    assert_eq!(
        LONGEST_STRETCH.as_micros(),
        3 * 2 + 200 + (1 + 10 + 9_999) + 2 * 2 * 20
    );
    let at_once = stretch(ready);
    let last_sample = stretch(|| {
        models(
            HostScript::Idle(HostIdle::AtFirstRead),
            FrequencyReadiness::After(crate::analog::rfpll::FREQUENCY_READY_SAMPLES - 1),
        )
    });
    // Each settle past its limit by its last sample, a microsecond on this
    // counter (as the frequency's own bound test allows): the ready
    // samples' settles, the switch's two, the three pairs' six, the
    // temperature's ten and the TX capacitance's four observation settles.
    let settles = u64::from(crate::analog::rfpll::FREQUENCY_READY_SAMPLES) + 2 + 6 + 10 + 4;
    assert!(
        last_sample <= LONGEST_STRETCH.as_micros() + settles,
        "{last_sample}"
    );
    assert!(
        last_sample >= crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros(),
        "{last_sample}"
    );
    assert!(at_once < last_sample, "{at_once} {last_sample}");
}

/// Each fault's site in the record is the channel's own: the temperature's,
/// the frequency's, the TX capacitance's.
#[test]
fn each_fault_is_recorded_at_the_channel_s_site() {
    type Models = fn() -> PhyDevices<AsWritten>;
    let sites: [(Models, WaitSite); 4] = [
        (
            || models(HostScript::StuckFrom(0), FrequencyReadiness::After(0)),
            WaitSite::ChannelTemperature,
        ),
        (
            || {
                models(
                    HostScript::Idle(HostIdle::AtFirstRead),
                    FrequencyReadiness::Never,
                )
            },
            WaitSite::ChannelFrequency,
        ),
        (stuck_at_the_tx_capacitance, WaitSite::ChannelTxCap),
        (stuck_at_the_tx_capacitance_read, WaitSite::ChannelTxCap),
    ];
    for (make, site) in sites {
        let mut log = JournalLog::new(make());
        let (answer, state) = over(&mut log, async |timer, hardware, state| {
            channel::<RomShortDelay, _, _, _>(
                timer,
                hardware,
                &mut NoopPhyTargetObserver,
                state,
                PhyForceTxRxDepth::OUTERMOST,
                REQUEST,
            )
        });
        assert!(answer.is_err(), "{site:?}");
        assert_eq!(state.record().last().map(|last| last.site), Some(site));
    }
}

/// The analog registers as written, but the TX capacitance's byte, which
/// reads back as `answer` (made up for a test: what the hardware holds
/// there after the write is the stand's).
struct TxCapReadsBack {
    written: AnalogAsWritten,
    answer: u8,
}

impl oer_chips_esp32s31_hal::radio::phy::devices::AnalogSpace for TxCapReadsBack {
    fn written(&self, address: crate::analog::i2c::Address, byte: u8, now: u32) {
        self.written.written(address, byte, now);
    }

    fn answer(&self, address: crate::analog::i2c::Address, now: u32) -> u8 {
        if address == TX_CAP_ADDRESS {
            self.answer
        } else {
            self.written.answer(address, now)
        }
    }
}

/// The command memory takes the byte the read finds, not the one written:
/// two runs whose TX capacitance reads back differently make different
/// journals.
#[test]
fn the_command_memory_takes_the_byte_read_back() {
    let run = |answer| {
        let mut devices = PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AtFirstRead),
                TxCapReadsBack {
                    written: AnalogAsWritten::new(0),
                    answer,
                },
            ),
            AsWritten,
        );
        devices.fe.frequency =
            FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
        let mut log = JournalLog::new(devices);
        let (answer, _) = over(&mut log, async |timer, hardware, state| {
            channel::<RomShortDelay, _, _, _>(
                timer,
                hardware,
                &mut NoopPhyTargetObserver,
                state,
                PhyForceTxRxDepth::OUTERMOST,
                REQUEST,
            )
        });
        assert!(answer.is_ok());
        places_and_values(&log)
    };
    assert_ne!(run(0x11), run(0x22));
}

/// The places and the values of a run's writes.
fn places_and_values<A: Answers>(log: &JournalLog<A>) -> std::vec::Vec<(Place, u32)> {
    log.accesses()
        .iter()
        .filter(|access| access.direction == oer_tools_test_journal::Direction::Write)
        .map(|access| {
            (
                (access.region, access.offset, access.direction),
                access.value,
            )
        })
        .collect()
}

/// A bus that completes the TX capacitance's write and hangs on its read:
/// the program stops at the read (after the gain's publication, which
/// lies between the two), with the bus's fault at the TX capacitance's
/// site and byte.
#[test]
fn a_bus_hung_on_the_tx_capacitance_read_stops_the_channel_at_it() {
    let writes = |make: fn() -> PhyDevices<AsWritten>| {
        let mut log = JournalLog::new(make());
        let (answer, state) = over(&mut log, async |timer, hardware, state| {
            channel::<RomShortDelay, _, _, _>(
                timer,
                hardware,
                &mut NoopPhyTargetObserver,
                state,
                PhyForceTxRxDepth::OUTERMOST,
                REQUEST,
            )
        });
        let count = places_and_values(&log).len();
        (answer, state.record().last(), count)
    };
    let (at_write, _, write_count) = writes(stuck_at_the_tx_capacitance);
    let (at_read, last, read_count) = writes(stuck_at_the_tx_capacitance_read);
    assert_eq!(
        at_write,
        Err(Failure::TxCap(crate::fault::PhyFault::AnalogBus))
    );
    assert_eq!(
        at_read,
        Err(Failure::TxCap(crate::fault::PhyFault::AnalogBus))
    );
    let last = last.expect("the read's wait is recorded");
    assert_eq!(last.site, WaitSite::ChannelTxCap);
    assert_eq!(
        last.transaction,
        crate::record::Transaction::AnalogBus(TX_CAP_ADDRESS)
    );
    // The write completed: the gain's 32 entries and the nested pair were
    // written before the read hung.
    assert!(read_count > write_count, "{read_count} {write_count}");
}

/// What a channel switch did to the MAC and the channel, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Stop,
    State,
    Channel,
    Restart,
}

/// A MAC that is busy for `busy` reads of its state and then idle,
/// writing what it is asked into `steps`.
struct Mac {
    busy: u32,
    steps: std::vec::Vec<Step>,
}

impl crate::target_port::MacChannelSwitch for Mac {
    fn request_mac_stop(&mut self) {
        self.steps.push(Step::Stop);
    }

    fn mac_active_state(&mut self) -> u8 {
        self.steps.push(Step::State);
        match self.busy.checked_sub(1) {
            Some(left) => {
                self.busy = left;
                1
            }
            None => 0,
        }
    }

    fn restart_mac(&mut self) -> u8 {
        self.steps.push(Step::Restart);
        0
    }
}

/// A switch over `mac` whose channel answers `channel`.
fn switch(
    mac: &mut Mac,
    channel: Result<(), crate::target_executor::PhyTargetPortError>,
) -> Result<(), crate::target_executor::PhyTargetPortError> {
    let counter = oer_portable_time_virtual::VirtualCounter::new(0, 1);
    let timer = super::Stepping(&counter);
    super::run(crate::target_port::with_mac_stopped::<RomShortDelay, _, _>(
        &timer,
        mac,
        async |mac: &mut Mac| {
            mac.steps.push(Step::Channel);
            channel
        },
    ))
}

#[test]
fn a_channel_switch_restarts_the_mac_once_after_the_channel_s_writes() {
    let mut mac = Mac {
        busy: 2,
        steps: std::vec::Vec::new(),
    };
    assert_eq!(switch(&mut mac, Ok(())), Ok(()));
    assert_eq!(
        mac.steps,
        [
            Step::Stop,
            Step::State,
            Step::State,
            Step::State,
            Step::Channel,
            Step::Restart,
        ]
    );
}

#[test]
fn a_failed_channel_or_a_mac_never_idle_restarts_nothing() {
    let mut mac = Mac {
        busy: 0,
        steps: std::vec::Vec::new(),
    };
    assert_eq!(
        switch(
            &mut mac,
            Err(crate::target_executor::PhyTargetPortError::UnexpectedBinding)
        ),
        Err(crate::target_executor::PhyTargetPortError::UnexpectedBinding)
    );
    assert_eq!(mac.steps, [Step::Stop, Step::State, Step::Channel]);
    let mut never = Mac {
        busy: u32::MAX,
        steps: std::vec::Vec::new(),
    };
    assert_eq!(
        switch(&mut never, Ok(())),
        Err(crate::target_executor::PhyTargetPortError::HardwareEdgeTimedOut)
    );
    assert!(!never.steps.contains(&Step::Channel));
    assert!(!never.steps.contains(&Step::Restart));
}
