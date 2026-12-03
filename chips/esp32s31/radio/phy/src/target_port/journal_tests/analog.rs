//! The RF-init prefix's analog procedures and the temperature read against
//! today's machines, over the same answers on the journal.
//!
//! Today's executor runs on the chip's placement alone, so today's machines
//! are driven here as today's lowering drove them: a configuration
//! operation by the HAL's configuration transaction and a cold I2C edge by
//! its `PhyColdI2cTransaction`, each within the prefix's attempt budget
//! ([`crate::HARDWARE_EDGE_LIMIT`]); the SDM's deadline on the MAC's
//! microsecond counter, as the prefix and the wake read it; the wake's SDM
//! sample by `read_i2c_direct`; a temperature edge by the direct path's one
//! observation settle (`executor::wait::i2c::complete`) or by the step
//! engine's windows. A timer delay of today's machines has no access and
//! completes at once.

use core::cell::Cell;
use std::vec::Vec;

use oer_chips_esp32s31_hal::{
    radio::{
        domain::PhyHardware,
        phy::{
            i2c::{
                PhyAdcRate, PhyI2cConfigurationAction, PhyI2cConfigurationError,
                PhyI2cConfigurationOperation, PhyI2cConfigurationTransaction,
                observe_configuration, start_configuration,
            },
            registers::journal::{
                CountedHostAnswers, HostAnswers, HostEnd, HostIdle, JournalPlacement, MacMicros,
                RadioMemories, SensorCode, with_hardware, without_mac_counter,
            },
        },
    },
    system::owner::SharedPhyAccess,
};
use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog, first_difference};

use super::{Address, Stepping, analog_i2c, run};
use crate::{
    HARDWARE_EDGE_LIMIT, RomShortDelay,
    analog::{
        i2c::{
            self as procedure, CHARGE_PUMP_BOUND, FilterDcapParameters, OPEN_I2C_POWER_BOUND,
            PHY_I2C_SDM_STABLE_VALUE, PhyRfInitParameterSnapshot, RC_CALIBRATION_BOUND,
            RfpllChargePumpOutcome, SdmStability, configuration_bound,
            today::{
                AdcRateAction, AdcRateCompletion, AdcRateTransition, FilterDcapAction,
                FilterDcapCompletion, FilterDcapTransition, I2cInit1Action, I2cInit1Completion,
                I2cInit1Transition, OpenI2cXpdAction, OpenI2cXpdCompletion, OpenI2cXpdOutcome,
                OpenI2cXpdTransition, RcCalibrationAction, RcCalibrationCompletion,
                RcCalibrationTransition, RfpllChargePumpAction, RfpllChargePumpCompletion,
                RfpllChargePumpTransition,
            },
        },
        temperature::{
            self, PhyTemperatureOutcome, TEMPERATURE_BOUND,
            today::{
                PhyTemperatureAction, PhyTemperatureExternalBinding, PhyTemperatureFailure,
                PhyTemperatureI2cBinding, PhyTemperatureTransition,
            },
        },
    },
    calibration::cold::{
        PhyColdI2cAction, PhyColdI2cError, PhyColdI2cObservation, PhyColdI2cOutcome,
        PhyColdI2cRequest, PhyColdI2cTransaction,
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The observation settle's attempts on the stepping counter.
const WINDOW: u32 = 20;

/// The PHY's registers over a journal.
type Hardware<'a, 'b, A> = PhyHardware<'a, JournalPlacement<'b, A>>;

/// The two runs agree: the same accesses; or one run goes on past the
/// other's end, the longer one waiting on with a read.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Agreement {
    Same,
    /// Today's attempts outlast the new wait.
    TodayWaitsLonger,
    /// The new wait outlasts today's: the direct path holds a whole
    /// transaction in one observation settle.
    NewWaitsLonger,
}

fn agreement(old: &[Access], new: &[Access]) -> Agreement {
    let longer = |longer: &[Access], at: usize| {
        assert_eq!(
            longer.get(at).map(|access| access.direction),
            Some(Direction::Read),
            "the longer run goes on with a write at the other's end"
        );
    };
    if old == new {
        Agreement::Same
    } else if old.starts_with(new) {
        longer(old, new.len());
        Agreement::TodayWaitsLonger
    } else if new.starts_with(old) {
        longer(new, old.len());
        Agreement::NewWaitsLonger
    } else {
        panic!("the runs part: {:?}", first_difference(old, new))
    }
}

/// Two runs over the same answers: their agreement, their ends and the new
/// run's accesses.
struct Compared<T, N> {
    agreement: Agreement,
    today: T,
    new: N,
    accesses: Vec<Access>,
}

impl<T, N> Compared<T, N> {
    /// The commands the new run published.
    fn commands(&self) -> usize {
        HostEnd::of(&self.accesses).commands
    }
}

/// Runs `today` and `new` over the same answers, each on its own journal.
/// Today's reads of the MAC's counter are left out of its accesses; the new
/// run reads it not at all.
fn compare<A: Answers + Clone, T, N>(
    answers: A,
    today: impl FnOnce(&mut JournalLog<A>) -> T,
    new: impl FnOnce(&mut JournalLog<A>) -> N,
) -> Compared<T, N> {
    let mut old_log = JournalLog::new(answers.clone());
    let today = today(&mut old_log);
    let mut new_log = JournalLog::new(answers);
    let new = new(&mut new_log);
    let (old, accesses) = (old_log.accesses(), new_log.accesses());
    assert_eq!(
        without_mac_counter(&accesses),
        accesses,
        "the new run reads no MAC counter"
    );
    Compared {
        agreement: agreement(&without_mac_counter(&old), &accesses),
        today,
        new,
        accesses,
    }
}

/// `run` lent the PHY's registers over the chip's blocks added to `log`.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&mut Hardware<'_, '_, A>) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, run).expect("each memory holds its block's window")
}

/// A procedure's run: its result, the record it left and the
/// microseconds its timer counted.
type Run<T> = (Result<T, PhyFault>, PhyRecord, u64);

/// A procedure run over the chip's blocks added to `log`, on a fresh
/// stepping timer and a clean record.
fn procedure<A: Answers, T>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> Result<T, PhyFault>,
) -> Run<T> {
    let timer = Stepping::default();
    let mut record = PhyRecord::Clean;
    let result = on(log, |hardware| run(&timer, hardware, &mut record));
    (result, record, timer.micros.get())
}

/// A wait's last sample, past its limit, on the stepping counter.
const SAMPLE_PAST: u64 = 1;

/// The new run spun within `bound`, beside the timer's `delayed`
/// microseconds: each of a command's two waits and each settle between
/// commands may end a sample past its limit.
fn within(micros: u64, bound: oer_portable_time::Duration, delayed: u64, commands: usize) {
    let slack = 3 * commands as u64 * SAMPLE_PAST;
    assert!(
        micros <= bound.as_micros() + delayed + slack,
        "{micros} µs against {} µs, {delayed} µs delayed and {slack} µs past",
        bound.as_micros()
    );
}

/// Today's wait ran out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Spent;

/// Today's prefix bus edge: each start and each completion sample spends
/// one of `HARDWARE_EDGE_LIMIT` attempts.
fn counted(
    registers: &mut impl SharedPhyAccess,
    request: PhyColdI2cRequest,
) -> Result<PhyColdI2cOutcome, Spent> {
    let mut transaction = PhyColdI2cTransaction::new(request);
    let mut remaining = HARDWARE_EDGE_LIMIT;
    loop {
        let action = transaction.action();
        if let PhyColdI2cAction::Complete(outcome) = action {
            return Ok(outcome);
        }
        remaining = remaining.checked_sub(1).ok_or(Spent)?;
        match action {
            PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                match transaction.start_target(registers) {
                    Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                    Err(error) => panic!("today's transaction starts: {error:?}"),
                }
            }
            _ => {
                transaction
                    .observe_target_edge(registers)
                    .expect("today's transaction takes its edges in order");
            }
        }
    }
}

/// The byte a read edge of today's returned.
fn read_value(outcome: PhyColdI2cOutcome) -> u8 {
    match outcome {
        PhyColdI2cOutcome::Read { value, .. } => value,
        PhyColdI2cOutcome::Written { .. } => panic!("a read edge reads"),
    }
}

/// Today's configuration operation: the HAL's transaction within the
/// prefix's attempt budget, as `complete_i2c_configuration` drove it.
fn configured(
    registers: &mut impl SharedPhyAccess,
    operation: PhyI2cConfigurationOperation,
) -> Result<(), Spent> {
    let mut transaction = PhyI2cConfigurationTransaction::new(operation);
    for _ in 0..HARDWARE_EDGE_LIMIT {
        match transaction.action() {
            PhyI2cConfigurationAction::StartCommand => {
                match start_configuration(&mut transaction, registers) {
                    Ok(()) | Err(PhyI2cConfigurationError::BusyAtStart) => {}
                    Err(error) => panic!("today's configuration starts: {error:?}"),
                }
            }
            PhyI2cConfigurationAction::AwaitCompletionEdge => {
                observe_configuration(&mut transaction, registers)
                    .expect("today's configuration takes its edges in order");
            }
            PhyI2cConfigurationAction::Complete => return Ok(()),
        }
    }
    Err(Spent)
}

/// Each host answer of the comparison family, and a host stuck from each
/// command of a run of `commands` on.
fn hosts(commands: usize) -> impl Iterator<Item = Host> {
    HostIdle::every_for(WINDOW)
        .map(Host::Idle)
        .chain((0..commands).map(Host::StuckFrom))
}

/// When a run's hosts read busy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Host {
    Idle(HostIdle),
    StuckFrom(usize),
}

impl Host {
    /// The answers of hosts that read idle as `self` says, with each analog
    /// read answered by `analog` from its address and the reads of that
    /// address before it; a stuck host's bytes are their first read's.
    const fn answers<G: Fn(Address, u32) -> Option<u8> + Copy>(self, analog: G) -> Answer<G> {
        Answer { host: self, analog }
    }
}

/// [`Host::answers`].
#[derive(Clone, Copy, Debug)]
struct Answer<G> {
    host: Host,
    analog: G,
}

impl<G: Fn(Address, u32) -> Option<u8> + Copy> Answers for Answer<G> {
    fn answer(&self, read: &oer_portable_mmio::journal::Read<'_>) -> u32 {
        let analog = self.analog;
        match self.host {
            Host::Idle(idle) => CountedHostAnswers::new(idle, analog).answer(read),
            Host::StuckFrom(command) => {
                HostAnswers::stuck_from(command, move |address| analog(address, 0)).answer(read)
            }
        }
    }
}

/// Answered by every byte's own command: no byte the run depends on.
const fn no_byte(_: Address, _: u32) -> Option<u8> {
    None
}

/// The record names `site` and an analog-bus transaction as its last wait.
fn bus_fault_at(record: PhyRecord, site: WaitSite) -> bool {
    matches!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((last, Transaction::AnalogBus(_))) if last == site
    )
}

/// A run's ending where the new procedure ran out on the bus: the record
/// names its site, and today either ran out too, at the same access or
/// before it, or waited longer past the new procedure's end, done or not (each wait of the new procedure
/// is its own observation settle; today's budget is the prefix's).
fn ends_on_the_bus<T: core::fmt::Debug>(agreement: Agreement, today: &Result<T, Spent>) {
    match (agreement, today) {
        (Agreement::TodayWaitsLonger, _)
        | (Agreement::Same | Agreement::NewWaitsLonger, Err(Spent)) => {}
        (agreement, today) => panic!("{agreement:?}: today {today:?}, the new run on the bus"),
    }
}

// ---------------------------------------------------------------------------
// The configuration operations.

const FILTER: FilterDcapParameters = FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87);
const SNAPSHOT: PhyRfInitParameterSnapshot = PhyRfInitParameterSnapshot::new(FILTER, 0x55);

/// Each configuration operation the prefix and the wake run, with the
/// commands of its success run.
fn operations() -> [(PhyI2cConfigurationOperation, usize); 8] {
    [
        (PhyI2cConfigurationOperation::BiasRegisters, 2),
        (PhyI2cConfigurationOperation::EnableBbpllCalibration, 3),
        (PhyI2cConfigurationOperation::RcCalibrationSettings, 6),
        (PhyI2cConfigurationOperation::Sar2Initialization, 3),
        (
            PhyI2cConfigurationOperation::ConfigureAdcRate(PhyAdcRate::High),
            2,
        ),
        (
            PhyI2cConfigurationOperation::ConfigureAdcRate(PhyAdcRate::Low),
            2,
        ),
        (
            PhyI2cConfigurationOperation::FilterDcap(FILTER.pac_inputs()),
            18,
        ),
        (
            PhyI2cConfigurationOperation::InitializationStageOne(
                SNAPSHOT.pac_initialization_stage_one_inputs(),
            ),
            26,
        ),
    ]
}

/// One configuration's run against today's over `host`: done as today, or
/// ended at the bus; the new run's end and commands.
fn configuration(
    operation: PhyI2cConfigurationOperation,
    host: Host,
) -> (Result<(), PhyFault>, usize) {
    let site = WaitSite::ColdI2cConfiguration;
    let compared = compare(
        host.answers(|_, _| Some(0b1010_0101)),
        |log| on(log, |hardware| configured(hardware, operation)),
        |log| {
            procedure(log, |timer, hardware, record| {
                procedure::i2c_configuration(timer, hardware, operation, record, site)
            })
        },
    );
    let (new, record, micros) = &compared.new;
    within(
        *micros,
        configuration_bound(operation),
        0,
        compared.commands(),
    );
    match (compared.agreement, &compared.today, new) {
        (Agreement::Same, Ok(()), Ok(())) => assert_eq!(*record, PhyRecord::Clean),
        (agreement, today, Err(PhyFault::AnalogBus)) => {
            assert!(bus_fault_at(*record, site), "{record:?}");
            ends_on_the_bus(agreement, today);
        }
        (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
    }
    (*new, compared.commands())
}

#[test]
fn each_configuration_makes_today_s_accesses_and_ends_as_today() {
    for (operation, commands) in operations() {
        let (done, published) = configuration(operation, Host::Idle(HostIdle::AtFirstRead));
        assert_eq!((done, published), (Ok(()), commands), "{operation:?}");
        for host in hosts(commands) {
            let end = configuration(operation, host);
            if let Host::StuckFrom(command) = host {
                // The command whose completion never comes ends the run,
                // published, with none after it.
                assert_eq!(
                    end,
                    (Err(PhyFault::AnalogBus), command + 1),
                    "{operation:?}"
                );
            }
        }
    }
}

/// Today's ADC rate machine: its configuration, then its registers.
fn today_adc_rate(registers: &mut impl SharedPhyAccess, rate: PhyAdcRate) -> Result<(), Spent> {
    let mut transition = AdcRateTransition::new(rate);
    loop {
        let completion = match transition.action() {
            AdcRateAction::ConfigureI2c { rate } => {
                configured(
                    registers,
                    PhyI2cConfigurationOperation::ConfigureAdcRate(rate),
                )?;
                AdcRateCompletion::I2cConfigured
            }
            AdcRateAction::ConfigureMmio { rate } => {
                crate::hardware::configure_phy_adc_rate(registers, rate);
                AdcRateCompletion::MmioConfigured
            }
            AdcRateAction::Complete => return Ok(()),
        };
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

#[test]
fn the_adc_rate_makes_today_s_accesses_and_ends_as_today() {
    let site = WaitSite::ColdI2cConfiguration;
    for rate in [PhyAdcRate::High, PhyAdcRate::Low] {
        let mut ends = Vec::new();
        for host in hosts(2) {
            let compared = compare(
                host.answers(|_, _| Some(0x5a)),
                |log| on(log, |hardware| today_adc_rate(hardware, rate)),
                |log| {
                    procedure(log, |timer, hardware, record| {
                        procedure::adc_rate(timer, hardware, rate, record, site)
                    })
                },
            );
            let (new, record, micros) = &compared.new;
            within(
                *micros,
                configuration_bound(PhyI2cConfigurationOperation::ConfigureAdcRate(rate)),
                0,
                compared.commands(),
            );
            match (compared.agreement, &compared.today, new) {
                (Agreement::Same, Ok(()), Ok(())) => assert_eq!(*record, PhyRecord::Clean),
                (agreement, today, Err(PhyFault::AnalogBus)) => {
                    assert!(bus_fault_at(*record, site), "{record:?}");
                    ends_on_the_bus(agreement, today);
                    // The registers are not written after the field's
                    // fault: the run ends at its last command.
                    assert_eq!(
                        compared.accesses.last().map(|access| access.block),
                        Some("i2c_ana_mst")
                    );
                }
                (agreement, today, new) => {
                    panic!("{agreement:?}: today {today:?}, new {new:?}")
                }
            }
            ends.push((*new, compared.commands()));
        }
        // Done; a fault at the field's read and at its write.
        for end in [
            (Ok(()), 2),
            (Err(PhyFault::AnalogBus), 1),
            (Err(PhyFault::AnalogBus), 2),
        ] {
            assert!(ends.contains(&end), "{rate:?} {end:?}: {ends:?}");
        }
    }
}

/// Today's filter or `i2c_init1` machine: one configuration.
fn today_filter_dcap(registers: &mut impl SharedPhyAccess) -> Result<(), Spent> {
    let mut transition = FilterDcapTransition::new(FILTER);
    loop {
        match transition.action() {
            FilterDcapAction::Configure(parameters) => {
                configured(
                    registers,
                    PhyI2cConfigurationOperation::FilterDcap(parameters.pac_inputs()),
                )?;
                transition
                    .advance(FilterDcapCompletion::Configured)
                    .expect("today's machine takes its own completion");
            }
            FilterDcapAction::Complete => return Ok(()),
        }
    }
}

fn today_i2c_init1(registers: &mut impl SharedPhyAccess) -> Result<(), Spent> {
    let mut transition = I2cInit1Transition::new(SNAPSHOT);
    loop {
        match transition.action() {
            I2cInit1Action::Configure(parameters) => {
                configured(
                    registers,
                    PhyI2cConfigurationOperation::InitializationStageOne(
                        parameters.pac_initialization_stage_one_inputs(),
                    ),
                )?;
                transition
                    .advance(I2cInit1Completion::Configured)
                    .expect("today's machine takes its own completion");
            }
            I2cInit1Action::Complete => return Ok(()),
        }
    }
}

/// Which of the two whole-table procedures a comparison runs.
#[derive(Clone, Copy, Debug)]
enum Table {
    FilterDcap,
    I2cInit1,
}

#[test]
fn the_filter_and_i2c_init1_make_today_s_accesses_and_end_as_today() {
    let site = WaitSite::ColdI2cConfiguration;
    for (table, commands) in [(Table::FilterDcap, 18), (Table::I2cInit1, 26)] {
        let mut ends = Vec::new();
        for host in hosts(commands) {
            let compared = compare(
                host.answers(no_byte),
                |log| {
                    on(log, |hardware| match table {
                        Table::FilterDcap => today_filter_dcap(hardware),
                        Table::I2cInit1 => today_i2c_init1(hardware),
                    })
                },
                |log| {
                    procedure(log, |timer, hardware, record| match table {
                        Table::FilterDcap => {
                            procedure::filter_dcap(timer, hardware, FILTER, record, site)
                        }
                        Table::I2cInit1 => {
                            procedure::i2c_init1(timer, hardware, SNAPSHOT, record, site)
                        }
                    })
                },
            );
            let (new, record, micros) = &compared.new;
            within(
                *micros,
                configuration_bound(match table {
                    Table::FilterDcap => {
                        PhyI2cConfigurationOperation::FilterDcap(FILTER.pac_inputs())
                    }
                    Table::I2cInit1 => PhyI2cConfigurationOperation::InitializationStageOne(
                        SNAPSHOT.pac_initialization_stage_one_inputs(),
                    ),
                }),
                0,
                compared.commands(),
            );
            match (compared.agreement, &compared.today, new) {
                (Agreement::Same, Ok(()), Ok(())) => assert_eq!(*record, PhyRecord::Clean),
                (agreement, today, Err(PhyFault::AnalogBus)) => {
                    assert!(bus_fault_at(*record, site), "{record:?}");
                    ends_on_the_bus(agreement, today);
                }
                (agreement, today, new) => {
                    panic!("{agreement:?}: today {today:?}, new {new:?}")
                }
            }
            ends.push((*new, compared.commands()));
        }
        // Done; a fault at the first, a middle and the last command.
        for end in [
            (Ok(()), commands),
            (Err(PhyFault::AnalogBus), 1),
            (Err(PhyFault::AnalogBus), commands / 2),
            (Err(PhyFault::AnalogBus), commands),
        ] {
            assert!(ends.contains(&end), "{table:?} {end:?}: {ends:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// The RC calibration.

/// The RC calibration's result as the bus reads it.
const RC_RESULT: u8 = 0x2a;

fn rc_byte(address: Address, _: u32) -> Option<u8> {
    let field = analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT;
    (address == field.address()).then(|| {
        field
            .place(RC_RESULT)
            .expect("the result fits its field")
            .apply(0)
    })
}

/// Today's RC calibration machine: its result as it applied it.
fn today_rc_calibration(registers: &mut impl SharedPhyAccess) -> Result<u8, Spent> {
    let mut transition = RcCalibrationTransition::new();
    let mut applied = None;
    loop {
        let completion = match transition.action() {
            RcCalibrationAction::WriteMasked { value } => {
                counted(registers, PhyColdI2cRequest::write_field(value))?;
                RcCalibrationCompletion::Write
            }
            RcCalibrationAction::DelayMicros(_) => RcCalibrationCompletion::Delay,
            RcCalibrationAction::ReadMasked { field } => RcCalibrationCompletion::Read(read_value(
                counted(registers, PhyColdI2cRequest::read_field(field))?,
            )),
            RcCalibrationAction::ApplyResult(result) => {
                applied = Some(result);
                RcCalibrationCompletion::Applied
            }
            RcCalibrationAction::Complete => {
                return Ok(applied.expect("today's machine applies its result before its end"));
            }
        };
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

#[test]
fn the_rc_calibration_makes_today_s_accesses_and_ends_as_today() {
    let site = WaitSite::ColdRcCalibration;
    let mut ends = Vec::new();
    for host in hosts(13) {
        let compared = compare(
            host.answers(rc_byte),
            |log| on(log, |hardware| today_rc_calibration(hardware)),
            |log| {
                procedure(log, |timer, hardware, record| {
                    run(procedure::rc_calibration::<RomShortDelay, _>(
                        timer, hardware, record, site,
                    ))
                    .expect("the stepping timer takes every delay")
                })
            },
        );
        let (new, record, micros) = &compared.new;
        within(*micros, RC_CALIBRATION_BOUND, 100, compared.commands());
        match (compared.agreement, &compared.today, new) {
            (Agreement::Same, Ok(today), Ok(new)) => {
                assert_eq!((today, new), (&RC_RESULT, &RC_RESULT));
                assert_eq!(*record, PhyRecord::Clean);
            }
            (agreement, today, Err(PhyFault::AnalogBus)) => {
                assert!(bus_fault_at(*record, site), "{record:?}");
                ends_on_the_bus(agreement, today);
            }
            (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
        }
        ends.push((*new, compared.commands()));
    }
    // Done with its result; a fault before the delay, at the result's read
    // and after it.
    for end in [
        (Ok(RC_RESULT), 13),
        (Err(PhyFault::AnalogBus), 1),
        (Err(PhyFault::AnalogBus), 8),
        (Err(PhyFault::AnalogBus), 9),
        (Err(PhyFault::AnalogBus), 13),
    ] {
        assert!(ends.contains(&end), "{end:?}: {ends:?}");
    }
}

// ---------------------------------------------------------------------------
// The charge pump.

/// When the charge pump's lock reads locked: from the read that follows
/// this many lock reads, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lock {
    SeenAt(u32),
    Never,
}

/// What the charge pump's status byte reads: its lock and its result.
#[derive(Clone, Copy, Debug)]
struct Pump {
    lock: Lock,
    result: u8,
}

impl Pump {
    fn byte(self, address: Address, earlier: u32) -> Option<u8> {
        use analog_i2c::rfpll::charge_pump_lock_status::{
            ADDRESS, CHARGE_PUMP_LOCK_STATUS, CHARGE_PUMP_RESULT,
        };
        (address == ADDRESS).then(|| {
            let locked = match self.lock {
                Lock::SeenAt(reads) => earlier >= reads,
                Lock::Never => false,
            };
            let lock = CHARGE_PUMP_LOCK_STATUS
                .place(u8::from(locked))
                .expect("one bit");
            let result = CHARGE_PUMP_RESULT
                .place(self.result)
                .expect("the result fits its field");
            result.apply(lock.apply(0))
        })
    }
}

/// Today's charge pump machine.
fn today_charge_pump(
    registers: &mut impl SharedPhyAccess,
) -> Result<RfpllChargePumpOutcome, Spent> {
    let mut transition = RfpllChargePumpTransition::new();
    loop {
        let completion = match transition.action() {
            RfpllChargePumpAction::WriteMasked { value } => {
                counted(registers, PhyColdI2cRequest::write_field(value))?;
                RfpllChargePumpCompletion::Write
            }
            RfpllChargePumpAction::DelayMicros(_) => RfpllChargePumpCompletion::Delay,
            RfpllChargePumpAction::ReadMasked { field } => RfpllChargePumpCompletion::ReadMasked(
                read_value(counted(registers, PhyColdI2cRequest::read_field(field))?),
            ),
            RfpllChargePumpAction::ReadByte { address } => RfpllChargePumpCompletion::ReadByte {
                address,
                value: read_value(counted(registers, PhyColdI2cRequest::read_byte(address))?),
            },
            RfpllChargePumpAction::Complete(outcome) => return Ok(outcome),
        };
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

/// The value the charge pump's run wrote to its field: the byte of the
/// last write command to the value's register.
fn written_value(accesses: &[Access]) -> Option<u8> {
    use oer_chips_esp32s31_hal::radio::phy::registers::journal::AnalogCommand;
    let value = analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE;
    AnalogCommand::of(accesses)
        .into_iter()
        .filter(|command| command.address == value.address())
        .filter_map(|command| command.written)
        .next_back()
        .map(|byte| value.extract(byte))
}

#[test]
fn the_charge_pump_makes_today_s_accesses_and_ends_as_today() {
    let site = WaitSite::ColdChargePump;
    let mut ends = Vec::new();
    let pumps = [
        (Lock::SeenAt(0), 3),
        (Lock::SeenAt(4), 3),
        (Lock::SeenAt(99), 3),
        (Lock::SeenAt(100), 3),
        (Lock::Never, 3),
        // (19 · 7) / 6 + 9 = 31, the field's largest; (20 · 7) / 6 + 9 = 32
        // is clamped to it.
        (Lock::SeenAt(0), 19),
        (Lock::SeenAt(0), 20),
    ];
    let runs = pumps
        .into_iter()
        .map(|(lock, result)| (Pump { lock, result }, Host::Idle(HostIdle::AtFirstRead)))
        .chain(hosts(14).map(|host| {
            (
                Pump {
                    lock: Lock::SeenAt(1),
                    result: 3,
                },
                host,
            )
        }));
    for (pump, host) in runs {
        let compared = compare(
            host.answers(move |address, earlier| pump.byte(address, earlier)),
            |log| on(log, |hardware| today_charge_pump(hardware)),
            |log| {
                procedure(log, |timer, hardware, record| {
                    procedure::rfpll_charge_pump::<RomShortDelay, _>(timer, hardware, record, site)
                })
            },
        );
        let (new, record, micros) = &compared.new;
        within(*micros, CHARGE_PUMP_BOUND, 0, compared.commands());
        match (compared.agreement, &compared.today, new) {
            (Agreement::Same, Ok(today), Ok(new)) => {
                assert_eq!(today, new);
                let expected = (!new.lock_observed).then_some((site, Transaction::ChargePumpLock));
                assert_eq!(
                    record.last().map(|last| (last.site, last.transaction)),
                    expected
                );
            }
            (agreement, today, Err(PhyFault::AnalogBus)) => {
                assert!(bus_fault_at(*record, site), "{record:?}");
                ends_on_the_bus(agreement, today);
            }
            (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
        }
        ends.push((
            pump.lock,
            pump.result,
            new.map(|outcome| outcome.lock_observed),
            written_value(&compared.accesses),
            compared.commands(),
        ));
    }
    let done = |lock, result, observed, value, commands| {
        ends.contains(&(lock, result, Ok(observed), Some(value), commands))
    };
    // The lock at the first, the fifth and the 100th read, and not within
    // the poll, which goes on: the commands are 12 and the lock reads.
    assert!(done(Lock::SeenAt(0), 3, true, 12, 13), "{ends:?}");
    assert!(done(Lock::SeenAt(4), 3, true, 12, 17), "{ends:?}");
    assert!(done(Lock::SeenAt(99), 3, true, 12, 112), "{ends:?}");
    assert!(done(Lock::SeenAt(100), 3, false, 12, 112), "{ends:?}");
    assert!(done(Lock::Never, 3, false, 12, 112), "{ends:?}");
    // The adjusted value below and at its clamp.
    assert!(done(Lock::SeenAt(0), 19, true, 0x1f, 13), "{ends:?}");
    assert!(done(Lock::SeenAt(0), 20, true, 0x1f, 13), "{ends:?}");
    // A fault in the start's writes, at a lock read, at the result's read,
    // at the value's writes and at the last read.
    for commands in [1, 7, 8, 9, 11, 14] {
        assert!(
            ends.iter()
                .any(|end| end.2 == Err(PhyFault::AnalogBus) && end.4 == commands),
            "{commands}: {ends:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The analog supply's opening and its SDM poll.

/// The MAC's counter between two of today's reads: today's deadline,
/// `9 999 < 19 · n`, passes at its 527th check, after 526 samples, past the
/// new poll's 500.
const MAC_STEP: u32 = 19;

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

/// How today read an SDM sample: the prefix by its cold transaction, the
/// wake by `read_i2c_direct`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sample {
    Prefix,
    Wake,
}

/// Today's opening machine.
fn today_open(
    timer: &Stepping,
    registers: &mut impl SharedPhyAccess,
    with_pre_delay: bool,
    sample: Sample,
) -> Result<OpenI2cXpdOutcome, Spent> {
    use oer_chips_esp32s31_hal::radio::phy::prelude::sample_sdm_deadline_counter;
    let mut transition = OpenI2cXpdTransition::new(with_pre_delay);
    loop {
        let completion = match transition.action() {
            OpenI2cXpdAction::ConfigurePreDelay => {
                crate::analog::i2c::configure_open_i2c_pre_delay(registers);
                OpenI2cXpdCompletion::PreDelayConfigured
            }
            OpenI2cXpdAction::DelayMicros(_) => OpenI2cXpdCompletion::DelayElapsed,
            OpenI2cXpdAction::ConfigurePowerAndPulse => {
                crate::analog::i2c::configure_open_i2c_power_and_pulse(registers);
                OpenI2cXpdCompletion::PowerAndPulseConfigured {
                    started_at_cycle: sample_sdm_deadline_counter(registers),
                }
            }
            OpenI2cXpdAction::CheckSdmDeadline {
                started_at_cycle,
                maximum_cycles,
            } => OpenI2cXpdCompletion::DeadlineObserved {
                expired: sample_sdm_deadline_counter(registers).wrapping_sub(started_at_cycle)
                    > maximum_cycles,
            },
            OpenI2cXpdAction::ReadSdmSample { address } => {
                OpenI2cXpdCompletion::SdmSample(match sample {
                    Sample::Prefix => {
                        read_value(counted(registers, PhyColdI2cRequest::read_byte(address))?)
                    }
                    Sample::Wake => {
                        crate::target_executor::read_i2c_direct(timer, registers, address)
                            .map_err(|_| Spent)?
                    }
                })
            }
            OpenI2cXpdAction::Complete(outcome) => return Ok(outcome),
        };
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

/// One opening's run against today's: the new run's stability and
/// commands.
fn opening(
    stable: Lock,
    host: Host,
    with_pre_delay: bool,
    sample: Sample,
) -> (Result<SdmStability, PhyFault>, usize) {
    let site = match sample {
        Sample::Prefix => WaitSite::ColdOpenI2c,
        Sample::Wake => WaitSite::WakeOpenI2c,
    };
    let compared = compare(
        MacMicros {
            step: MAC_STEP,
            rest: host.answers(sdm(stable)),
        },
        |log| {
            let timer = Stepping::default();
            on(log, |hardware| {
                today_open(&timer, hardware, with_pre_delay, sample)
            })
        },
        |log| {
            procedure(log, |timer, hardware, record| {
                if with_pre_delay {
                    run(procedure::open_i2c_xpd::<RomShortDelay, _>(
                        timer, hardware, record, site,
                    ))
                    .expect("the stepping timer takes every delay")
                } else {
                    procedure::open_i2c_power::<RomShortDelay, _>(timer, hardware, record, site)
                }
            })
        },
    );
    let (new, record, micros) = &compared.new;
    within(
        *micros,
        OPEN_I2C_POWER_BOUND,
        if with_pre_delay { 100 } else { 0 },
        compared.commands(),
    );
    let last = record.last().map(|last| (last.site, last.transaction));
    match (compared.agreement, &compared.today, new) {
        (Agreement::Same, Ok(OpenI2cXpdOutcome::Stable), Ok(SdmStability::Stable)) => {
            assert_eq!(*record, PhyRecord::Clean);
        }
        // Today's deadline on the MAC's counter outlasts the new poll's
        // count here; both end without the stable value. Today's ending
        // was a failure, the new one goes on (the approved departure) and
        // the record keeps the site.
        (
            Agreement::TodayWaitsLonger,
            Ok(OpenI2cXpdOutcome::TimedOut),
            Ok(SdmStability::NotSeen),
        ) => assert_eq!(last, Some((site, Transaction::SdmStable))),
        (agreement, today, Err(PhyFault::AnalogBus)) => {
            assert!(bus_fault_at(*record, site), "{record:?}");
            ends_on_the_bus(agreement, today);
        }
        (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
    }
    (*new, compared.commands())
}

#[test]
fn the_opening_makes_today_s_accesses_and_ends_as_today() {
    for (with_pre_delay, sample) in [
        (true, Sample::Prefix),
        (false, Sample::Prefix),
        (false, Sample::Wake),
    ] {
        let at = |stable| {
            opening(
                stable,
                Host::Idle(HostIdle::AtFirstRead),
                with_pre_delay,
                sample,
            )
        };
        // Stable at the first sample, at the fifth and at the poll's last;
        // never.
        assert_eq!(at(Lock::SeenAt(0)), (Ok(SdmStability::Stable), 1));
        assert_eq!(at(Lock::SeenAt(4)), (Ok(SdmStability::Stable), 5));
        assert_eq!(at(Lock::SeenAt(499)), (Ok(SdmStability::Stable), 500));
        assert_eq!(at(Lock::Never), (Ok(SdmStability::NotSeen), 500));
        // A fault at the first sample and at a later one.
        let mut ends = Vec::new();
        for host in hosts(3) {
            ends.push(opening(Lock::SeenAt(2), host, with_pre_delay, sample));
        }
        for end in [(Err(PhyFault::AnalogBus), 1), (Err(PhyFault::AnalogBus), 3)] {
            assert!(ends.contains(&end), "{sample:?} {end:?}: {ends:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// The temperature read.

/// How today's machine reached the bus: the direct path's one observation
/// settle for a whole transaction (`complete_temperature_direct`: the
/// registration's, the baseband's and the close's reads), or the step
/// engine's windows (the channel's and tracking's reads).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Transport {
    Direct,
    StepEngine,
}

/// The step engine's temperature edge, as `executor::step` ran it: a start
/// attempted once each microsecond of its 20 µs window and at its end, 21
/// attempts; a published command's completion sampled once each
/// microsecond of its 100 µs answer window, 100 samples.
fn stepped(
    registers: &mut impl SharedPhyAccess,
    transaction: &mut PhyColdI2cTransaction,
) -> Result<(), Spent> {
    const START_ATTEMPTS: u32 = 21;
    const ANSWER_SAMPLES: u32 = 100;
    loop {
        match transaction.action() {
            PhyColdI2cAction::Complete(_) => return Ok(()),
            PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                let mut attempts = 0;
                loop {
                    match transaction.start_target(registers) {
                        Ok(()) => break,
                        Err(PhyColdI2cError::BusyAtStart) => {
                            attempts += 1;
                            if attempts == START_ATTEMPTS {
                                return Err(Spent);
                            }
                        }
                        Err(error) => panic!("today's transaction starts: {error:?}"),
                    }
                }
            }
            _ => {
                let mut samples = 0;
                while transaction
                    .observe_target_edge(registers)
                    .expect("today's transaction takes its edges in order")
                    == PhyColdI2cObservation::StillPending
                {
                    samples += 1;
                    if samples == ANSWER_SAMPLES {
                        return Err(Spent);
                    }
                }
            }
        }
    }
}

/// Today's temperature machine over `transport`.
fn today_temperature(
    timer: &Stepping,
    registers: &mut impl SharedPhyAccess,
    transport: Transport,
) -> Result<Result<PhyTemperatureOutcome, PhyTemperatureFailure>, Spent> {
    let mut transition = PhyTemperatureTransition::new();
    loop {
        match transition.action() {
            PhyTemperatureAction::Complete(outcome) => return Ok(Ok(outcome)),
            PhyTemperatureAction::Failed(failure) => return Ok(Err(failure)),
            _ => {}
        }
        let completion = match PhyTemperatureExternalBinding::lower(transition.action())
            .expect("a nonterminal action lowers")
        {
            PhyTemperatureExternalBinding::I2c(mut binding) => {
                match transport {
                    Transport::Direct => {
                        let completed = crate::executor::wait::i2c::complete(
                            timer,
                            &mut binding,
                            PhyTemperatureI2cBinding::action,
                            |binding, action| {
                                match action {
                                    PhyColdI2cAction::StartRead { .. }
                                    | PhyColdI2cAction::StartWrite { .. } => {
                                        match binding.start_target(registers) {
                                            Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                                            Err(error) => {
                                                panic!("today's transaction starts: {error:?}")
                                            }
                                        }
                                    }
                                    PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                                    | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                                        binding
                                            .observe_target_edge(registers)
                                            .expect("today's transaction takes its edges in order");
                                    }
                                    PhyColdI2cAction::Complete(_) => {}
                                }
                                Ok::<(), core::convert::Infallible>(())
                            },
                        )
                        .unwrap_or_else(|never| match never {});
                        if !completed {
                            return Err(Spent);
                        }
                    }
                    Transport::StepEngine => stepped(registers, binding.transaction_mut())?,
                }
                binding
                    .into_completion()
                    .expect("a completed transaction completes its binding")
            }
            PhyTemperatureExternalBinding::Sample(binding) => binding.execute_target(registers),
        };
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

/// The sensor's DAC as the bus reads it.
fn dac(value: u8) -> impl Fn(Address, u32) -> Option<u8> + Copy {
    move |address, _| {
        let field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;
        (address == field.address()).then(|| field.place(value).expect("a DAC").apply(0))
    }
}

/// One temperature read's run against today's: the new run's end and
/// commands.
fn temperature_run(
    value: u8,
    code: u8,
    host: Host,
    transport: Transport,
) -> (Result<PhyTemperatureOutcome, PhyFault>, usize) {
    let site = WaitSite::ChannelTemperature;
    let compared = compare(
        SensorCode {
            code,
            rest: host.answers(dac(value)),
        },
        |log| {
            let timer = Stepping::default();
            on(log, |hardware| {
                today_temperature(&timer, hardware, transport)
            })
        },
        |log| {
            procedure(log, |timer, hardware, record| {
                temperature::temperature(timer, hardware, record, site)
            })
        },
    );
    let (new, record, micros) = &compared.new;
    within(*micros, TEMPERATURE_BOUND, 0, compared.commands());
    match (compared.agreement, &compared.today, new) {
        (Agreement::Same, Ok(Ok(today)), Ok(new)) => {
            assert_eq!(today, new);
            assert_eq!(*record, PhyRecord::Clean);
        }
        // The direct path holds a whole transaction in one observation
        // settle: a host that answers within each wait's own settle but
        // past the transaction's one ends today's read spent and the new
        // one done.
        (Agreement::NewWaitsLonger, Err(Spent), Ok(_)) if transport == Transport::Direct => {
            assert_eq!(*record, PhyRecord::Clean);
        }
        (
            Agreement::Same,
            Ok(Err(PhyTemperatureFailure::InvalidDac(today))),
            Err(PhyFault::TemperatureDac),
        ) => {
            assert_eq!(*today, value);
            assert_eq!(
                record.last().map(|last| (last.site, last.transaction)),
                Some((site, Transaction::TemperatureDac(value)))
            );
        }
        (agreement, today, Err(PhyFault::AnalogBus)) => {
            assert!(bus_fault_at(*record, site), "{record:?}");
            match (agreement, today) {
                (Agreement::TodayWaitsLonger, _)
                | (Agreement::Same | Agreement::NewWaitsLonger, Err(Spent)) => {}
                (agreement, today) => {
                    panic!("{agreement:?}: today {today:?}, the new run on the bus")
                }
            }
        }
        (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
    }
    (*new, compared.commands())
}

#[test]
fn the_temperature_makes_today_s_accesses_and_ends_as_today() {
    let outcome = |temperature, sensor_index, next_dac| {
        Ok(PhyTemperatureOutcome {
            temperature,
            sensor_index,
            next_dac,
        })
    };
    for transport in [Transport::Direct, Transport::StepEngine] {
        let at = |value, code| {
            temperature_run(value, code, Host::Idle(HostIdle::AtFirstRead), transport)
        };
        // A table DAC, the temperature in its range: the DAC's read alone.
        assert_eq!(at(15, 100), (outcome(23, 2, 15), 1));
        // Out of its range above and below: the range's DAC written.
        assert_eq!(at(15, 255), (outcome(91, 2, 7), 3));
        assert_eq!(at(15, 0), (outcome(-20, 2, 11), 3));
        // The reset DAC: primed to the first range's, then in and out of it.
        assert_eq!(at(0, 100), (outcome(79, 0, 5), 3));
        assert_eq!(at(0, 0), (outcome(35, 0, 15), 5));
        // A DAC outside the table: the hardware's fault, nothing sampled.
        assert_eq!(at(9, 100), (Err(PhyFault::TemperatureDac), 1));
        // A fault at each of the five commands.
        let mut ends = Vec::new();
        for host in hosts(5) {
            ends.push(temperature_run(0, 0, host, transport));
        }
        for commands in 1..=5 {
            assert!(
                ends.contains(&(Err(PhyFault::AnalogBus), commands)),
                "{transport:?} {commands}: {ends:?}"
            );
        }
    }
}

/// The named difference: a bus that answers a command between the new
/// wait's 20 µs and the step engine's 100 µs ends today's read done and the
/// new one at the bus.
#[test]
fn a_bus_answering_between_20_and_100_us_ends_the_new_read_at_the_bus() {
    let today = Cell::new(None);
    let compared = compare(
        SensorCode {
            code: 100,
            rest: Host::Idle(HostIdle::AfterEachCommand(50)).answers(dac(15)),
        },
        |log| {
            let timer = Stepping::default();
            today.set(Some(on(log, |hardware| {
                today_temperature(&timer, hardware, Transport::StepEngine)
            })));
        },
        |log| {
            procedure(log, |timer, hardware, record| {
                temperature::temperature(timer, hardware, record, WaitSite::ChannelTemperature)
            })
        },
    );
    assert_eq!(compared.agreement, Agreement::TodayWaitsLonger);
    assert!(matches!(today.get(), Some(Ok(Ok(_)))), "{:?}", today.get());
    assert_eq!(compared.new.0, Err(PhyFault::AnalogBus));
}
