//! The RF-init prefix's analog procedures on the journal of register
//! accesses: the commands each publishes, the poll each runs and its
//! record, the fault at each command, and each bound, read from the
//! journal, the record and the timer.

use core::cell::{Cell, RefCell};
use std::vec::Vec;

use oer_chips_esp32s31_hal::radio::phy::{
    i2c::{PhyAdcRate, PhyI2cConfigurationOperation, RoutedCommand},
    registers::journal::{
        AnalogCommand, CountedHostAnswers, HostAnswers, HostEnd, HostIdle, RadioMemories,
        with_hardware,
    },
};
use oer_portable_time::Instant;
use oer_tools_test_journal::{Access, Answers, JournalLog};

use super::{
    Address, CHARGE_PUMP_BOUND, FilterDcapParameters, OPEN_I2C_POWER_BOUND,
    PHY_I2C_SDM_STABLE_VALUE, PhyRfInitParameterSnapshot, PhyRfInitPrefixRead,
    RC_CALIBRATION_BOUND, SdmStability, adc_rate, analog_i2c, configuration_bound, filter_dcap,
    i2c_configuration, i2c_init1, open_i2c_power, open_i2c_xpd, prefix_read, rc_calibration,
    rfpll_charge_pump,
};
use crate::{
    RomShortDelay,
    analog::rfpll::journal_tests::{ATTEMPTS, COMMAND_LONGEST, LOCK_SETTLE_LONGEST, SAMPLE_PAST},
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// A timer whose time moves a microsecond at each sample of its settle
/// counter, and whose waits end at once at their deadline, each kept.
#[derive(Default)]
struct Ticking {
    micros: Cell<u64>,
    delays: RefCell<Vec<u64>>,
}

impl oer_portable_clock::Clock for Ticking {
    fn now(&self) -> Instant {
        Instant::from_micros(self.micros.get())
    }
}

impl oer_portable_clock::Timer for Ticking {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        let now = self.micros.get();
        self.delays
            .borrow_mut()
            .push(at.as_micros().saturating_sub(now));
        self.micros.set(now.max(at.as_micros()));
        core::future::ready(())
    }
}

impl oer_portable_settle::SettleCounter for Ticking {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        crate::executor::test_clock::sample_at(Instant::from_micros(micros))
    }
}

impl crate::executor::wait::WaitTally for Ticking {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// Poll `future` to its end: every wait of [`Ticking`] is ready at once.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("every wait of the ticking timer is ready"),
    }
}

/// What a run ended in: its result, its record, the timer's microseconds
/// and delays, and its accesses.
struct Run<T> {
    result: Result<T, PhyFault>,
    record: PhyRecord,
    micros: u64,
    delays: Vec<u64>,
    accesses: Vec<Access>,
}

impl<T> Run<T> {
    fn commands(&self) -> Vec<AnalogCommand> {
        AnalogCommand::of(&self.accesses)
    }

    fn last_wait(&self) -> Option<(WaitSite, Transaction)> {
        self.record.last().map(|last| (last.site, last.transaction))
    }

    /// The run ended at the bus, with `commands` published, the last busy,
    /// and the record names `site`.
    fn ends_at_the_bus(&self, commands: usize, site: WaitSite) {
        assert!(matches!(self.result, Err(PhyFault::AnalogBus)));
        assert_eq!(
            HostEnd::of(&self.accesses),
            HostEnd {
                commands,
                busy_at_last_read: Some(true)
            }
        );
        assert!(
            matches!(self.last_wait(), Some((last, Transaction::AnalogBus(_))) if last == site),
            "{:?}",
            self.record
        );
    }
}

/// `procedure` over the chip's blocks on a journal of `answers`.
fn on<A: Answers, T>(
    answers: A,
    procedure: impl FnOnce(
        &Ticking,
        &mut oer_chips_esp32s31_hal::radio::domain::PhyHardware<
            '_,
            oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<
                '_,
                A,
                oer_tools_test_journal::Unmarked,
            >,
        >,
        &mut PhyRecord,
    ) -> Result<T, PhyFault>,
) -> Run<T> {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let timer = Ticking::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        procedure(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    Run {
        result,
        record,
        micros: timer.micros.get(),
        delays: timer.delays.take(),
        accesses: log.accesses(),
    }
}

/// The byte every analog read finds.
const ANSWERED: u8 = 0b1010_0101;

fn answered(idle: HostIdle) -> CountedHostAnswers<impl Fn(Address, u32) -> Option<u8> + Copy> {
    CountedHostAnswers::new(idle, |_, _| Some(ANSWERED))
}

fn stuck(command: usize) -> HostAnswers<impl Fn(Address) -> Option<u8> + Copy> {
    HostAnswers::stuck_from(command, |_| Some(ANSWERED))
}

/// The new run spun within `bound`: each settle and each wait may end a
/// sample past its limit.
fn within(micros: u64, bound: u64, waits: u64) {
    assert!(
        micros <= bound + waits * SAMPLE_PAST,
        "{micros} µs against {bound} µs and {waits} waits"
    );
}

// ---------------------------------------------------------------------------
// The configuration operations.

const SITE: WaitSite = WaitSite::ColdI2cConfiguration;
const FILTER: FilterDcapParameters = FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87);
const SNAPSHOT: PhyRfInitParameterSnapshot = PhyRfInitParameterSnapshot::new(FILTER, 0x55);

fn operations() -> [PhyI2cConfigurationOperation; 8] {
    [
        PhyI2cConfigurationOperation::BiasRegisters,
        PhyI2cConfigurationOperation::EnableBbpllCalibration,
        PhyI2cConfigurationOperation::RcCalibrationSettings,
        PhyI2cConfigurationOperation::Sar2Initialization,
        PhyI2cConfigurationOperation::ConfigureAdcRate(PhyAdcRate::High),
        PhyI2cConfigurationOperation::ConfigureAdcRate(PhyAdcRate::Low),
        PhyI2cConfigurationOperation::FilterDcap(FILTER.pac_inputs()),
        PhyI2cConfigurationOperation::InitializationStageOne(
            SNAPSHOT.pac_initialization_stage_one_inputs(),
        ),
    ]
}

/// The bus commands `operation`'s steps make, read from its table: a read
/// one read, a write one write, a field's write a read and the byte read
/// written back with the field set.
fn expected(operation: PhyI2cConfigurationOperation) -> Vec<AnalogCommand> {
    let mut commands = Vec::new();
    let mut index = 0;
    while let Some(step) = operation.command(index) {
        match step {
            RoutedCommand::Read(byte) => commands.push(AnalogCommand {
                address: byte.address(),
                written: None,
            }),
            RoutedCommand::Write(byte, value) => commands.push(AnalogCommand {
                address: byte.address(),
                written: Some(value),
            }),
            RoutedCommand::Modify(value) => {
                let address = value.address().address();
                commands.push(AnalogCommand {
                    address,
                    written: None,
                });
                commands.push(AnalogCommand {
                    address,
                    written: Some(value.apply(ANSWERED)),
                });
            }
        }
        index += 1;
    }
    commands
}

fn configuration<A: Answers>(answers: A, operation: PhyI2cConfigurationOperation) -> Run<()> {
    on(answers, |timer, hardware, record| {
        i2c_configuration(timer, hardware, operation, record, SITE)
    })
}

#[test]
fn a_configuration_publishes_its_table_s_commands_in_order() {
    for (operation, commands) in operations().into_iter().zip([2, 3, 6, 3, 2, 2, 18, 26]) {
        let run = configuration(answered(HostIdle::AtFirstRead), operation);
        assert_eq!(run.result, Ok(()), "{operation:?}");
        assert_eq!(run.record, PhyRecord::Clean);
        assert_eq!(run.commands(), expected(operation), "{operation:?}");
        assert_eq!(run.commands().len(), commands, "{operation:?}");
        // No access but the bus's.
        assert!(
            run.accesses
                .iter()
                .all(|access| access.block == "i2c_ana_mst"),
            "{operation:?}"
        );
    }
}

#[test]
fn a_configuration_stops_at_each_command_and_records_it() {
    for operation in operations() {
        for command in 0..expected(operation).len() {
            configuration(stuck(command), operation).ends_at_the_bus(command + 1, SITE);
        }
    }
}

#[test]
fn a_configuration_s_bound_is_its_commands_each_wait_at_its_longest() {
    for operation in operations() {
        let run = configuration(answered(HostIdle::AtFirstRead), operation);
        assert_eq!(
            run.commands().len() as u64 * COMMAND_LONGEST,
            configuration_bound(operation).as_micros(),
            "{operation:?}"
        );
        for idle in HostIdle::every_for(ATTEMPTS) {
            let run = configuration(answered(idle), operation);
            let waits = run.commands().len() as u64 * super::COMMAND_WAITS;
            within(
                run.micros,
                configuration_bound(operation).as_micros(),
                waits,
            );
        }
    }
}

#[test]
fn the_adc_rate_writes_its_field_then_its_registers_and_none_after_a_fault() {
    for rate in [PhyAdcRate::High, PhyAdcRate::Low] {
        let done = on(
            answered(HostIdle::AtFirstRead),
            |timer, hardware, record| adc_rate(timer, hardware, rate, record, SITE),
        );
        assert_eq!(done.result, Ok(()));
        assert_eq!(
            done.commands(),
            expected(PhyI2cConfigurationOperation::ConfigureAdcRate(rate))
        );
        let last_command = done
            .accesses
            .iter()
            .rposition(|access| access.block == "i2c_ana_mst")
            .expect("the field's commands");
        assert!(
            done.accesses[last_command..]
                .iter()
                .any(|access| access.block != "i2c_ana_mst"),
            "the registers follow the field"
        );
        for command in 0..2 {
            let run = on(stuck(command), |timer, hardware, record| {
                adc_rate(timer, hardware, rate, record, SITE)
            });
            run.ends_at_the_bus(command + 1, SITE);
            assert!(
                run.accesses
                    .iter()
                    .all(|access| access.block == "i2c_ana_mst")
            );
        }
    }
}

#[test]
fn the_filter_and_i2c_init1_are_their_tables() {
    let filter = on(
        answered(HostIdle::AtFirstRead),
        |timer, hardware, record| filter_dcap(timer, hardware, FILTER, record, SITE),
    );
    assert_eq!(filter.result, Ok(()));
    assert_eq!(
        filter.commands(),
        expected(PhyI2cConfigurationOperation::FilterDcap(
            FILTER.pac_inputs()
        ))
    );
    let init1 = on(
        answered(HostIdle::AtFirstRead),
        |timer, hardware, record| i2c_init1(timer, hardware, SNAPSHOT, record, SITE),
    );
    assert_eq!(init1.result, Ok(()));
    assert_eq!(
        init1.commands(),
        expected(PhyI2cConfigurationOperation::InitializationStageOne(
            SNAPSHOT.pac_initialization_stage_one_inputs()
        ))
    );
    for command in [0, 8, 17] {
        on(stuck(command), |timer, hardware, record| {
            filter_dcap(timer, hardware, FILTER, record, SITE)
        })
        .ends_at_the_bus(command + 1, SITE);
    }
    for command in [0, 12, 25] {
        on(stuck(command), |timer, hardware, record| {
            i2c_init1(timer, hardware, SNAPSHOT, record, SITE)
        })
        .ends_at_the_bus(command + 1, SITE);
    }
}

#[test]
fn a_prefix_read_reads_its_byte_or_its_field() {
    let byte = analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS;
    let field =
        analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR;
    for (read, address, value) in [
        (PhyRfInitPrefixRead::Parameter18e, byte, ANSWERED),
        (
            PhyRfInitPrefixRead::Sar2InitialCode,
            field.address(),
            field.extract(ANSWERED),
        ),
    ] {
        let run = on(
            answered(HostIdle::AtFirstRead),
            |timer, hardware, record| prefix_read(timer, hardware, read, record, SITE),
        );
        assert_eq!(run.result, Ok(value), "{read:?}");
        assert_eq!(
            run.commands(),
            [AnalogCommand {
                address,
                written: None
            }]
        );
        on(stuck(0), |timer, hardware, record| {
            prefix_read(timer, hardware, read, record, SITE)
        })
        .ends_at_the_bus(1, SITE);
    }
}

// ---------------------------------------------------------------------------
// The RC calibration.

const RC_SITE: WaitSite = WaitSite::ColdRcCalibration;
const RC_RESULT: u8 = 0x2a;

fn rc_answers(idle: HostIdle) -> CountedHostAnswers<impl Fn(Address, u32) -> Option<u8> + Copy> {
    CountedHostAnswers::new(idle, |address, _| {
        let field = analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT;
        (address == field.address())
            .then(|| field.place(RC_RESULT).expect("fits its field").apply(0))
    })
}

fn rc<A: Answers>(answers: A) -> Run<u8> {
    on(answers, |timer, hardware, record| {
        run(rc_calibration::<RomShortDelay, _>(
            timer, hardware, record, RC_SITE,
        ))
        .expect("the ticking timer takes every delay")
    })
}

#[test]
fn the_rc_calibration_pulses_waits_its_delay_reads_its_result_and_ends() {
    let done = rc(rc_answers(HostIdle::AtFirstRead));
    assert_eq!(done.result, Ok(RC_RESULT));
    assert_eq!(done.record, PhyRecord::Clean);
    assert_eq!(done.delays, [100]);
    let commands = done.commands();
    assert_eq!(commands.len(), 13);
    // Four field writes, the result's read, two field writes.
    let result = analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT.address();
    assert_eq!(
        commands
            .iter()
            .position(|command| command.address == result),
        Some(8)
    );
    // The delay lies between the start's writes and the result's read.
    for (command, delays) in [(0, 0), (7, 0), (8, 1), (12, 1)] {
        let run = rc(HostAnswers::stuck_from(command, |_| None));
        run.ends_at_the_bus(command + 1, RC_SITE);
        assert_eq!(run.delays.len(), delays, "{command}");
    }
}

/// A field and the value written to it.
type Written = (super::Field, u8);

/// ROM `phy_get_rc_dout`'s writes before its delay, written out here.
const RC_START_WRITES: [Written; 4] = [
    (
        analog_i2c::ulp_bod::rc_calibration_dout_path_enable::RC_CALIBRATION_DOUT_PATH_ENABLE,
        1,
    ),
    (
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE,
        1,
    ),
    (
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_PULSE,
        0,
    ),
    (
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_PULSE,
        1,
    ),
];
/// Its writes after the result's read.
const RC_END_WRITES: [Written; 2] = [
    (
        analog_i2c::ulp_bod::rc_calibration_dout_path_enable::RC_CALIBRATION_DOUT_PATH_ENABLE,
        0,
    ),
    (
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE,
        0,
    ),
];

#[test]
fn the_rc_calibration_writes_its_fields_in_the_vendor_s_order() {
    let result = analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT;
    // Two fills, each the other's complement: a write of one field and a
    // write of another give the same byte over at most one of them.
    for fill in [ANSWERED, !ANSWERED] {
        let run = rc(CountedHostAnswers::new(
            HostIdle::AtFirstRead,
            move |address, _| {
                Some(if address == result.address() {
                    result.place(RC_RESULT).expect("fits its field").apply(fill)
                } else {
                    fill
                })
            },
        ));
        assert_eq!(run.result, Ok(RC_RESULT));
        // Each field's write: its byte read, then the byte written with the
        // field set over what was read.
        let write = |(field, value): Written| {
            [
                AnalogCommand {
                    address: field.address(),
                    written: None,
                },
                AnalogCommand {
                    address: field.address(),
                    written: Some(field.place(value).expect("fits its field").apply(fill)),
                },
            ]
        };
        let mut expected: Vec<AnalogCommand> =
            RC_START_WRITES.into_iter().flat_map(write).collect();
        expected.push(AnalogCommand {
            address: result.address(),
            written: None,
        });
        expected.extend(RC_END_WRITES.into_iter().flat_map(write));
        assert_eq!(run.commands(), expected, "{fill:#010b}");
    }
}

#[test]
fn the_rc_calibration_s_bound_is_its_commands_each_wait_at_its_longest() {
    let done = rc(rc_answers(HostIdle::AtFirstRead));
    assert_eq!(
        done.commands().len() as u64 * COMMAND_LONGEST,
        RC_CALIBRATION_BOUND.as_micros()
    );
    for idle in HostIdle::every_for(ATTEMPTS) {
        let run = rc(rc_answers(idle));
        let waits = run.commands().len() as u64 * super::COMMAND_WAITS;
        let delayed: u64 = run.delays.iter().sum();
        within(
            run.micros - delayed,
            RC_CALIBRATION_BOUND.as_micros(),
            waits,
        );
    }
}

// ---------------------------------------------------------------------------
// The charge pump.

const PUMP_SITE: WaitSite = WaitSite::ColdChargePump;

/// When the charge pump's lock reads locked: from the read that follows
/// this many lock reads, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lock {
    SeenAt(u32),
    Never,
}

/// The value's byte as the bus reads it: its other lanes set, its field
/// clear.
const VALUE_BYTE: u8 = 0xe0;

fn pump(lock: Lock, result: u8) -> impl Fn(Address, u32) -> Option<u8> + Copy {
    move |address, earlier| {
        use analog_i2c::rfpll::charge_pump_lock_status::{
            ADDRESS, CHARGE_PUMP_LOCK_STATUS, CHARGE_PUMP_RESULT,
        };
        if address == analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS {
            return Some(VALUE_BYTE);
        }
        (address == ADDRESS).then(|| {
            let locked = match lock {
                Lock::SeenAt(reads) => earlier >= reads,
                Lock::Never => false,
            };
            let lock = CHARGE_PUMP_LOCK_STATUS
                .place(u8::from(locked))
                .expect("one bit");
            let result = CHARGE_PUMP_RESULT
                .place(result)
                .expect("the result fits its field");
            result.apply(lock.apply(0))
        })
    }
}

fn charge_pump<A: Answers>(answers: A) -> Run<crate::analog::i2c::RfpllChargePumpOutcome> {
    on(answers, |timer, hardware, record| {
        rfpll_charge_pump::<RomShortDelay, _>(timer, hardware, record, PUMP_SITE)
    })
}

/// The value the run wrote to the charge pump's field.
fn written_value(commands: &[AnalogCommand]) -> Option<u8> {
    let value = analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE;
    commands
        .iter()
        .filter(|command| command.address == value.address())
        .filter_map(|command| command.written)
        .next_back()
        .map(|byte| value.extract(byte))
}

#[test]
fn the_charge_pump_polls_its_lock_and_goes_on_without_it() {
    for (lock, observed, lock_reads) in [
        (Lock::SeenAt(0), true, 1),
        (Lock::SeenAt(4), true, 5),
        (Lock::SeenAt(99), true, 100),
        (Lock::SeenAt(100), false, 100),
        (Lock::Never, false, 100),
    ] {
        let run = charge_pump(CountedHostAnswers::new(
            HostIdle::AtFirstRead,
            pump(lock, 3),
        ));
        let outcome = run.result.expect("a lock not seen goes on");
        assert_eq!(outcome.lock_observed, observed, "{lock:?}");
        assert_eq!(run.commands().len(), 12 + lock_reads, "{lock:?}");
        assert_eq!(
            run.last_wait(),
            (!observed).then_some((PUMP_SITE, Transaction::ChargePumpLock)),
            "{lock:?}"
        );
        // Each lock read follows its 20 µs settle.
        assert!(run.micros >= lock_reads as u64 * 20, "{lock:?}");
        // The parameter is the value's byte as read back last.
        let value_byte = analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS;
        assert_eq!(
            run.commands().last(),
            Some(&AnalogCommand {
                address: value_byte,
                written: None
            })
        );
        assert_eq!(outcome.parameter_18e, VALUE_BYTE, "{lock:?}");
    }
}

#[test]
fn the_charge_pump_writes_its_adjusted_value_at_most_the_field_s_largest() {
    // `v · 7 / 6 + 9`, at most 0x1f.
    for (result, value) in [(0, 9), (3, 12), (18, 30), (19, 31), (20, 31), (0x1f, 31)] {
        let run = charge_pump(CountedHostAnswers::new(
            HostIdle::AtFirstRead,
            pump(Lock::SeenAt(0), result),
        ));
        assert!(run.result.is_ok());
        assert_eq!(written_value(&run.commands()), Some(value), "{result}");
    }
}

#[test]
fn the_charge_pump_stops_at_each_command_and_records_it() {
    let commands = 12 + 2;
    for command in 0..commands {
        charge_pump(HostAnswers::stuck_from(command, |address| {
            pump(Lock::SeenAt(1), 3)(address, 0)
        }))
        .ends_at_the_bus(command + 1, PUMP_SITE);
    }
}

#[test]
fn the_charge_pump_s_bound_is_its_settles_and_commands_each_at_its_longest() {
    let longest = charge_pump(CountedHostAnswers::new(
        HostIdle::AtFirstRead,
        pump(Lock::Never, 3),
    ));
    let commands = longest.commands().len() as u64;
    assert_eq!(
        100 * LOCK_SETTLE_LONGEST + commands * COMMAND_LONGEST,
        CHARGE_PUMP_BOUND.as_micros()
    );
    for idle in HostIdle::every_for(ATTEMPTS) {
        let run = charge_pump(CountedHostAnswers::new(idle, pump(Lock::Never, 3)));
        let waits = 100 + run.commands().len() as u64 * super::COMMAND_WAITS;
        within(run.micros, CHARGE_PUMP_BOUND.as_micros(), waits);
    }
}

// ---------------------------------------------------------------------------
// The analog supply's opening.

/// The SDM sample reads stable from the read that follows this many.
fn sdm(stable: Lock) -> impl Fn(Address, u32) -> Option<u8> + Copy {
    move |address, earlier| {
        (address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address()).then_some(match stable
        {
            Lock::SeenAt(reads) if earlier >= reads => PHY_I2C_SDM_STABLE_VALUE,
            _ => !PHY_I2C_SDM_STABLE_VALUE,
        })
    }
}

/// Which of the two openings a run makes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Opening {
    /// `open_i2c_xpd`: the pre-delay registers and the delay first.
    Whole,
    /// `open_i2c_power`: the wake's.
    Power,
}

fn opening<A: Answers>(answers: A, opening: Opening) -> Run<SdmStability> {
    let site = WaitSite::ColdOpenI2c;
    on(answers, |timer, hardware, record| match opening {
        Opening::Whole => run(open_i2c_xpd::<RomShortDelay, _>(
            timer, hardware, record, site,
        ))
        .expect("the ticking timer takes every delay"),
        Opening::Power => open_i2c_power::<RomShortDelay, _>(timer, hardware, record, site),
    })
}

#[test]
fn the_sdm_poll_samples_until_stable_and_goes_on_without_it() {
    for kind in [Opening::Whole, Opening::Power] {
        for (stable, stability, samples) in [
            (Lock::SeenAt(0), SdmStability::Stable, 1),
            (Lock::SeenAt(4), SdmStability::Stable, 5),
            (Lock::SeenAt(499), SdmStability::Stable, 500),
            (Lock::SeenAt(500), SdmStability::NotSeen, 500),
            (Lock::Never, SdmStability::NotSeen, 500),
        ] {
            let run = opening(
                CountedHostAnswers::new(HostIdle::AtFirstRead, sdm(stable)),
                kind,
            );
            assert_eq!(run.result, Ok(stability), "{kind:?} {stable:?}");
            assert_eq!(run.commands().len(), samples, "{kind:?} {stable:?}");
            assert_eq!(
                run.last_wait(),
                (stability == SdmStability::NotSeen)
                    .then_some((WaitSite::ColdOpenI2c, Transaction::SdmStable)),
            );
            // The MAC's counter is not read: its block is not touched.
            assert!(
                run.accesses
                    .iter()
                    .all(|access| access.block != "modem_pwr")
            );
            // The whole opening waits the vendor's 100 µs before the power.
            let delays: &[u64] = match kind {
                Opening::Whole => &[100],
                Opening::Power => &[],
            };
            assert_eq!(run.delays, delays);
        }
    }
}

#[test]
fn a_poll_that_never_sees_the_sdm_tries_at_least_the_vendor_s_time() {
    // `phy_wait_i2c_sdm_stable` gives up past 9 999 µs.
    let run = opening(
        CountedHostAnswers::new(HostIdle::AtFirstRead, sdm(Lock::Never)),
        Opening::Power,
    );
    assert!(run.micros > 9_999, "{} µs", run.micros);
}

#[test]
fn the_opening_stops_at_each_sample_and_records_it() {
    for kind in [Opening::Whole, Opening::Power] {
        for command in [0, 1, 4] {
            opening(
                HostAnswers::stuck_from(command, |address| sdm(Lock::SeenAt(5))(address, 0)),
                kind,
            )
            .ends_at_the_bus(command + 1, WaitSite::ColdOpenI2c);
        }
    }
}

#[test]
fn the_opening_s_bound_is_its_samples_each_with_its_hold_and_waits_at_their_longest() {
    const HOLD_LONGEST: u64 = 20;
    let longest = opening(
        CountedHostAnswers::new(HostIdle::AtFirstRead, sdm(Lock::Never)),
        Opening::Power,
    );
    let samples = longest.commands().len() as u64;
    assert_eq!(
        samples * (HOLD_LONGEST + COMMAND_LONGEST),
        OPEN_I2C_POWER_BOUND.as_micros()
    );
    for idle in HostIdle::every_for(ATTEMPTS) {
        let run = opening(
            CountedHostAnswers::new(idle, sdm(Lock::Never)),
            Opening::Power,
        );
        let samples = run.commands().len() as u64;
        let waits = samples * (1 + super::COMMAND_WAITS);
        within(run.micros, OPEN_I2C_POWER_BOUND.as_micros(), waits);
    }
}
