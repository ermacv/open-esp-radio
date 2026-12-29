//! The RF-init prefix's analog procedures on the journal of register
//! accesses, over the analog master's model: each order against the
//! vendor's, written out as HAL operations on a second journal; the poll
//! each runs and its record, the fault at each command and each bound,
//! read from the model, the record and the timer.

use core::cell::Cell;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use std::vec::Vec;

use oer_ip_espressif_fe_block::front_end::AdcRate as PhyAdcRate;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Asked, Entry, JournalLog, Unmarked, compare_runs_by};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::places::journal::JournalPlaces;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use super::{
    Address, FilterCodes, PHY_I2C_SDM_STABLE_VALUE, PhyRfInitParameterSnapshot, Sar2InitialCode,
    SdmStability, adc_rate, analog_i2c, bias_registers, enable_bbpll_calibration, filter_dcap,
    i2c_init1, open_i2c_power, open_i2c_xpd, rc_calibration, rc_calibration_settings,
    read_charge_pump, read_sar2_initial_code, rfpll_charge_pump, sar2_initialization,
};
use crate::{
    fault::PhyFault,
    journal_runs::{RunCounter, poll, settle, wait},
    record::{PhyRecord, Transaction, WaitSite},
};
use oer_soc_espressif_esp32s31_testing_models::regions;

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
type Devices<S> = PhyDevices<FromFacts, S>;

fn devices<S: AnalogSpace>(script: HostScript, space: S) -> Devices<S> {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, space),
        FromFacts,
    )
}

type Hardware<'h, 'a, S, M> = SensedHardware<
    'h,
    JournalPlaces<'a, Devices<S>, M>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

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
        &JournalLog<Devices<S>>,
        &mut Hardware<'_, '_, S, Unmarked>,
        &mut PhyRecord,
    ) -> Result<T, PhyFault>,
) -> Run<T, S> {
    let log = JournalLog::new(devices);
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(&log, |hardware| procedure(&log, hardware, &mut record));
    let delays = log
        .entries()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Asked(Asked::Wait(length)) => Some(length.as_micros()),
            _ => None,
        })
        .collect();
    Run {
        result,
        record,
        micros: log.time().now().as_micros(),
        delays,
        log,
    }
}

/// `body` over the chip's blocks on `log`, on the run's counter.
fn journalled<T, S: AnalogSpace>(
    log: &mut JournalLog<Devices<S>>,
    body: impl FnOnce(&RunCounter<'_, Devices<S>>, &mut Hardware<'_, '_, S, Unmarked>) -> T,
) -> T {
    let log = &*log;
    let counter = RunCounter::new(log);
    with_sensed_hardware(log, |hardware| body(&counter, hardware))
}

/// `procedure` and `expected`, each on a journal of its own over fresh
/// models of `make`, make the same bus commands, direct accesses, settles
/// and waits in the same order: the bus's view of each record, a
/// difference named by the expectation's step.
fn same_order<S: AnalogSpace>(
    make: impl Fn() -> Devices<S>,
    procedure: impl FnOnce(&RunCounter<'_, Devices<S>>, &mut Hardware<'_, '_, S, Unmarked>),
    expected: impl FnOnce(&RunCounter<'_, Devices<S>>, &mut Hardware<'_, '_, S, Unmarked>),
) {
    assert_eq!(
        compare_runs_by(
            make,
            bus_view,
            |log| journalled(log, procedure),
            |log| journalled(log, expected),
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

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: Duration = Duration::from_micros(20);

/// `byte` read by the bus's byte read, its wait the observation's.
fn read_byte<S: AnalogSpace>(
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Unmarked>,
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
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Unmarked>,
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
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Unmarked>,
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
const FILTER: FilterCodes = FilterCodes::of([0x12, 0x34, 0x3a, 0x56, 0x87]);
const SNAPSHOT: PhyRfInitParameterSnapshot = PhyRfInitParameterSnapshot::new(
    crate::analog::i2c::RcCalibration::with_filter_dcap(FILTER),
    crate::analog::i2c::ChargePumpByte::read(0x55),
);

/// The configuration's operations.
#[derive(Clone, Copy, Debug)]
enum Operation {
    /// The rate's field alone: what [`adc_rate`] writes behind it is
    /// `the_adc_rate_writes_its_field_then_its_registers_and_none_after_a_fault`'s.
    ConfigureAdcRate(PhyAdcRate),
    BiasRegisters,
    EnableBbpllCalibration,
    FilterDcap(FilterCodes),
    InitializationStageOne(PhyRfInitParameterSnapshot),
    RcCalibrationSettings,
    Sar2Initialization,
}

/// The parameters of the first stage: the vendor's 0x18e and 0xee.
fn stage_one(p_18e: u8, ee: u8) -> PhyRfInitParameterSnapshot {
    PhyRfInitParameterSnapshot::new(
        crate::analog::i2c::RcCalibration::with_filter_dcap(FilterCodes::of([0, 0, 0, ee, 0])),
        crate::analog::i2c::ChargePumpByte::read(p_18e),
    )
}

fn operations() -> [Operation; 8] {
    [
        Operation::BiasRegisters,
        Operation::EnableBbpllCalibration,
        Operation::RcCalibrationSettings,
        Operation::Sar2Initialization,
        Operation::ConfigureAdcRate(PhyAdcRate::High),
        Operation::ConfigureAdcRate(PhyAdcRate::Low),
        Operation::FilterDcap(FILTER),
        Operation::InitializationStageOne(SNAPSHOT),
    ]
}

/// `operation` by its procedure.
fn run_operation<K>(
    counter: &K,
    hardware: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    operation: Operation,
    record: &mut PhyRecord,
) -> Result<(), PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
{
    match operation {
        Operation::ConfigureAdcRate(rate) => adc_rate(counter, hardware, rate, record, SITE),
        Operation::BiasRegisters => bias_registers(counter, hardware, record, SITE),
        Operation::EnableBbpllCalibration => {
            enable_bbpll_calibration(counter, hardware, record, SITE)
        }
        Operation::FilterDcap(codes) => filter_dcap(counter, hardware, codes, record, SITE),
        Operation::InitializationStageOne(parameters) => {
            i2c_init1(counter, hardware, parameters, record, SITE)
        }
        Operation::RcCalibrationSettings => {
            rc_calibration_settings(counter, hardware, record, SITE)
        }
        Operation::Sar2Initialization => sar2_initialization(counter, hardware, record, SITE),
    }
}

/// One expected step of a configuration operation: a byte read, a byte
/// written whole, or a field written with its value.
#[derive(Clone, Copy, Debug)]
enum Step {
    Read(Address),
    Write(Address, u8),
    Modify(super::Field, u8),
    Placed(analog_i2c::Placed),
}

/// `operation`'s bus commands against `expected`, each step one whole
/// transaction with its waits: over registers that read zero and that read
/// every bit set, so that a field's write shows its lanes, and over hosts
/// idle at once and after each command.
fn same_steps(operation: Operation, expected: &[Step]) {
    for host in [
        HostIdle::AtFirstRead,
        HostIdle::AfterEachCommand(Duration::from_micros(5)),
    ] {
        for fill in [0, u8::MAX, ANSWERED] {
            same_order(
                || devices(HostScript::Idle(host), AnalogAsWritten::new(fill)),
                |counter, hardware| {
                    let mut record = PhyRecord::CLEAN;
                    run_operation(counter, hardware, operation, &mut record)
                        .expect("the hosts idle");
                    assert_eq!(record, PhyRecord::CLEAN);
                },
                |counter, hardware| {
                    for step in expected {
                        vendor_step(counter, hardware, *step);
                    }
                    if let Operation::ConfigureAdcRate(rate) = operation {
                        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                            .configure_adc_rate(rate);
                    }
                },
            );
        }
    }
}

/// `step` by the bus's transaction.
fn vendor_step<S: AnalogSpace>(
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut Hardware<'_, '_, S, Unmarked>,
    step: Step,
) {
    match step {
        Step::Read(address) => {
            read_byte(counter, hardware, address);
        }
        Step::Write(address, value) => analog_bus::write_byte(
            analog_master(hardware),
            routed(address).expect("a host serves the block"),
            value,
            poll(counter, OBSERVATION),
        )
        .expect("the host idles"),
        Step::Modify(field, value) => write_field(counter, hardware, field, value),
        Step::Placed(placed) => {
            write_field(counter, hardware, placed.field(), placed.value());
        }
    }
}

fn configuration<S: AnalogSpace>(devices: Devices<S>, operation: Operation) -> Run<(), S> {
    on(devices, |timer, hardware, record| {
        run_operation(timer, hardware, operation, record)
    })
}

#[test]
fn each_configuration_operation_makes_the_vendor_s_steps() {
    // SOURCE: ROM_REV0_PHY_I2C and BLOB_LIBPHY_PHY_I2C: the leaves of
    // `phy_i2c_init1`, the ADC rate, the bias, the BBPLL calibration, the
    // filter DCAP, the RC calibration settings and the SAR2 start.
    use Step::{Modify, Placed, Read, Write};
    use analog_i2c::{bbpll, bbtop, bias, rfpll, saradc, sdm, txrf};
    use bbpll::rstb_div_adc::AdcRateConfiguration;
    let rate = bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION;
    same_steps(
        Operation::ConfigureAdcRate(PhyAdcRate::Low),
        &[Placed(rate.place(AdcRateConfiguration::Low.code()))],
    );
    same_steps(
        Operation::ConfigureAdcRate(PhyAdcRate::High),
        &[Placed(rate.place(AdcRateConfiguration::High.code()))],
    );
    same_steps(
        Operation::BiasRegisters,
        &[
            Write(bias::i2c_bias_dreg_1p6::ADDRESS, 0xaf),
            Write(bias::i2c_bias_dreg_1p1_pvt::ADDRESS, 0x7f),
        ],
    );
    same_steps(
        Operation::EnableBbpllCalibration,
        &[
            Placed(rate.place(AdcRateConfiguration::High.code())),
            Read(bbpll::rstb_div_adc::ADDRESS),
        ],
    );
    // The high filter is ED + 6, the low ED - 2; EE is written as given;
    // the first Bluetooth high byte is F0 with bit 6 set.
    same_steps(
        Operation::FilterDcap(FilterCodes::of([0x21, 0x43, 0x10, 0x30, 0x26])),
        &[
            Write(bbtop::bluetooth_filter_capacitor_0::ADDRESS, 0x16),
            Write(bbtop::bluetooth_filter_capacitor_1::ADDRESS, 0x16),
            Write(bbtop::bluetooth_filter_capacitor_2::ADDRESS, 0x0e),
            Write(bbtop::bluetooth_filter_capacitor_3::ADDRESS, 0x10),
            Write(bbtop::bluetooth_filter_capacitor_4::ADDRESS, 0x30),
            Write(bbtop::bluetooth_filter_capacitor_5::ADDRESS, 0x30),
            Write(bbtop::bluetooth_tx_filter_capacitor_0::ADDRESS, 0x26),
            Write(bbtop::bluetooth_tx_filter_capacitor_1::ADDRESS, 0x26),
            Write(bbtop::bluetooth_tx_filter_capacitor_2::ADDRESS, 0x66),
            Write(bbtop::bluetooth_tx_filter_capacitor_3::ADDRESS, 0x26),
            Write(bbtop::wifi_filter_capacitor_0::ADDRESS, 0x21),
            Write(bbtop::wifi_filter_capacitor_1::ADDRESS, 0x21),
            Write(bbtop::wifi_filter_capacitor_2::ADDRESS, 0x43),
            Write(bbtop::wifi_filter_capacitor_3::ADDRESS, 0x43),
            Write(bbtop::wifi_tx_filter_capacitor_0::ADDRESS, 0x21),
            Write(bbtop::wifi_tx_filter_capacitor_1::ADDRESS, 0x21),
            Write(bbtop::wifi_tx_filter_capacitor_2::ADDRESS, 0x43),
            Write(bbtop::wifi_tx_filter_capacitor_3::ADDRESS, 0x43),
        ],
    );
    // EE is written plus two here.
    same_steps(
        Operation::InitializationStageOne(stage_one(0x5a, 0x30)),
        &[
            Write(txrf::byte_01_opaque::ADDRESS, 0x01),
            Write(txrf::tx_stage_capacitors::ADDRESS, 0x73),
            Write(txrf::wifi_tx_temperature_tracking_0::ADDRESS, 0xba),
            Write(txrf::byte_04_opaque::ADDRESS, 0x88),
            Write(txrf::byte_0e_opaque::ADDRESS, 0xf4),
            Write(txrf::byte_09_opaque::ADDRESS, 0x02),
            Write(txrf::wifi_tx_temperature_tracking_1::ADDRESS, 0xfd),
            Write(txrf::byte_08_opaque::ADDRESS, 0xbf),
            Write(txrf::byte_05_opaque::ADDRESS, 0x01),
            Write(txrf::byte_06_opaque::ADDRESS, 0x11),
            Write(txrf::byte_0c_opaque::ADDRESS, 0xa7),
            Write(txrf::byte_0d_opaque::ADDRESS, 0x77),
            Write(txrf::byte_0a_opaque::ADDRESS, 0x08),
            Write(txrf::byte_0b_opaque::ADDRESS, 0x04),
            Write(txrf::rc_configuration_1::ADDRESS, 0x81),
            Write(rfpll::restart_high::ADDRESS, 0x68),
            Write(rfpll::dcode_ckgen_reset::ADDRESS, 0xa8),
            Write(rfpll::charge_pump_calibration_enable::ADDRESS, 0x5a),
            Write(rfpll::capacitor_search_enable::ADDRESS, 0x44),
            Write(rfpll::byte_15_opaque::ADDRESS, 0x08),
            Write(sdm::low::ADDRESS, 0x00),
            Write(rfpll::byte_0d_opaque::ADDRESS, 0x0a),
            Write(bbtop::rf_close_control::ADDRESS, 0x27),
            Write(bbpll::oc_ref_div::ADDRESS, 0x70),
            Write(bbtop::bluetooth_filter_capacitor_4::ADDRESS, 0x32),
            Write(bbtop::bluetooth_filter_capacitor_5::ADDRESS, 0x32),
        ],
    );
    same_steps(
        Operation::RcCalibrationSettings,
        &[
            Modify(txrf::rc_configuration_0::RC_CONFIGURATION_0, 3),
            Modify(txrf::rc_configuration_1::RC_CONFIGURATION_1, 1),
            Modify(txrf::rc_calibration_enable::RC_CONFIGURATION_2, 9),
        ],
    );
    same_steps(
        Operation::Sar2Initialization,
        &[
            Modify(
                saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR,
                0x05,
            ),
            Write(saradc::adc_sar2_initial_code_low_addr::ADDRESS, 0x78),
        ],
    );
}

#[test]
fn the_filter_bytes_of_the_dcap_operation_are_held_within_2_and_0x3c() {
    // SOURCE: BLOB_LIBPHY_PHY_I2C: high ED + 6, low ED - 2, each within
    // 2..=0x3c; ED 0 holds the low at 2, ED 0x40 both at 0x3c.
    use analog_i2c::bbtop;
    for (ed, high, low) in [(0x00, 0x06, 0x02), (0x40, 0x3c, 0x3c)] {
        let codes = FilterCodes::of([0x21, 0x43, ed, 0x30, 0x26]);
        let first: Vec<_> = super::settings::FILTERS[..4]
            .iter()
            .map(|setting| {
                let (byte, value) = setting.held(codes);
                Some((byte.address(), value))
            })
            .collect();
        assert_eq!(
            first,
            [
                Some((bbtop::bluetooth_filter_capacitor_0::ADDRESS, high)),
                Some((bbtop::bluetooth_filter_capacitor_1::ADDRESS, high)),
                Some((bbtop::bluetooth_filter_capacitor_2::ADDRESS, low)),
                Some((bbtop::bluetooth_filter_capacitor_3::ADDRESS, ed)),
            ]
        );
    }
}

#[test]
fn a_configuration_s_commands_are_its_bytes_one_each_and_its_fields_two() {
    for (operation, commands) in operations().into_iter().zip([2, 3, 6, 3, 2, 2, 18, 26]) {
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

/// The command memory's load is one store a slot, each slot its entry.
#[test]
fn the_command_memory_is_loaded_with_the_entries_of_the_parameters() {
    same_order(
        || idle(HostIdle::AtFirstRead),
        |_, hardware| super::configure_i2c_master_command_memory(hardware, SNAPSHOT),
        |_, hardware| {
            for slot in oer_portable_values_bounded::Index::every() {
                let (address, value) = SNAPSHOT.command_memory_entry(slot);
                oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware)
                    .write_command_slot(slot, address, value);
            }
        },
    );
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
                oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                    .configure_adc_rate(rate);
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
            found.set(Some(read_charge_pump(counter, hardware, &mut record, SITE)));
        },
        |counter, hardware| {
            read_byte(
                counter,
                hardware,
                analog_i2c::rfpll::charge_pump_calibration_enable::ADDRESS,
            );
        },
    );
    assert_eq!(
        found.get(),
        Some(Ok(crate::analog::i2c::ChargePumpByte::read(ANSWERED)))
    );
    on(stuck(0), |timer, hardware, record| {
        read_charge_pump(timer, hardware, record, SITE)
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
    assert_ne!(field.extract(ANSWERED), 0);
    assert_eq!(found.get(), Some(Ok(Sar2InitialCode::Set)));
    // Only the other lanes of the byte set: the field reads zero.
    let unset = on(
        devices(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(!field.insert_truncated(0, u8::MAX)),
        ),
        |timer, hardware, record| read_sar2_initial_code(timer, hardware, record, SITE),
    );
    assert_eq!(unset.result, Ok(Sar2InitialCode::Unset));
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
        // SOURCE: rev0 ROM `phy_get_rc_dout`, its `ets_delay_us(100)` between the
        // pulse and the result.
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
                assert_eq!(result.map(|rc| rc.result().get()), Ok(RC_RESULT));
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
/// SOURCE: rev0 ROM `phy_rfpll_chgp_cal`: the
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
        assert_eq!(
            outcome.lock == crate::wait::Seen::Ready,
            observed,
            "{lock:?}"
        );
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
            Some(outcome.byte.get()),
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
            assert_eq!(outcome.lock, crate::wait::Seen::Ready);
        },
        |counter, hardware| {
            counter.label("phy_rfpll_chgp_cal: the enable cleared, the pulse");
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_ENABLE, 0);
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_PULSE, 0);
            write_field(counter, hardware, CHARGE_PUMP_CALIBRATION_PULSE, 1);
            counter.label("phy_rfpll_chgp_cal: the lock, each read after 20 µs");
            for _ in 0..3 {
                settle(counter, Duration::from_micros(20));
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

/// The whole opening's steps: the registers before the delay, 100 µs, the power, and only then the
/// SDM's sample.
///
/// SOURCE: `libphy.a[phy_reg.o]::phy_open_i2c_xpd_new`.
#[test]
fn the_opening_powers_the_supply_after_its_delay_and_before_its_sample() {
    same_order(
        || {
            devices(
                HostScript::Idle(HostIdle::AtFirstRead),
                sdm(Lock::After(micros(0))),
            )
        },
        |timer, hardware| {
            let mut record = PhyRecord::CLEAN;
            assert_eq!(
                run(open_i2c_xpd::<_>(
                    timer,
                    hardware,
                    &mut record,
                    WaitSite::ColdOpenI2c
                )),
                Ok(SdmStability::Stable)
            );
        },
        |counter, hardware| {
            super::configure_open_i2c_pre_delay(hardware);
            wait(counter, 100);
            super::configure_open_i2c_power(hardware);
            read_byte(
                counter,
                hardware,
                analog_i2c::sdm::update_enable::UPDATE_ENABLE.address(),
            );
        },
    );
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
