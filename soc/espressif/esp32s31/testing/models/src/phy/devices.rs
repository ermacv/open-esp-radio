//! The devices of the PHY's blocks as models for the journal of register
//! accesses, in one value that routes by region: each region has one
//! model, told of that region's accesses alone, and the answers of `rest`
//! answer the words no model owns. Two models of one region are a build
//! error (`route`).
//!
//! No device spans two regions, and one drives another: a channel switch of
//! the frequency synthesizer sets analog registers past the bus's hosts. The front end's devices are one model of
//! one region ([`FrontEnd`]): PBUS's force test, its table memory, the
//! frequency synthesizer, the DC/IQ estimator, the power detector's SAR and
//! the TX DC measurement; what the estimator and the SAR need of PBUS (the
//! levels it forces) the front end passes them by name. PBUS's modem
//! enables are a model of their own region.

use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::analog_i2c;

use crate::analog::AnalogMaster;
use crate::regions;
use crate::words::{BB_I2C_TIE, BB_I2C_TIED};
use oer_ip_espressif_i2c_ana_mst_model::{AnalogAsWritten, AnalogSpace};

use oer_ip_espressif_fe_model::{
    estimator::{Estimator, EstimatorScript},
    pbus::{Pbus, PbusScript},
    pbus_memory::PbusTable,
};
use oer_ip_espressif_fe_model::{
    frequency::FrequencySynthesizer,
    power_detector::{Sar, SarScript},
    transmit_dc_offset::{TxDcMeasurement, TxDcScript},
};

use oer_ip_espressif_tsens_model::{SensorOutput, TemperatureSensor};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::{ModemEnables, WifiBaseband};

/// The analog registers that a channel switch sets, in the order of a record's bytes.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_get_i2c_data`), as the synthesizer's model
/// says.
const RECORD_REGISTERS: [analog_i2c::Address; 7] = [
    analog_i2c::rfpll::capacitor_low::ADDRESS,
    analog_i2c::rfpll::capacitor_high::ADDRESS,
    analog_i2c::sdm::low::ADDRESS,
    analog_i2c::sdm::lower_middle_byte::ADDRESS,
    analog_i2c::sdm::upper_middle_byte::ADDRESS,
    analog_i2c::sdm::most_significant_byte::ADDRESS,
    analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS,
];

/// The device models of a run, one a region, and `rest`, the answers of
/// every other word.
#[derive(Debug)]
pub struct PhyDevices<A, S = AnalogAsWritten> {
    /// The analog I2C master and the devices behind it.
    pub analog: AnalogMaster<S>,
    /// The front end's devices.
    pub fe: FrontEnd,
    /// The modem's enables.
    pub modem: ModemEnables,
    /// The temperature sensor, its output as written unless a test
    /// scripts a code.
    pub temperature: TemperatureSensor,
    /// The answers of the words no model owns.
    pub rest: A,
}

/// The front end's devices, the one model of its region.
#[derive(Debug)]
pub struct FrontEnd {
    /// PBUS's force test.
    pub pbus: Pbus,
    /// The PBUS table memory.
    pub pbus_table: PbusTable,
    /// The frequency synthesizer's memory and channel control, its memory
    /// unwritten reading zero unless a test sets another.
    pub frequency: FrequencySynthesizer,
    /// The DC/IQ estimator, quiet unless a test scripts it.
    pub estimator: Estimator,
    /// The power detector's SAR, each conversion ready at once and every
    /// sample zero unless a test scripts it.
    pub sar: Sar,
    /// The TX DC measurement, each ready at once and both comparators low
    /// unless a test scripts it.
    pub tx_dc: TxDcMeasurement,
}

/// What the BB group's two results read, the first path's and the second's: as a board had them behind
/// a registration. That they stand so whatever a run forces is made up for the tests.
///
/// SOURCE: HW_S31_PBUS_RESULTS_AFTER_A_REGISTRATION_20261218.
pub const BB_RESULTS: [u16; 2] = [0x189, 0x17c];

/// PBUS scripted by `script`, its results [`BB_RESULTS`].
pub const fn pbus_of(script: PbusScript) -> Pbus {
    Pbus::with_bb_results(script, Some(BB_RESULTS))
}

impl FrontEnd {
    /// PBUS scripted by `pbus`, every other device as its default says.
    pub const fn new(pbus: PbusScript) -> Self {
        Self {
            pbus: pbus_of(pbus),
            pbus_table: PbusTable::new(),
            frequency: FrequencySynthesizer::new(0),
            estimator: Estimator::new(EstimatorScript::QUIET),
            sar: Sar::new(SarScript::QUIET),
            tx_dc: TxDcMeasurement::new(TxDcScript::QUIET),
        }
    }

    /// Told of `write`, a write of the front end's.
    fn written(&self, block: &BlockWords<'_>, write: &Write) {
        self.pbus.written(write);
        self.pbus_table.written(write);
        self.frequency.written(block, write);
        self.estimator.written(write);
        self.sar.written(write);
        self.tx_dc.written(write);
    }

    /// `read` comes, a read of the front end's: each device puts what it holds then into `block`.
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.pbus.read(block, read);
        self.frequency.read(block, read);
        self.estimator.read(block, read, &self.pbus);
        self.sar.read(block, read, &self.pbus);
        self.tx_dc.read(block, read, &self.pbus);
    }
}

/// The model a region's accesses go to.
#[derive(Clone, Copy, Debug)]
enum Route {
    Analog,
    Baseband,
    FrontEnd,
    Modem,
    Temperature,
}

impl Route {
    /// The region whose accesses this model answers.
    const fn region(self) -> Region {
        match self {
            Self::Analog => regions::i2c_ana_mst::REGION,
            Self::Baseband => regions::wifi_bb::REGION,
            Self::FrontEnd => regions::fe::REGION,
            Self::Modem => regions::modem_syscon::REGION,
            Self::Temperature => regions::lp_tsens::REGION,
        }
    }
}

/// The base of a model's region, a pattern of [`route`].
const fn base(route: Route) -> u32 {
    route.region().base().get()
}

/// The model of `region`'s accesses; none for the rest. Each model is one
/// arm, by its region's base: a second arm of one base is an unreachable
/// pattern, which the workspace refuses. The region found is then the
/// model's whole region, its name and bytes too.
fn route(region: Region) -> Option<Route> {
    const ANALOG: u32 = base(Route::Analog);
    const BASEBAND: u32 = base(Route::Baseband);
    const FRONT_END: u32 = base(Route::FrontEnd);
    const MODEM: u32 = base(Route::Modem);
    const TEMPERATURE: u32 = base(Route::Temperature);
    let route = match region.base().get() {
        ANALOG => Route::Analog,
        BASEBAND => Route::Baseband,
        FRONT_END => Route::FrontEnd,
        MODEM => Route::Modem,
        TEMPERATURE => Route::Temperature,
        _ => return None,
    };
    (route.region() == region).then_some(route)
}

impl<A> PhyDevices<A> {
    /// The models scripted by `pbus` and `wifi_baseband`, the analog master
    /// idle at once over registers that read as written, over `rest`.
    pub const fn new(pbus: PbusScript, wifi_baseband: WifiBaseband, rest: A) -> Self {
        Self::with_analog(pbus, wifi_baseband, crate::analog::idle_master(), rest)
    }
}

impl<A, S: AnalogSpace> PhyDevices<A, S> {
    /// The models scripted by `pbus` and `wifi_baseband`, the analog master
    /// `analog`, over `rest`.
    pub const fn with_analog(
        pbus: PbusScript,
        wifi_baseband: WifiBaseband,
        analog: AnalogMaster<S>,
        rest: A,
    ) -> Self {
        Self {
            analog,
            fe: FrontEnd::new(pbus),
            modem: ModemEnables::new(wifi_baseband),
            temperature: TemperatureSensor::new(SensorOutput::AsWritten),
            rest,
        }
    }
}

impl<A: Answers, S: AnalogSpace> Answers for PhyDevices<A, S> {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        match route(read.region) {
            Some(Route::Analog) => self.analog.read(block, read),
            Some(Route::Baseband) => {
                oer_ip_espressif_wifi_bb_model::read(block, read);
                self.rest.read(block, read);
            }
            Some(Route::FrontEnd) => self.fe.read(block, read),
            Some(Route::Modem) => self.modem.read(block, read),
            Some(Route::Temperature) => self.temperature.read(block, read),
            None => self.rest.read(block, read),
        }
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        crate::facts::of(region)
    }

    fn lost_with_the_clock_shut(&self, region: Region, offset: Offset) -> bool {
        (region == regions::lp_tsens::REGION
            && oer_ip_espressif_tsens_model::lost_with_the_clock_shut(offset))
            || self.rest.lost_with_the_clock_shut(region, offset)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        match route(write.region) {
            Some(Route::Analog) => self.analog.written(write),
            Some(Route::FrontEnd) => {
                self.fe.written(block, write);
                if let Some(record) = self.fe.frequency.switched_to_by(write) {
                    for (address, byte) in RECORD_REGISTERS.into_iter().zip(record) {
                        self.analog.space().written(address, byte, write.now);
                    }
                }
            }
            Some(Route::Modem) => self.modem.written(write),
            // The sensor's output is read-only: it keeps nothing written.
            Some(Route::Temperature) => {}
            Some(Route::Baseband) => self.rest.written(block, write),
            None => {
                if (write.region, write.offset) == (BB_I2C_TIE.region, BB_I2C_TIE.offset)
                    && write.value & BB_I2C_TIED != 0
                {
                    self.analog.space().supplied(write.now);
                }
                self.rest.written(block, write);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use oer_ip_espressif_fe_block::registers::{
        estimator_control, frequency_control, frequency_memory_data,
    };
    use oer_ip_espressif_i2c_ana_mst_block::registers::{ana_conf1, i2c_mask};
    use oer_portable_machine_mmio::{Instance, hook::Hook};
    use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Region, Width, Write};
    use oer_portable_values_address_space::Offset;
    use oer_soc_espressif_esp32s31_pac::{
        analog_i2c, modem_syscon::wifi_bb_cfg, pmu::imm_hp_ck_power_0,
    };

    use super::{PbusScript, PhyDevices, WifiBaseband};
    use crate::regions;
    use oer_portable_machine_model::host_idle::HostIdle;

    /// The rest, counting the writes it is told of.
    #[derive(Default)]
    struct Counted(Cell<u32>);

    impl Answers for Counted {
        fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

        fn written(&self, _: &mut BlockWords<'_>, _: &Write) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// The journal of the devices, every word zero.
    fn journal() -> JournalLog<PhyDevices<Counted>> {
        let devices = PhyDevices::new(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Disabled,
            Counted::default(),
        );
        JournalLog::new(devices)
    }

    /// A write of `word` at `offset` of the block of `I`: the word that stands there behind it.
    fn write<I: Instance>(
        log: &JournalLog<PhyDevices<Counted>>,
        _instance: I,
        offset: usize,
        word: u32,
    ) -> u32 {
        let offset = Offset::of_usize(offset).unwrap();
        log.write_at(log.memory::<I>(), offset, Width::Word, word);
        log.word(Region::of::<I>(), offset).unwrap()
    }

    const ONES: u32 = u32::MAX;

    /// A model is told of its region's writes alone: the same offset in
    /// another region reaches the rest, not the model.
    #[test]
    fn a_write_reaches_its_region_s_model_alone() {
        let routed = journal();
        write(
            &routed,
            regions::fe::Instance,
            estimator_control::OFFSET,
            ONES,
        );
        write(
            &routed,
            regions::modem_syscon::Instance,
            wifi_bb_cfg::OFFSET,
            ONES,
        );
        assert_eq!(routed.answers().fe.estimator.estimates_begun(), 1);
        assert_eq!(
            routed.answers().modem.wifi_baseband(),
            WifiBaseband::Enabled
        );
        assert_eq!(routed.answers().rest.0.get(), 0);

        let elsewhere = journal();
        write(
            &elsewhere,
            regions::wifi_bb::Instance,
            estimator_control::OFFSET,
            ONES,
        );
        write(&elsewhere, regions::fe::Instance, wifi_bb_cfg::OFFSET, ONES);
        assert_eq!(elsewhere.answers().fe.estimator.estimates_begun(), 0);
        assert_eq!(
            elsewhere.answers().modem.wifi_baseband(),
            WifiBaseband::Disabled
        );
        assert_eq!(elsewhere.answers().rest.0.get(), 1);
    }

    /// What a write leaves is by the facts: a trigger's bits hold nothing, and the same offset of another
    /// block keeps the word.
    ///
    /// SOURCE: HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212 (a stand run read the PMU's word as zero after a
    /// write of bit 28).
    #[test]
    fn the_pmu_tie_word_keeps_nothing_written() {
        let routed = journal();
        let ties = write(
            &routed,
            regions::pmu::Instance,
            imm_hp_ck_power_0::OFFSET,
            ONES,
        );
        assert_eq!(ties & imm_hp_ck_power_0::FIELDS, 0);
        assert_eq!(
            write(
                &routed,
                regions::fe::Instance,
                imm_hp_ck_power_0::OFFSET,
                ONES
            ),
            ONES
        );
    }

    /// The devices with `words` stored in the frequency memory, each at its address.
    fn with_memory(words: &[(u32, u32)]) -> JournalLog<PhyDevices<Counted>> {
        let devices = journal();
        for &(address, data) in words {
            write(
                &devices,
                regions::fe::Instance,
                frequency_memory_data::OFFSET,
                data,
            );
            let pulse = frequency_control::MEMORY_WRITE_PULSE_MASK
                | address << frequency_control::MEMORY_ADDRESS_LOW_START;
            write(
                &devices,
                regions::fe::Instance,
                frequency_control::OFFSET,
                pulse,
            );
        }
        devices
    }

    /// The record of channel index 2, which lies two records of seven bytes
    /// behind the first at 0x20.
    const RECORD: [(u32, u32); 3] = [(0x2e, 0x33_22_11), (0x31, 0x66_55_44), (0x34, 0x77)];
    const SWITCH: u32 = frequency_control::CHANNEL_SWITCH_PULSE_MASK | 2;

    /// A channel switch sets the seven registers of the selected record, in
    /// the record's order, and no other.
    #[test]
    fn a_channel_switch_sets_the_analog_registers_of_its_record() {
        let devices = with_memory(&RECORD);
        assert!(devices.answers().analog.space().written_bytes().is_empty());
        write(
            &devices,
            regions::fe::Instance,
            frequency_control::OFFSET,
            SWITCH,
        );
        let bytes = [
            (analog_i2c::rfpll::capacitor_low::ADDRESS, 0x11),
            (analog_i2c::rfpll::capacitor_high::ADDRESS, 0x22),
            (analog_i2c::sdm::low::ADDRESS, 0x33),
            (analog_i2c::sdm::lower_middle_byte::ADDRESS, 0x44),
            (analog_i2c::sdm::upper_middle_byte::ADDRESS, 0x55),
            (analog_i2c::sdm::most_significant_byte::ADDRESS, 0x66),
            (analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS, 0x77),
        ];
        for (address, byte) in bytes {
            assert_eq!(
                devices.answers().analog.space().byte(address),
                Some(byte),
                "{address:?}"
            );
        }
        assert_eq!(
            devices.answers().analog.space().written_bytes().len(),
            bytes.len()
        );
    }

    /// The registers stay the software's without the pulse, while software
    /// owns the frequency, and where the record was never stored whole.
    #[test]
    fn nothing_else_sets_them() {
        let owned = SWITCH | frequency_control::HARDWARE_FREQUENCY_DISABLE_MASK;
        for (memory, control) in [
            (&RECORD[..], 2),
            (&RECORD[..], owned),
            (&RECORD[..], SWITCH + 1),
            (&RECORD[..2], SWITCH),
        ] {
            let devices = with_memory(memory);
            write(
                &devices,
                regions::fe::Instance,
                frequency_control::OFFSET,
                control,
            );
            assert!(
                devices.answers().analog.space().written_bytes().is_empty(),
                "{control:#x}"
            );
        }
    }

    /// The high byte of the master's read mask is a status, which reads zero: it holds nothing
    /// written, and a word of plain fields loses no bit.
    #[test]
    fn the_read_mask_s_status_byte_keeps_nothing_written() {
        let devices = journal();
        let master = |offset| write(&devices, regions::i2c_ana_mst::Instance, offset, ONES);
        assert_eq!(master(ana_conf1::OFFSET), 0x00ff_ffff);
        assert_eq!(master(i2c_mask::OFFSET), ONES);
    }
}
