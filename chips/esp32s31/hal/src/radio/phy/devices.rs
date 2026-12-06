//! The devices of the PHY's blocks as models for the journal of register
//! accesses, in one value: each model is told of the writes of the words
//! it owns and answers their reads, and the answers not yet made models
//! answer the rest.

use oer_tools_test_journal::{Answers, Read, Write};

pub use crate::peripherals::analog_bus::model::{
    AnalogAsWritten, AnalogMaster, AnalogSpace, HostScript,
};

pub use super::{
    baseband::model::{Comparator, Measurement, TxDcMeasurement, TxDcScript},
    frequency::model::{FrequencyReadiness, FrequencySynthesizer, MemoryWord},
    iq_estimator::model::{Accumulators, Activity, Estimator, EstimatorScript, Readiness, Signal},
    memory::model::PbusTable,
    pbus::model::{ModemEnables, Pbus, PbusScript, Published, WifiBaseband},
    power_detector::model::{Conversion, Samples, Sar, SarScript},
};
pub use temperature::{SensorOutput, TemperatureSensor};

mod temperature;

/// The device models of a run, and `rest`, the answers of every other word.
#[derive(Debug)]
pub struct PhyDevices<A, S = AnalogAsWritten> {
    /// The analog I2C master and the devices behind it.
    pub analog: AnalogMaster<S>,
    /// PBUS's force test.
    pub pbus: Pbus,
    /// The modem's enables.
    pub modem: ModemEnables,
    /// The PBUS table memory.
    pub pbus_table: PbusTable,
    /// The temperature sensor, its output as written unless a test
    /// scripts a code.
    pub temperature: TemperatureSensor,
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
    /// The answers of the words no model owns.
    pub rest: A,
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
            pbus: Pbus::new(pbus),
            modem: ModemEnables::new(wifi_baseband),
            pbus_table: PbusTable::new(),
            temperature: TemperatureSensor::new(SensorOutput::AsWritten),
            frequency: FrequencySynthesizer::new(0),
            estimator: Estimator::new(EstimatorScript::QUIET),
            sar: Sar::new(SarScript::QUIET),
            tx_dc: TxDcMeasurement::new(TxDcScript::QUIET),
            rest,
        }
    }
}

impl<A: Answers, S: AnalogSpace> Answers for PhyDevices<A, S> {
    fn written(&self, write: &Write) {
        self.analog.written(write);
        self.pbus.written(write);
        self.modem.written(write);
        self.pbus_table.written(write);
        self.frequency.written(write);
        self.estimator.written(write);
        self.sar.written(write);
        self.tx_dc.written(write);
        self.rest.written(write);
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        self.analog
            .answer(read)
            .or_else(|| self.pbus.answer(read))
            .or_else(|| self.modem.answer(read))
            .or_else(|| self.temperature.answer(read))
            .or_else(|| self.frequency.answer(read))
            .or_else(|| self.estimator.answer(read, &self.pbus))
            .or_else(|| self.sar.answer(read, &self.pbus))
            .or_else(|| self.tx_dc.answer(read))
            .unwrap_or_else(|| self.rest.answer(read))
    }
}
