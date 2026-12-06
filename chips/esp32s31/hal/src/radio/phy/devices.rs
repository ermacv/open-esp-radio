//! The devices of the PHY's blocks as models for the journal of register
//! accesses, in one value that routes by region: each region has one
//! model, told of that region's accesses alone, and the answers of `rest`
//! answer the words no model owns. Two models of one region are a build
//! error ([`ROUTES`]).
//!
//! No device spans two regions. The front end's devices are one model of
//! one region ([`FrontEnd`]): PBUS's force test, its table memory, the
//! frequency synthesizer, the DC/IQ estimator, the power detector's SAR and
//! the TX DC measurement; what the estimator and the SAR need of PBUS (the
//! levels it forces) the front end passes them by name. PBUS's modem
//! enables are a model of their own region.

use oer_tools_test_journal::{Answers, Read, Region, Write};

use crate::regions;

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
    Temperature,
}

/// Each region with its model; every other region's accesses go to the
/// rest.
const ROUTES: [(Region, Route); 4] = [
    (regions::i2c_ana_mst::REGION, Route::Analog),
    (regions::fe::REGION, Route::FrontEnd),
    (regions::modem_syscon::REGION, Route::Modem),
    (regions::lp_tsens::REGION, Route::Temperature),
];

/// Whether no two of `routes` name one region.
const fn distinct(routes: &[(Region, Route)]) -> bool {
    let mut rest = routes;
    while let [(first, _), tail @ ..] = rest {
        let mut others = tail;
        while let [(other, _), more @ ..] = others {
            if first.base() == other.base() {
                return false;
            }
            others = more;
        }
        rest = tail;
    }
    true
}

const _: () = {
    if !distinct(&ROUTES) {
        panic!("two models of one region");
    }
};

/// The model of `region`'s accesses; none for the rest.
fn route(region: Region) -> Option<Route> {
    ROUTES
        .iter()
        .find(|(routed, _)| *routed == region)
        .map(|(_, route)| *route)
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

impl<A: Answers, S: AnalogSpace> Answers for PhyDevices<A, S> {
    fn written(&self, write: &Write) {
        match route(write.region) {
            Some(Route::Analog) => self.analog.written(write),
            Some(Route::FrontEnd) => self.fe.written(write),
            Some(Route::Modem) => self.modem.written(write),
            // The sensor's output is read-only: it keeps nothing written.
            Some(Route::Temperature) => {}
            None => self.rest.written(write),
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        match route(read.region) {
            Some(Route::Analog) => self.analog.answer(read),
            Some(Route::FrontEnd) => self.fe.answer(read),
            Some(Route::Modem) => self.modem.answer(read),
            Some(Route::Temperature) => self.temperature.answer(read),
            None => None,
        }
        .unwrap_or_else(|| self.rest.answer(read))
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use oer_chips_esp32s31_pac::{fe::estimator_control, modem_syscon::wifi_bb_cfg};
    use oer_tools_test_journal::{Answers, Read, Region, Width, Write};

    use super::{PbusScript, PhyDevices, ROUTES, Route, WifiBaseband, distinct};
    use crate::{radio::phy::registers::journal::HostIdle, regions};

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
            offset,
            width: Width::Word,
            value: u32::MAX,
            word: u32::MAX,
            now: 0,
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

    /// The routes name each region once; a list that names one twice is
    /// refused.
    #[test]
    fn two_routes_of_one_region_are_refused() {
        assert!(distinct(&ROUTES));
        assert!(!distinct(&[
            (regions::fe::REGION, Route::FrontEnd),
            (regions::lp_tsens::REGION, Route::Temperature),
            (regions::fe::REGION, Route::Modem),
        ]));
    }
}
