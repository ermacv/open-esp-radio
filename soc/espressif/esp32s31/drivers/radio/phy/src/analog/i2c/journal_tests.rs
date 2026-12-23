//! The RF-init prefix's analog procedures on the journal of register
//! accesses, over the analog master's model: each order against the
//! vendor's, written out as HAL operations on a second journal; the poll
//! each runs and its record, the fault at each command and each bound,
//! read from the model, the record and the timer.

use core::cell::{Cell, RefCell};
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use std::vec::Vec;

use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs_by};
use oer_portable_time_model::VirtualCounter;
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyAdcRate;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyFilterDcapInputs;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyI2cConfigurationOperation;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::PhyI2cInitializationStageOneInputs;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::RoutedCommand;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use super::{
    Address, CHARGE_PUMP_BOUND, FilterDcapParameters, OPEN_I2C_POWER_BOUND,
    PHY_I2C_SDM_STABLE_VALUE, PhyRfInitParameterSnapshot, RC_CALIBRATION_BOUND, SdmStability,
    adc_rate, analog_i2c, configuration_bound, filter_dcap, i2c_configuration, i2c_init1,
    open_i2c_power, open_i2c_xpd, rc_calibration, read_parameter_18e, read_sar2_initial_code,
    rfpll_charge_pump,
};
use crate::{
    analog::rfpll::journal_tests::{
        COMMAND_LONGEST, LOCK_SETTLE_LONGEST, OBSERVATION_BOUND, SAMPLE_PAST,
    },
    fault::PhyFault,
    journal_runs::{Mark, Marking, poll, settle, wait},
    record::{PhyRecord, Transaction, WaitSite},
};
use oer_soc_espressif_esp32s31_testing_models::regions;

/// A timer over a run's time: each sample of its settle counter moves it
/// a microsecond, and its waits end at once at their deadline, the time
/// moved to it and each wait kept.
struct Ticking<'t> {
    time: &'t VirtualCounter,
    delays: RefCell<Vec<u64>>,
}

impl<'t> Ticking<'t> {
    fn over(time: &'t VirtualCounter) -> Self {
        Self {
            time,
            delays: RefCell::new(Vec::new()),
        }
    }
}

impl oer_portable_time_contracts_clock::Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.time.now()))
    }
}

impl oer_portable_time_contracts_clock::Timer for Ticking<'_> {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        let ahead = at.as_micros().saturating_sub(u64::from(self.time.now()));
        self.delays.borrow_mut().push(ahead);
        self.time
            .advance(u32::try_from(ahead).expect("a test's wait fits the run's time"));
        core::future::ready(())
    }
}

impl oer_portable_time_contracts_settle::SettleCounter for Ticking<'_> {
    fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        self.time.sample()
    }
}

impl crate::wait::WaitTally for Ticking<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: u64,
    ) {
    }
}

/// Poll `future` to its end: every wait of the test's timers is ready at
/// once.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("every wait of the test's timers is ready"),
    }
}

/// The models of a run: the analog master as `script` says over the
/// devices of `space`; PBUS idle and the baseband enabled, which these
/// procedures do not reach.
type Devices<S> = PhyDevices<AsWritten, S>;

fn devices<S: AnalogSpace>(script: HostScript, space: S) -> Devices<S> {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, space),
        AsWritten,
    )
}

type Hardware<'h, 'a, S, M> = SensedHardware<'h, JournalPlacement<'a, Devices<S>, M>>;

/// What a run ended in: its result, its record, the timer's microseconds
/// and delays, and its journal with the models after it.
struct Run<T, S: AnalogSpace> {
    result: Result<T, PhyFault>,
    record: PhyRecord,
    micros: u64,
    delays: Vec<u64>,
    log: JournalLog<Devices<S>>,
}

impl<T, S: AnalogSpace> Run<T, S> {
    fn analog(&self) -> &AnalogMaster<S> {
        &self.log.answers().analog
    }

    /// The commands the run published.
    fn commands(&self) -> usize {
        self.analog().commands()
    }

    fn last_wait(&self) -> Option<(WaitSite, Transaction)> {
        self.record.last().map(|last| (last.site, last.transaction))
    }

    /// The run ended at the bus, with `commands` published, the last read
    /// of a host busy, and the record names `site`.
    fn ends_at_the_bus(&self, commands: usize, site: WaitSite) {
        assert!(matches!(self.result, Err(PhyFault)));
        assert_eq!(self.commands(), commands);
        assert_eq!(self.analog().busy_at_last_read(), Some(true));
        assert!(
            matches!(self.last_wait(), Some((last, Transaction::AnalogBus(_))) if last == site),
            "{:?}",
            self.record
        );
    }
}

/// `procedure` over the chip's blocks on a journal of `devices`.
fn on<T, S: AnalogSpace>(
    devices: Devices<S>,
    procedure: impl FnOnce(
        &Ticking<'_>,
        &mut Hardware<'_, '_, S, Unmarked>,
        &mut PhyRecord,
    ) -> Result<T, PhyFault>,
) -> Run<T, S> {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let (result, delays) = {
        let timer = Ticking::over(log.time());
        let result = with_sensed_hardware(&log, memories, |hardware| {
            procedure(&timer, hardware, &mut record)
        })
        .expect("each memory holds its block's window");
        (result, timer.delays.take())
    };
    Run {
        result,
        record,
        micros: u64::from(log.time().now()),
        delays,
        log,
    }
}

/// `body` over the chip's blocks on `log`, its settles and waits marked.
fn marked<T, S: AnalogSpace>(
    log: &mut JournalLog<Devices<S>, Mark>,
    body: impl FnOnce(&Marking<'_, Devices<S>>, &mut Hardware<'_, '_, S, Mark>) -> T,
) -> T {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Marking::new(log);
    with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
        .expect("each memory holds its block's window")
}

/// `procedure` and `expected`, each on a journal of its own over fresh
/// models of `make`, make the same bus commands, direct accesses, settles
/// and waits in the same order: the bus's view of each record, a
/// difference named by the expectation's step.
fn same_order<S: AnalogSpace>(
    make: impl Fn() -> Devices<S>,
    procedure: impl FnOnce(&Marking<'_, Devices<S>>, &mut Hardware<'_, '_, S, Mark>),
    expected: impl FnOnce(&Marking<'_, Devices<S>>, &mut Hardware<'_, '_, S, Mark>),
) {
    assert_eq!(
        compare_runs_by(
            make,
            bus_view,
            |log| marked(log, procedure),
            |log| marked(log, expected),
        ),
        None
    );
}

/// The byte every analog read finds.
const ANSWERED: u8 = 0b1010_0101;

/// The models with the hosts idle as `idle` says, every register read as
/// written, [`ANSWERED`] before.
fn idle(idle: HostIdle) -> Devices<AnalogAsWritten> {
    devices(HostScript::Idle(idle), AnalogAsWritten::new(ANSWERED))
}

/// The models with the hosts idle for the commands before `command` and
/// busy from it on, every register read as written, [`ANSWERED`] before.
fn stuck(command: usize) -> Devices<AnalogAsWritten> {
    devices(
        HostScript::StuckFrom(command),
        AnalogAsWritten::new(ANSWERED),
    )
}

/// The new run spun within `bound`: each settle and each wait may end a
/// sample past its limit.
fn within(micros: u64, bound: u64, waits: u64) {
    assert!(
        micros <= bound + waits * SAMPLE_PAST,
        "{micros} µs against {bound} µs and {waits} waits"
    );
}

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// `byte` read by the bus's byte read, its wait the observation's.
fn read_byte<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Mark>,
    address: Address,
) -> u8 {
    analog_bus::read_byte(
        analog_master(hardware),
        routed(address).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the host idles")
}

/// `field` read by the bus's field read.
fn read_field<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Mark>,
    field: super::Field,
) -> u8 {
    analog_bus::read_field(
        analog_master(hardware),
        routed_field(field).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the host idles")
}

/// `value` written to `field` by the bus's field write.
fn write_field<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Mark>,
    field: super::Field,
    value: u8,
) {
    analog_bus::write_field(
        analog_master(hardware),
        routed_field(field)
            .expect("a host serves the block")
            .place(value)
            .expect("the value fits its field"),
        poll(counter, OBSERVATION),
    )
    .expect("the host idles");
}

// ---------------------------------------------------------------------------
// The configuration operations.

const SITE: WaitSite = WaitSite::ColdI2cConfiguration;
const FILTER: FilterDcapParameters = FilterDcapParameters::new(0x12, 0x34, 0x3a, 0x56, 0x87);
const SNAPSHOT: PhyRfInitParameterSnapshot = PhyRfInitParameterSnapshot::new(
    crate::analog::i2c::RcCalibration::with_filter_dcap(FILTER),
    0x55,
);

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

/// The HAL's table of `operation`, walked as the vendor's leaves walk it:
/// each step one bus transaction, a read's byte dropped. The table's
/// entries are the HAL's commands (`radio/phy/i2c/commands.rs`); the
/// subject here is the walk, each step a whole transaction with its waits.
fn the_table<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Mark>,
    operation: PhyI2cConfigurationOperation,
) {
    for index in 0..=u8::MAX {
        let Some(step) = operation.command(index) else {
            break;
        };
        let poll = poll(counter, OBSERVATION);
        let master = analog_master(hardware);
        match step {
            RoutedCommand::Read(byte) => analog_bus::read_byte(master, byte, poll).map(|_| ()),
            RoutedCommand::Write(byte, value) => analog_bus::write_byte(master, byte, value, poll),
            RoutedCommand::Modify(value) => analog_bus::write_field(master, value, poll),
        }
        .expect("the host idles");
    }
}

fn configuration<S: AnalogSpace>(
    devices: Devices<S>,
    operation: PhyI2cConfigurationOperation,
) -> Run<(), S> {
    on(devices, |timer, hardware, record| {
        i2c_configuration(timer, hardware, operation, record, SITE)
    })
}

#[test]
fn a_configuration_runs_its_table_s_commands_in_order_each_a_whole_transaction() {
    for (operation, commands) in operations().into_iter().zip([2, 3, 6, 3, 2, 2, 18, 26]) {
        for host in [
            HostIdle::AtFirstRead,
            HostIdle::AfterEachCommand(oer_portable_time_values::Duration::from_micros(5)),
        ] {
            same_order(
                || idle(host),
                |counter, hardware| {
                    let mut record = PhyRecord::CLEAN;
                    i2c_configuration(counter, hardware, operation, &mut record, SITE)
                        .expect("the hosts idle");
                    assert_eq!(record, PhyRecord::CLEAN);
                },
                |counter, hardware| the_table(counter, hardware, operation),
            );
        }
        // Each byte's command one, each field's two: the table's length.
        let run = configuration(idle(HostIdle::AtFirstRead), operation);
        assert_eq!(run.result, Ok(()), "{operation:?}");
        assert_eq!(run.commands(), commands, "{operation:?}");
    }
}

#[test]
fn a_configuration_stops_at_each_command_and_records_it() {
    for operation in operations() {
        let commands = configuration(idle(HostIdle::AtFirstRead), operation).commands();
        for command in 0..commands {
            configuration(stuck(command), operation).ends_at_the_bus(command + 1, SITE);
        }
    }
}

#[test]
fn a_configuration_s_bound_is_its_commands_each_wait_at_its_longest() {
    for operation in operations() {
        let run = configuration(idle(HostIdle::AtFirstRead), operation);
        assert_eq!(
            run.commands() as u64 * COMMAND_LONGEST,
            configuration_bound(operation).as_micros(),
            "{operation:?}"
        );
        for host in HostIdle::every_for(OBSERVATION_BOUND) {
            let run = configuration(idle(host), operation);
            let waits = run.commands() as u64 * super::COMMAND_WAITS;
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
    use analog_i2c::bbpll::rstb_div_adc::{ADC_RATE_CONFIGURATION, AdcRateConfiguration};
    for (rate, code) in [
        (PhyAdcRate::High, AdcRateConfiguration::High),
        (PhyAdcRate::Low, AdcRateConfiguration::Low),
    ] {
        let field = routed_field(ADC_RATE_CONFIGURATION)
            .expect("a host serves the block")
            .place(code.code());
        // ROM `phy_adc_rate_set`: the BBPLL's rate field, then the two
        // front-end bits.
        same_order(
            || idle(HostIdle::AtFirstRead),
            |counter, hardware| {
                let mut record = PhyRecord::CLEAN;
                adc_rate(counter, hardware, rate, &mut record, SITE).expect("the hosts idle");
            },
            |counter, hardware| {
                counter.label("phy_adc_rate_set: the rate's field");
                analog_bus::write_field(analog_master(hardware), field, poll(counter, OBSERVATION))
                    .expect("the host idles");
                counter.label("phy_adc_rate_set: its two registers");
                hardware.configure_adc_rate(rate);
            },
        );
        // A fault at either command of the field ends the procedure there:
        // the registers are not written.
        for command in 0..2 {
            same_order(
                || stuck(command),
                |counter, hardware| {
                    let mut record = PhyRecord::CLEAN;
                    assert_eq!(
                        adc_rate(counter, hardware, rate, &mut record, SITE),
                        Err(PhyFault)
                    );
                },
                |counter, hardware| {
                    assert!(
                        analog_bus::write_field(
                            analog_master(hardware),
                            field,
                            poll(counter, OBSERVATION)
                        )
                        .is_err()
                    );
                },
            );
            on(stuck(command), |timer, hardware, record| {
                adc_rate(timer, hardware, rate, record, SITE)
            })
            .ends_at_the_bus(command + 1, SITE);
        }
    }
}

#[test]
fn the_filter_and_i2c_init1_are_their_tables_over_their_parameters() {
    // The parameters as the HAL's inputs take them, written out: the
    // filter's five, and the first stage's 0x18e and 0xee.
    let filter = PhyI2cConfigurationOperation::FilterDcap(PhyFilterDcapInputs::new(
        0x12, 0x34, 0x3a, 0x56, 0x87,
    ));
    let init1 = PhyI2cConfigurationOperation::InitializationStageOne(
        PhyI2cInitializationStageOneInputs::new(0x55, 0x56),
    );
    same_order(
        || idle(HostIdle::AtFirstRead),
        |counter, hardware| {
            let mut record = PhyRecord::CLEAN;
            filter_dcap(counter, hardware, FILTER, &mut record, SITE).expect("the hosts idle");
        },
        |counter, hardware| the_table(counter, hardware, filter),
    );
    same_order(
        || idle(HostIdle::AtFirstRead),
        |counter, hardware| {
            let mut record = PhyRecord::CLEAN;
            i2c_init1(counter, hardware, SNAPSHOT, &mut record, SITE).expect("the hosts idle");
        },
        |counter, hardware| the_table(counter, hardware, init1),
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

/// The charge pump's value byte is read whole; the SAR2's initial code is
/// a field of its byte. Each ends at its bus's stuck command.
#[test]
fn the_prefix_s_reads_read_their_byte_and_their_field() {
    let field =
        analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR;
    let found = Cell::new(None);
    same_order(
        || idle(HostIdle::AtFirstRead),
        |counter, hardware| {
            let mut record = PhyRecord::CLEAN;
            found.set(Some(read_parameter_18e(
                counter,
                hardware,
                &mut record,
                SITE,
            )));
        },
        |counter, hardware| {
            read_byte(
                counter,
                hardware,
                analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS,
            );
        },
    );
    assert_eq!(found.get(), Some(Ok(ANSWERED)));
    on(stuck(0), |timer, hardware, record| {
        read_parameter_18e(timer, hardware, record, SITE)
    })
    .ends_at_the_bus(1, SITE);

    let found = Cell::new(None);
    same_order(
        || idle(HostIdle::AtFirstRead),
        |counter, hardware| {
            let mut record = PhyRecord::CLEAN;
            found.set(Some(read_sar2_initial_code(
                counter,
                hardware,
                &mut record,
                SITE,
            )));
        },
        |counter, hardware| {
            read_field(counter, hardware, field);
        },
    );
    assert_eq!(found.get(), Some(Ok(field.extract(ANSWERED))));
    on(stuck(0), |timer, hardware, record| {
        read_sar2_initial_code(timer, hardware, record, SITE)
    })
    .ends_at_the_bus(1, SITE);
}

// ---------------------------------------------------------------------------
// The RC calibration.

const RC_SITE: WaitSite = WaitSite::ColdRcCalibration;
const RC_RESULT: u8 = 0x2a;

/// The RC calibration's registers: its result reads `RC_RESULT` in its
/// field over `fill` once the procedure's own delay has passed since the
/// last write of the pulse's register (the pulse's rise), and `fill`
/// before; every other register reads `fill`, whatever was written.
struct Rc {
    fill: u8,
    pulse_at: Cell<Option<oer_portable_machine_model::RunInstant>>,
}

impl Rc {
    const fn new(fill: u8) -> Self {
        Self {
            fill,
            pulse_at: Cell::new(None),
        }
    }
}

impl AnalogSpace for Rc {
    fn written(&self, address: Address, _: u8, now: oer_portable_machine_model::RunInstant) {
        if address == analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_PULSE.address() {
            self.pulse_at.set(Some(now));
        }
    }

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        let field = analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT;
        // SOURCE: `super::procedure::RC_DELAY_MICROS`, the vendor's 100 µs
        // between the pulse and the result.
        let settled = self.pulse_at.get().is_some_and(|at| {
            now.checked_duration_since(at)
                .is_some_and(|passed| passed.as_micros() >= 100)
        });
        if address == field.address() && settled {
            field
                .place(RC_RESULT)
                .expect("fits its field")
                .apply(self.fill)
        } else {
            self.fill
        }
    }
}

fn rc<S: AnalogSpace>(devices: Devices<S>) -> Run<crate::analog::i2c::RcCalibration, S> {
    on(devices, |timer, hardware, record| {
        run(rc_calibration::<_>(timer, hardware, record, RC_SITE))
    })
}

#[test]
fn the_rc_calibration_pulses_waits_its_delay_reads_its_result_and_ends() {
    let done = rc(devices(HostScript::Idle(HostIdle::AtFirstRead), Rc::new(0)));
    assert_eq!(
        done.result,
        Ok(crate::analog::i2c::RcCalibration::of(RC_RESULT))
    );
    assert_eq!(done.record, PhyRecord::CLEAN);
    assert_eq!(done.delays, [100]);
    // Six field writes and the result's read.
    assert_eq!(done.commands(), 13);
    // The delay lies between the start's writes and the result's read.
    for (command, delays) in [(0, 0), (7, 0), (8, 1), (12, 1)] {
        let run = rc(devices(HostScript::StuckFrom(command), Rc::new(0)));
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
fn the_rc_calibration_runs_the_rom_s_order() {
    // Two fills, each the other's complement: a write of one field over
    // another's byte differs from the right one in at least one fill.
    for fill in [ANSWERED, !ANSWERED] {
        same_order(
            || devices(HostScript::Idle(HostIdle::AtFirstRead), Rc::new(fill)),
            |counter, hardware| {
                let mut record = PhyRecord::CLEAN;
                let result = run(rc_calibration::<_>(counter, hardware, &mut record, RC_SITE));
                assert_eq!(result.map(|rc| rc.result()), Ok(RC_RESULT));
            },
            |counter, hardware| {
                counter.label("phy_get_rc_dout: the dout path, the enable, the pulse");
                for (field, value) in RC_START_WRITES {
                    write_field(counter, hardware, field, value);
                }
                counter.label("phy_get_rc_dout: its 100 µs");
                wait(counter, 100);
                counter.label("phy_get_rc_dout: the result");
                read_field(
                    counter,
                    hardware,
                    analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT,
                );
                counter.label("phy_get_rc_dout: the dout path and the enable cleared");
                for (field, value) in RC_END_WRITES {
                    write_field(counter, hardware, field, value);
                }
            },
        );
    }
}

#[test]
fn the_rc_calibration_s_bound_is_its_commands_each_wait_at_its_longest() {
    let done = rc(devices(HostScript::Idle(HostIdle::AtFirstRead), Rc::new(0)));
    assert_eq!(
        done.commands() as u64 * COMMAND_LONGEST,
        RC_CALIBRATION_BOUND.as_micros()
    );
    for host in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = rc(devices(HostScript::Idle(host), Rc::new(0)));
        let waits = run.commands() as u64 * super::COMMAND_WAITS;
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

/// When a device's state reads reached: from this long after its start
/// on the run's time, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lock {
    After(Duration),
    Never,
}

impl Lock {
    /// Reached at `now`, started at `start`; never before a start.
    fn reached(
        self,
        now: oer_portable_machine_model::RunInstant,
        start: Option<oer_portable_machine_model::RunInstant>,
    ) -> bool {
        match (self, start) {
            (Lock::After(after), Some(start)) => now
                .checked_duration_since(start)
                .is_some_and(|passed| passed.as_micros() >= after.as_micros()),
            _ => false,
        }
    }
}

/// `micros` microseconds.
const fn micros(micros: u64) -> Duration {
    Duration::from_micros(micros)
}

/// The value's byte as the bus reads it before the run writes it: its
/// other lanes set, its field clear.
const VALUE_BYTE: u8 = 0xe0;

/// The charge pump: its value's byte as written, [`VALUE_BYTE`] before; its
/// status with the lock as `lock` says, from the last write of the
/// calibration's byte, and the result `result`. Every other register reads
/// [`ANSWERED`].
///
/// SOURCE: ROM_REV0_PHY_RFPLL_CHGP_CAL (`phy_rfpll_chgp_cal`): the
/// calibration starts at its pulse's rising edge, the last write of that
/// byte before the lock poll; the lock is polled after it.
struct Pump {
    lock: Lock,
    result: u8,
    /// The status's reads so far.
    status_reads: Cell<u32>,
    /// The value's byte as last written; none before.
    value: Cell<Option<u8>>,
    /// When the calibration's byte was last written; none before.
    pulsed_at: Cell<Option<oer_portable_machine_model::RunInstant>>,
}

fn pump(lock: Lock, result: u8) -> Pump {
    Pump {
        lock,
        result,
        status_reads: Cell::new(0),
        value: Cell::new(None),
        pulsed_at: Cell::new(None),
    }
}

impl AnalogSpace for Pump {
    fn written(&self, address: Address, byte: u8, now: oer_portable_machine_model::RunInstant) {
        if address == analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS {
            self.value.set(Some(byte));
            self.pulsed_at.set(Some(now));
        }
    }

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        use analog_i2c::rfpll::charge_pump_lock_status::{
            ADDRESS, CHARGE_PUMP_LOCK_STATUS, CHARGE_PUMP_RESULT,
        };
        if address == analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS {
            return self.value.get().unwrap_or(VALUE_BYTE);
        }
        if address != ADDRESS {
            return ANSWERED;
        }
        self.status_reads
            .set(self.status_reads.get().saturating_add(1));
        let locked = self.lock.reached(now, self.pulsed_at.get());
        let lock = CHARGE_PUMP_LOCK_STATUS
            .place(u8::from(locked))
            .expect("one bit");
        let result = CHARGE_PUMP_RESULT
            .place(self.result)
            .expect("the result fits its field");
        result.apply(lock.apply(0))
    }
}

fn charge_pump<S: AnalogSpace>(
    devices: Devices<S>,
) -> Run<crate::analog::i2c::RfpllChargePumpOutcome, S> {
    on(devices, |timer, hardware, record| {
        rfpll_charge_pump::<_>(timer, hardware, record, PUMP_SITE)
    })
}

/// A lock read's time after the one before it, or after the pulse: its
/// 20 µs settle, the settle's start sample and the read's command over a
/// host idle at its first observation, 3 µs (the read publishes its
/// command at once, as the ROM's leaf: no sample before it).
const LOCK_READ_PERIOD: u64 = 23;

/// The run's time at which lock read `n`, from 1, observes the status.
const fn lock_read_at(n: u64) -> u64 {
    n * LOCK_READ_PERIOD
}

#[test]
fn the_charge_pump_polls_its_lock_and_goes_on_without_it() {
    // The lock read `n` falls `n` periods after the pulse: a lock from that
    // time on is seen by it, a lock a microsecond later by the next.
    for (lock, observed, lock_reads) in [
        (Lock::After(micros(0)), true, 1),
        (Lock::After(micros(lock_read_at(1))), true, 1),
        (Lock::After(micros(lock_read_at(1) + 1)), true, 2),
        (Lock::After(micros(lock_read_at(5))), true, 5),
        (Lock::After(micros(lock_read_at(100))), true, 100),
        (Lock::After(micros(lock_read_at(100) + 1)), false, 100),
        (Lock::Never, false, 100),
    ] {
        let run = charge_pump(devices(
            HostScript::Idle(HostIdle::AtFirstRead),
            pump(lock, 3),
        ));
        let outcome = run.result.expect("a lock not seen goes on");
        assert_eq!(outcome.lock_observed, observed, "{lock:?}");
        assert_eq!(run.commands(), 12 + lock_reads, "{lock:?}");
        // The lock reads, and the result's read, of the status byte.
        assert_eq!(
            run.analog().space().status_reads.get(),
            u32::try_from(lock_reads + 1).expect("small"),
            "{lock:?}"
        );
        assert_eq!(
            run.last_wait(),
            (!observed).then_some((PUMP_SITE, Transaction::ChargePumpLock)),
            "{lock:?}"
        );
        // Each lock read follows its 20 µs settle.
        assert!(run.micros >= lock_reads as u64 * 20, "{lock:?}");
        // The parameter is the value's byte as read back last: the byte
        // the run wrote there.
        assert_eq!(
            Some(outcome.parameter_18e),
            run.analog().space().value.get(),
            "{lock:?}"
        );
    }
}

#[test]
fn the_charge_pump_runs_the_rom_s_order() {
    use analog_i2c::rfpll::{
        charge_pump_calibration_enable::{
            ADDRESS as VALUE_ADDRESS, CHARGE_PUMP_CALIBRATION_ENABLE,
            CHARGE_PUMP_CALIBRATION_PULSE, CHARGE_PUMP_VALUE,
        },
        charge_pump_lock_status::{CHARGE_PUMP_LOCK_STATUS, CHARGE_PUMP_RESULT},
    };
    // The lock seen at its third read; the result 3, so the value
    // 3 · 7 / 6 + 9 = 12.
    same_order(
        || {
            devices(
                HostScript::Idle(HostIdle::AtFirstRead),
                pump(Lock::After(micros(lock_read_at(3))), 3),
            )
        },
        |counter, hardware| {
            let mut record = PhyRecord::CLEAN;
            let outcome = rfpll_charge_pump::<_>(counter, hardware, &mut record, PUMP_SITE)
                .expect("the hosts idle");
            assert!(outcome.lock_observed);
        },
        |counter, hardware| {
            counter.label("phy_rfpll_chgp_cal: the enable cleared, the pulse");
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_ENABLE, 0);
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_PULSE, 0);
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_PULSE, 1);
            counter.label("phy_rfpll_chgp_cal: the lock, each read after 20 µs");
            for _ in 0..3 {
                settle(counter, 20);
                read_field(counter, hardware, CHARGE_PUMP_LOCK_STATUS);
            }
            counter.label("phy_rfpll_chgp_cal: the result, the enable, the value");
            read_field(counter, hardware, CHARGE_PUMP_RESULT);
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_ENABLE, 1);
            write_field(counter, hardware, CHARGE_PUMP_VALUE, 12);
            counter.label("phy_rfpll_chgp_cal: the value's byte read back");
            read_byte(counter, hardware, VALUE_ADDRESS);
        },
    );
}

#[test]
fn the_charge_pump_writes_its_adjusted_value_at_most_the_field_s_largest() {
    let value = analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE;
    // `v · 7 / 6 + 9`, at most 0x1f.
    for (result, adjusted) in [(0, 9), (3, 12), (18, 30), (19, 31), (20, 31), (0x1f, 31)] {
        let run = charge_pump(devices(
            HostScript::Idle(HostIdle::AtFirstRead),
            pump(Lock::After(micros(0)), result),
        ));
        assert!(run.result.is_ok());
        let byte = run
            .analog()
            .space()
            .value
            .get()
            .expect("the run wrote the value's byte");
        assert_eq!(value.extract(byte), adjusted, "{result}");
    }
}

#[test]
fn the_charge_pump_stops_at_each_command_and_records_it() {
    let commands = 12 + 2;
    for command in 0..commands {
        charge_pump(devices(
            HostScript::StuckFrom(command),
            // Seen at its second read.
            pump(Lock::After(micros(lock_read_at(2))), 3),
        ))
        .ends_at_the_bus(command + 1, PUMP_SITE);
    }
}

#[test]
fn the_charge_pump_s_bound_is_its_settles_and_commands_each_at_its_longest() {
    let longest = charge_pump(devices(
        HostScript::Idle(HostIdle::AtFirstRead),
        pump(Lock::Never, 3),
    ));
    let commands = longest.commands() as u64;
    assert_eq!(
        100 * LOCK_SETTLE_LONGEST + commands * COMMAND_LONGEST,
        CHARGE_PUMP_BOUND.as_micros()
    );
    for host in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = charge_pump(devices(HostScript::Idle(host), pump(Lock::Never, 3)));
        let waits = 100 + run.commands() as u64 * super::COMMAND_WAITS;
        within(run.micros, CHARGE_PUMP_BOUND.as_micros(), waits);
    }
}

// ---------------------------------------------------------------------------
// The analog supply's opening.

/// The SDM: its sample reads stable as `stable` says, from the run's start,
/// which stands for the opening's pulse: the SDM's start is a direct
/// register write the analog space does not see, and the run's first act.
/// Every other register reads [`ANSWERED`].
struct Sdm {
    stable: Lock,
    /// The sample's reads so far.
    samples: Cell<u32>,
}

fn sdm(stable: Lock) -> Sdm {
    Sdm {
        stable,
        samples: Cell::new(0),
    }
}

impl AnalogSpace for Sdm {
    fn written(&self, _: Address, _: u8, _: oer_portable_machine_model::RunInstant) {}

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        if address != analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() {
            return ANSWERED;
        }
        self.samples.set(self.samples.get().saturating_add(1));
        if self
            .stable
            .reached(now, Some(oer_portable_machine_model::RunInstant::EPOCH))
        {
            PHY_I2C_SDM_STABLE_VALUE
        } else {
            !PHY_I2C_SDM_STABLE_VALUE
        }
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

fn opening<S: AnalogSpace>(devices: Devices<S>, opening: Opening) -> Run<SdmStability, S> {
    let site = WaitSite::ColdOpenI2c;
    on(devices, |timer, hardware, record| match opening {
        Opening::Whole => run(open_i2c_xpd::<_>(timer, hardware, record, site)),
        Opening::Power => open_i2c_power::<_>(timer, hardware, record, site),
    })
}

/// A sample's time after the one before it: the 20 µs hold, the hold's
/// start sample and the sample's command over a host idle at its first
/// observation, 3 µs (no sample before the command, as the ROM's leaf).
const SAMPLE_PERIOD: u64 = 23;

/// The run's time of the opening's sample `n`, from 1: the whole opening's
/// first sample follows 100 µs of its earlier steps, the power's at once;
/// each sample's command observes the host as it is written (the read
/// publishes its command at once, as the ROM's leaf).
const fn sample_at(kind: Opening, n: u64) -> u64 {
    let first = match kind {
        Opening::Whole => 100,
        Opening::Power => 0,
    };
    first + (n - 1) * SAMPLE_PERIOD
}

#[test]
fn the_sdm_poll_samples_until_stable_and_goes_on_without_it() {
    for kind in [Opening::Whole, Opening::Power] {
        // A sample sees the SDM stable from its own time on; a time a
        // microsecond later is seen by the next sample.
        for (stable, stability, samples) in [
            (Lock::After(micros(0)), SdmStability::Stable, 1),
            (
                Lock::After(micros(sample_at(kind, 1))),
                SdmStability::Stable,
                1,
            ),
            (
                Lock::After(micros(sample_at(kind, 1) + 1)),
                SdmStability::Stable,
                2,
            ),
            (
                Lock::After(micros(sample_at(kind, 5))),
                SdmStability::Stable,
                5,
            ),
            (
                Lock::After(micros(sample_at(kind, 500))),
                SdmStability::Stable,
                500,
            ),
            (
                Lock::After(micros(sample_at(kind, 500) + 1)),
                SdmStability::NotSeen,
                500,
            ),
            (Lock::Never, SdmStability::NotSeen, 500),
        ] {
            let run = opening(
                devices(HostScript::Idle(HostIdle::AtFirstRead), sdm(stable)),
                kind,
            );
            assert_eq!(run.result, Ok(stability), "{kind:?} {stable:?}");
            // Each sample one read of the SDM's byte, and no other command.
            assert_eq!(run.commands(), samples, "{kind:?} {stable:?}");
            assert_eq!(
                run.analog().space().samples.get(),
                u32::try_from(samples).expect("small"),
                "{kind:?} {stable:?}"
            );
            assert_eq!(
                run.last_wait(),
                (stability == SdmStability::NotSeen)
                    .then_some((WaitSite::ColdOpenI2c, Transaction::SdmStable)),
            );
            // The MAC's counter is not read: its block is not touched.
            assert!(
                run.log
                    .accesses()
                    .iter()
                    .all(|access| access.region != regions::modem_pwr::REGION)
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
        devices(HostScript::Idle(HostIdle::AtFirstRead), sdm(Lock::Never)),
        Opening::Power,
    );
    assert!(run.micros > 9_999, "{} µs", run.micros);
}

#[test]
fn the_opening_stops_at_each_sample_and_records_it() {
    for kind in [Opening::Whole, Opening::Power] {
        for command in [0, 1, 4] {
            opening(
                // Stable from the sixth sample on, past every stop.
                devices(
                    HostScript::StuckFrom(command),
                    sdm(Lock::After(micros(sample_at(kind, 6)))),
                ),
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
        devices(HostScript::Idle(HostIdle::AtFirstRead), sdm(Lock::Never)),
        Opening::Power,
    );
    let samples = longest.commands() as u64;
    assert_eq!(
        samples * (HOLD_LONGEST + COMMAND_LONGEST),
        OPEN_I2C_POWER_BOUND.as_micros()
    );
    for host in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = opening(
            devices(HostScript::Idle(host), sdm(Lock::Never)),
            Opening::Power,
        );
        let samples = run.commands() as u64;
        let waits = samples * (1 + super::COMMAND_WAITS);
        within(run.micros, OPEN_I2C_POWER_BOUND.as_micros(), waits);
    }
}
