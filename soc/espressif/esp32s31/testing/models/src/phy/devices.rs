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

use oer_portable_machine_model::{Answers, Read, Region, Write, offset};
use oer_soc_espressif_esp32s31_pac::analog_i2c;

use crate::analog_bus::{AnalogAsWritten, AnalogMaster, AnalogSpace};
use crate::regions;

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

use super::{
    modem::{ModemEnables, WifiBaseband},
    temperature::{SensorOutput, TemperatureSensor},
};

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

impl FrontEnd {
    /// PBUS scripted by `pbus`, every other device as its default says.
    pub const fn new(pbus: PbusScript) -> Self {
        Self {
            pbus: Pbus::new(pbus),
            pbus_table: PbusTable::new(),
            frequency: FrequencySynthesizer::new(0),
            estimator: Estimator::new(EstimatorScript::QUIET),
            sar: Sar::new(SarScript::QUIET),
            tx_dc: TxDcMeasurement::new(TxDcScript::QUIET),
        }
    }

    /// Told of `write`, a write of the front end's.
    fn written(&self, write: &Write) {
        self.pbus.written(write);
        self.pbus_table.written(write);
        self.frequency.written(write);
        self.estimator.written(write);
        self.sar.written(write);
        self.tx_dc.written(write);
    }

    /// The answer of `read`, a read of the front end's, if a device owns
    /// its word.
    fn answer(&self, read: &Read) -> Option<u32> {
        self.pbus
            .answer(read)
            .or_else(|| self.frequency.answer(read))
            .or_else(|| self.estimator.answer(read, &self.pbus))
            .or_else(|| self.sar.answer(read, &self.pbus))
            .or_else(|| self.tx_dc.answer(read))
    }
}

/// The model a region's accesses go to.
#[derive(Clone, Copy, Debug)]
enum Route {
    Analog,
    FrontEnd,
    Modem,
    Pmu,
    Temperature,
}

impl Route {
    /// The region whose accesses this model answers.
    const fn region(self) -> Region {
        match self {
            Self::Analog => regions::i2c_ana_mst::REGION,
            Self::FrontEnd => regions::fe::REGION,
            Self::Modem => regions::modem_syscon::REGION,
            Self::Pmu => regions::pmu::REGION,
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
    const FRONT_END: u32 = base(Route::FrontEnd);
    const MODEM: u32 = base(Route::Modem);
    const PMU: u32 = base(Route::Pmu);
    const TEMPERATURE: u32 = base(Route::Temperature);
    let route = match region.base().get() {
        ANALOG => Route::Analog,
        FRONT_END => Route::FrontEnd,
        MODEM => Route::Modem,
        PMU => Route::Pmu,
        TEMPERATURE => Route::Temperature,
        _ => return None,
    };
    (route.region() == region).then_some(route)
}

impl<A> PhyDevices<A> {
    /// The models scripted by `pbus` and `wifi_baseband`, the analog master
    /// idle at once over registers that read as written, over `rest`.
    pub const fn new(pbus: PbusScript, wifi_baseband: WifiBaseband, rest: A) -> Self {
        Self::with_analog(pbus, wifi_baseband, AnalogMaster::idle(), rest)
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

/// The PMU's immediate clock-power ties, `IMM_HP_CK_POWER_0`: every field
/// a write trigger, so the word holds nothing written and reads zero.
/// SOURCE: HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212 (a stand run read the
/// word as zero after a write of bit 28 and after the vendor's clearing
/// write).
fn pmu_kept(write: &Write) -> Option<u32> {
    (write.offset.get() / 4
        == offset!(oer_soc_espressif_esp32s31_pac::pmu::imm_hp_ck_power_0::OFFSET).get() / 4)
        .then_some(0)
}

impl<A: Answers, S: AnalogSpace> Answers for PhyDevices<A, S> {
    fn kept(&self, write: &Write) -> u32 {
        match route(write.region) {
            Some(Route::Pmu) => pmu_kept(write).unwrap_or_else(|| self.rest.kept(write)),
            Some(Route::Analog) => crate::analog_bus::kept(write),
            Some(Route::FrontEnd | Route::Modem | Route::Temperature) => write.word,
            None => self.rest.kept(write),
        }
    }

    fn written(&self, write: &Write) {
        match route(write.region) {
            Some(Route::Analog) => self.analog.written(write),
            Some(Route::FrontEnd) => {
                self.fe.written(write);
                if let Some(record) = self.fe.frequency.switched_to_by(write) {
                    for (address, byte) in RECORD_REGISTERS.into_iter().zip(record) {
                        self.analog.space().written(address, byte, write.now);
                    }
                }
            }
            Some(Route::Modem) => self.modem.written(write),
            // The sensor's output is read-only: it keeps nothing written.
            Some(Route::Temperature) => {}
            Some(Route::Pmu) | None => self.rest.written(write),
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        match route(read.region) {
            Some(Route::Analog) => self.analog.answer(read),
            Some(Route::FrontEnd) => self.fe.answer(read),
            Some(Route::Modem) => self.modem.answer(read),
            Some(Route::Temperature) => self.temperature.answer(read),
            Some(Route::Pmu) | None => None,
        }
        .unwrap_or_else(|| self.rest.answer(read))
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use oer_ip_espressif_fe_block::registers::{
        estimator_control, frequency_control, frequency_memory_data,
    };
    use oer_portable_machine_model::{Answers, Read, Region, Width, Write};
    use oer_soc_espressif_esp32s31_pac::{
        analog_i2c, i2c_ana_mst::ana_conf1, modem_syscon::wifi_bb_cfg, pmu::imm_hp_ck_power_0,
    };

    use super::{PbusScript, PhyDevices, WifiBaseband};
    use crate::regions;
    use oer_portable_machine_model::host_idle::HostIdle;

    /// The rest, counting the writes it is told of.
    #[derive(Default)]
    struct Counted(Cell<u32>);

    impl Answers for Counted {
        fn written(&self, _: &Write) {
            self.0.set(self.0.get() + 1);
        }

        fn answer(&self, read: &Read) -> u32 {
            read.written()
        }
    }

    /// A write of every bit set at `offset` of `region`.
    fn ones(region: Region, offset: usize) -> Write {
        Write {
            region,
            offset: oer_portable_values_address_space::Offset::of_usize(offset).unwrap(),
            width: Width::Word,
            value: u32::MAX,
            word: u32::MAX,
            now: oer_portable_machine_model::RunInstant::EPOCH,
        }
    }

    fn devices() -> PhyDevices<Counted> {
        PhyDevices::new(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Disabled,
            Counted::default(),
        )
    }

    /// A model is told of its region's writes alone: the same offset in
    /// another region reaches the rest, not the model.
    #[test]
    fn a_write_reaches_its_region_s_model_alone() {
        let routed = devices();
        routed.written(&ones(regions::fe::REGION, estimator_control::OFFSET));
        routed.written(&ones(regions::modem_syscon::REGION, wifi_bb_cfg::OFFSET));
        assert_eq!(routed.fe.estimator.enables(), (true, true));
        assert_eq!(routed.modem.wifi_baseband(), WifiBaseband::Enabled);
        assert_eq!(routed.rest.0.get(), 0);

        let elsewhere = devices();
        elsewhere.written(&ones(regions::wifi_bb::REGION, estimator_control::OFFSET));
        elsewhere.written(&ones(regions::fe::REGION, wifi_bb_cfg::OFFSET));
        assert_eq!(elsewhere.fe.estimator.enables(), (false, false));
        assert_eq!(elsewhere.modem.wifi_baseband(), WifiBaseband::Disabled);
        assert_eq!(elsewhere.rest.0.get(), 1);
    }

    /// The PMU's tie word keeps nothing written; the PMU's other words and
    /// the same offset elsewhere keep the word as written.
    #[test]
    fn the_pmu_tie_word_keeps_nothing_written() {
        let routed = devices();
        assert_eq!(
            routed.kept(&ones(regions::pmu::REGION, imm_hp_ck_power_0::OFFSET)),
            0
        );
        assert_eq!(
            routed.kept(&ones(regions::pmu::REGION, imm_hp_ck_power_0::OFFSET + 4)),
            u32::MAX
        );
        assert_eq!(
            routed.kept(&ones(regions::fe::REGION, imm_hp_ck_power_0::OFFSET)),
            u32::MAX
        );
    }

    /// A write of `word` at `offset` of the front end.
    fn front_end(offset: usize, word: u32) -> Write {
        Write {
            value: word,
            word,
            ..ones(regions::fe::REGION, offset)
        }
    }

    /// `devices` with `words` stored in the frequency memory, each at its address.
    fn with_memory(words: &[(u32, u32)]) -> PhyDevices<Counted> {
        let devices = devices();
        for &(address, data) in words {
            devices.written(&front_end(frequency_memory_data::OFFSET, data));
            let pulse = frequency_control::MEMORY_WRITE_PULSE_MASK
                | address << frequency_control::MEMORY_ADDRESS_LOW_START;
            devices.written(&front_end(frequency_control::OFFSET, pulse));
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
        assert!(devices.analog.space().written_bytes().is_empty());
        devices.written(&front_end(frequency_control::OFFSET, SWITCH));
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
                devices.analog.space().byte(address),
                Some(byte),
                "{address:?}"
            );
        }
        assert_eq!(devices.analog.space().written_bytes().len(), bytes.len());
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
            devices.written(&front_end(frequency_control::OFFSET, control));
            assert!(
                devices.analog.space().written_bytes().is_empty(),
                "{control:#x}"
            );
        }
    }

    /// The high byte of the master's read mask is a status: it holds nothing
    /// written, and no other word of the master loses a bit.
    #[test]
    fn the_read_mask_s_status_byte_keeps_nothing_written() {
        let devices = devices();
        assert_eq!(
            devices.kept(&ones(regions::i2c_ana_mst::REGION, ana_conf1::OFFSET)),
            0x00ff_ffff
        );
        assert_eq!(
            devices.kept(&ones(regions::i2c_ana_mst::REGION, ana_conf1::OFFSET + 4)),
            u32::MAX
        );
        assert_eq!(
            devices.kept(&ones(regions::fe::REGION, ana_conf1::OFFSET)),
            u32::MAX
        );
    }
}
