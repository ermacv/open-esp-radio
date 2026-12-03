//! The RX gain's calibration and publication, whole ([`rx_gain`]), its
//! inputs and its outcome. The gain encodings are generated at compile
//! time; the measured DC tables live in the caller's place.

use core::marker::PhantomData;

use crate::{
    analog::{
        i2c::{self, FieldValue},
        pbus::{ForceTest, PbusPath, PbusPoint, Selector},
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::{
        baseband::{
            PhyGeneratedRxGainTable, PhyRxGainBank, PhyRxGainEntry, PhyRxGainMemoryParameters,
            generate_phy_rx_gain_table, phy_generated_rx_gain_memory_entry,
        },
        estimator::PhyDcIqEstimateOutcome,
    },
    executor::wait::{PhyShortDelay, WaitTally},
    fault::PhyFault,
    ordinal::Ordinal,
    record::{PhyRecord, WaitSite},
    rx::{
        dc_offset::{ControlCleared, PhyRxDcMinimumRequest, rx_dc_minimum},
        gain_calibration::{
            FINE_CODES, FinePosition, PhyRxDcCalibrationOutcome, PhyRxDcCalibrationPolicyState,
            PhyRxDcCalibrationRequest, PhyRxDcCalibrationStage, PhyRxGainDcBank,
            PhyRxGainDcParameters, PhyRxGainDcQuality, PhyRxGainTables, SHARED_CALIBRATION_GAIN,
            WIFI_CALIBRATION_GAIN, calibration_path, calibration_threshold, fine_code, rx_off,
            rx_on, set_rx_gain_transaction, shared_mixer_dgain_transaction,
        },
    },
    tracking::observation::{Event, Operation},
};
use oer_chips_esp32s31_hal::{
    system::owner::SharedPhyContext,
    types::{PhyClockPair, PhyRxGainDcCalibration},
};
use oer_portable_settle::{SettleCounter, SettleLimit};

/// Fixed gain encodings depend only on the hardware bank. They are generated
/// once at compile time; measured DC corrections remain in each PHY owner.
pub(super) const fn generated_table(bank: PhyRxGainBank) -> &'static PhyGeneratedRxGainTable {
    static WIFI: PhyGeneratedRxGainTable = generate_phy_rx_gain_table(PhyRxGainBank::Wifi);
    static SHARED: PhyGeneratedRxGainTable = generate_phy_rx_gain_table(PhyRxGainBank::Shared);
    match bank {
        PhyRxGainBank::Wifi => &WIFI,
        PhyRxGainBank::Shared => &SHARED,
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxGainPublishFailure {
    PbusTimedOut {
        bank: PhyRxGainBank,
        transaction: ForceTest,
    },
}

/// Explicit vendor `phy_param` inputs of complete
/// `libphy.a[phy_rx_gain.o]::phy_set_rx_gain_table`, size 650.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainInitParameters {
    pub dc_calibrated: bool,
    pub tables_initialized: bool,
    pub dc: PhyRxGainDcParameters,
    pub memory: PhyRxGainMemoryParameters,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainInitOutcome {
    /// The DC calibration's convergence, when it ran; its tables are in the
    /// place the caller lent.
    pub dc: Option<PhyRxGainDcQuality>,
    pub generated_tables: bool,
    pub wifi_last_index: u8,
    pub shared_last_index: u8,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxGainInitFailure {
    Dc(crate::rx::gain_calibration::PhyRxGainDcFailure),
    Publish(PhyRxGainPublishFailure),
}

/// Every PBUS force test, DC/IQ estimate and restore-slot refusal of the
/// RX gain's procedure is recorded at this site.
const SITE: WaitSite = WaitSite::RxGain;

/// The table frequency the calibration's DC searches run at: 2 484 MHz.
const CALIBRATION_FREQUENCY: TableFrequency = table_frequency!(0x9b4);

/// The shared RX gain calibration's enable, off for the shared bank's
/// searches and on again after them.
const SHARED_CALIBRATION_OFF: FieldValue = routed!(
    i2c::analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
    0
);
pub(crate) const SHARED_CALIBRATION_ON: FieldValue = routed!(
    i2c::analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
    1
);

/// The estimate's control word of every search of the calibration.
/// SOURCE: `phy_pbus_rx_dco_cal_1step_new`'s callers in `phy_rx_cal.o`.
const SEARCH_CONTROL: u16 = 0x800;

/// The settle before each search's estimate.
pub(crate) const SEARCH_SETTLE_MICROS: u64 = 10;
const SEARCH_SETTLE: SettleLimit = match SettleLimit::new(oer_portable_time::Duration::from_micros(
    SEARCH_SETTLE_MICROS,
)) {
    Some(limit) => limit,
    None => panic!("the search's settle lies within the longest a settle may wait"),
};

/// The PBUS paths the calibration forces on, as the bank's set-up writes
/// them; the take-down's three are its `rx_off`.
const RX_ON_COUNT: u8 = 7;
const RX_OFF_COUNT: u8 = 3;

/// A search round's measurements: whether each is the high one, and the
/// level forced before it. A baseband round measures at its low level and
/// then its high one; a radio round once, with no level.
const BASEBAND_LEVELS: [(bool, Option<u16>); 2] = [(false, Some(0)), (true, Some(0x20))];
const RADIO_LEVELS: [(bool, Option<u16>); 1] = [(false, None)];

/// The DCO's code of the radio and baseband stages before a search.
const DCO_UNSET: u16 = 0x100;

/// The longest [`rx_gain`] spins: both banks' set-ups and take-downs, the
/// shared field's two writes, every gain's force tests and search, the five
/// fine searches, then both banks' publication.
#[cfg(test)]
pub(crate) const RX_GAIN_BOUND: oer_portable_time::Duration = {
    use crate::analog::pbus::FORCE_TEST_BOUND;
    let force = FORCE_TEST_BOUND.as_micros();
    let field =
        crate::analog::i2c::FIELD_WRITE_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS;
    let minimum = crate::rx::dc_offset::RX_DC_MINIMUM_BOUND.as_micros();
    // A baseband search's round: two DCO forces, two levels, two settles and
    // two minimums; a radio search's: two forces, a settle and a minimum.
    let baseband =
        BASEBAND_ROUNDS as u64 * (4 * force + 2 * SEARCH_SETTLE_MICROS + 2 * minimum) + 2 * force;
    let radio = RADIO_ROUNDS as u64 * (2 * force + SEARCH_SETTLE_MICROS + minimum) + 2 * force;
    let wifi = WIFI_CALIBRATION_GAIN.len() as u64;
    let shared = SHARED_CALIBRATION_GAIN.len() as u64;
    // Each gain's four DCO forces and three gain forces, and the shared
    // bank's mixer force.
    let gains = wifi * (7 * force + baseband) + shared * (8 * force + baseband);
    let fine = FINE_CODES as u64 * (force + radio);
    let bank = crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
        + (RX_ON_COUNT + RX_OFF_COUNT) as u64 * force
        + 3;
    let publish = 2 * (2 * RX_ON_COUNT as u64 * force + 3);
    oer_portable_time::Duration::from_micros(2 * bank + force + 2 * field + gains + fine + publish)
};
#[cfg(test)]
pub(crate) const BASEBAND_ROUNDS: u8 = 12;
#[cfg(test)]
pub(crate) const RADIO_ROUNDS: u8 = 8;

/// The RX gain's calibration and publication, whole: pinned libphy
/// `phy_set_rx_gain_table` with its DC calibration
/// (`phy_pbus_rx_dco_cal_1step_new` over `phy_rxdc_est_min`, the fine
/// codes of `phy_rxdc_fine_cal`) and the gain memory's two banks
/// (`phy_wr_rx_gain_mem_new`).
///
/// The tables are written into `tables`, the caller's place: the
/// calibration clears them and fills them; the publication reads them.
/// The caller publishes them after `Ok`. `observe` is given each phase's
/// edges and, with `radio-health`, each estimate and each search's
/// correction.
///
/// Every level is a guard: the DC control's clearing, each bank's set-up,
/// the shared bank's field, each search's control clearing and its forced
/// codes, and each bank's publication. Every way out takes them down.
///
/// # Errors
///
/// The first fault: a force test ([`PhyFault::Pbus`]) or an estimate
/// ([`PhyFault::EstimatorReady`]) at [`WaitSite::RxGain`], the restore slot
/// ([`PhyFault::RestoreSlot`]) at the same site, the table frequency at
/// [`WaitSite::RxProgramFrequency`], the shared field's write at
/// [`WaitSite::RxProgramField`].
pub(crate) fn rx_gain<
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
    O: FnMut(Operation, Event),
>(
    counter: &K,
    registers: &mut R,
    parameters: &PhyRxGainInitParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
    observe: O,
) -> Result<PhyRxGainInitOutcome, PhyFault> {
    const {
        if (D::MAX_MICROS as u64) < SEARCH_SETTLE_MICROS {
            panic!("the backend completes the search's settle");
        }
    }
    let mut phases = Phases {
        observe,
        current: None,
    };
    let result =
        rx_gain_phases::<D, K, R, O>(counter, registers, parameters, tables, record, &mut phases);
    phases.end(if result.is_ok() {
        Event::Completed
    } else {
        Event::Failed
    });
    result
}

/// The phase the procedure is in, told to the observer at each edge.
struct Phases<O: FnMut(Operation, Event)> {
    observe: O,
    current: Option<Operation>,
}

impl<O: FnMut(Operation, Event)> Phases<O> {
    fn enter(&mut self, phase: Operation) {
        if self.current == Some(phase) {
            return;
        }
        if let Some(old) = self.current.replace(phase) {
            (self.observe)(old, Event::Completed);
        }
        (self.observe)(phase, Event::Started);
    }

    fn end(&mut self, event: Event) {
        if let Some(old) = self.current.take() {
            (self.observe)(old, event);
        }
    }

    #[cfg(feature = "radio-health")]
    fn health(&mut self, event: Event) {
        (self.observe)(Operation::RxGainDcPhase, event);
    }
}

fn rx_gain_phases<
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
    O: FnMut(Operation, Event),
>(
    counter: &K,
    registers: &mut R,
    parameters: &PhyRxGainInitParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
    phases: &mut Phases<O>,
) -> Result<PhyRxGainInitOutcome, PhyFault> {
    let initialized = parameters.tables_initialized;
    let dc = if !parameters.dc_calibrated && !initialized {
        phases.enter(Operation::RxGainControlPhase);
        // A calibration starts from cleared tables; the publication reads
        // what it fills.
        *tables = PhyRxGainTables::CLEARED;
        let mut root = ControlCleared::open(registers, record, SITE)?;
        phases.enter(Operation::RxGainDcPhase);
        let (registers, record) = root.parts();
        let quality =
            calibrate::<D, K, R, O>(counter, registers, parameters.dc, tables, record, phases)?;
        phases.enter(Operation::RxGainControlPhase);
        root.end()?;
        Some(quality)
    } else {
        None
    };
    if !initialized {
        phases.enter(Operation::RxGainPublishPhase);
        for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
            publish::<D, K, R>(counter, registers, parameters.memory, tables, bank, record)?;
        }
    }
    phases.enter(Operation::RxGainControlPhase);
    oer_chips_esp32s31_hal::radio::phy::agc::configure_rx_gain_limits(
        registers,
        generated_table(PhyRxGainBank::Wifi).last_index,
    );
    oer_chips_esp32s31_hal::radio::phy::baseband::enable_iq_correction(registers);
    Ok(PhyRxGainInitOutcome {
        dc,
        generated_tables: !initialized,
        wifi_last_index: generated_table(PhyRxGainBank::Wifi).last_index,
        shared_last_index: generated_table(PhyRxGainBank::Shared).last_index,
    })
}

/// Both banks' DC searches, the shared bank first: each in its bank's
/// level, the shared one inside its field's.
fn calibrate<
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
    O: FnMut(Operation, Event),
>(
    counter: &K,
    registers: &mut R,
    dc: PhyRxGainDcParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
    phases: &mut Phases<O>,
) -> Result<PhyRxGainDcQuality, PhyFault> {
    use crate::analog::pbus::{BB_FIRST, force};
    let mut search = Search {
        counter,
        dc,
        phases,
        quality: PhyRxGainDcQuality::EMPTY,
    };
    for bank in [PhyRxGainDcBank::Shared, PhyRxGainDcBank::Wifi] {
        let mut level =
            CalibrationBank::<D, K, R>::open(counter, registers, record, dc.pbus_rx_path_value)?;
        let (registers, record) = level.parts();
        match bank {
            PhyRxGainDcBank::Shared => {
                let value =
                    oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, BB_FIRST);
                force(
                    counter,
                    registers,
                    ForceTest::new(BB_FIRST, value | 2),
                    record,
                    SITE,
                )?;
                let mut field = SharedCalibrationOff::open(counter, registers, record)?;
                let (registers, record) = field.parts();
                search.bank::<D, R, { SHARED_CALIBRATION_GAIN.len() }>(
                    registers,
                    record,
                    bank,
                    &SHARED_CALIBRATION_GAIN,
                    &mut tables.shared_index_dc,
                    &mut tables.wifi_fine_dc,
                )?;
                field.end()?;
            }
            PhyRxGainDcBank::Wifi => search.bank::<D, R, { WIFI_CALIBRATION_GAIN.len() }>(
                registers,
                record,
                bank,
                &WIFI_CALIBRATION_GAIN,
                &mut tables.wifi_index_dc,
                &mut tables.wifi_fine_dc,
            )?,
        }
        level.end()?;
    }
    Ok(search.quality)
}

/// What every search of a calibration shares.
struct Search<'a, K: ?Sized, O: FnMut(Operation, Event)> {
    counter: &'a K,
    dc: PhyRxGainDcParameters,
    phases: &'a mut Phases<O>,
    /// Each search's convergence, as the searches end.
    quality: PhyRxGainDcQuality,
}

impl<K: SettleCounter + WaitTally + ?Sized, O: FnMut(Operation, Event)> Search<'_, K, O> {
    /// One bank's gains in order, each set up and searched; after the
    /// Wi-Fi bank's first gain, the five fine searches.
    fn bank<D: PhyShortDelay, R: SharedPhyContext, const N: usize>(
        &mut self,
        registers: &mut R,
        record: &mut PhyRecord,
        bank: PhyRxGainDcBank,
        gains: &[u16; N],
        index_dc: &mut [[u16; 2]; N],
        fine_dc: &mut [[u16; 2]; FINE_CODES],
    ) -> Result<(), PhyFault> {
        use crate::analog::pbus::force;
        let pbus_rx_path_value = self.dc.pbus_rx_path_value;
        let mut position = Some(Ordinal::<N>::FIRST);
        while let Some(gain) = position {
            let index = gain.get();
            let baseband = if bank == PhyRxGainDcBank::Wifi && index != 0 {
                FinePosition::FIRST.at(fine_dc)
            } else {
                [DCO_UNSET; 2]
            };
            let encoded = u32::from(gain.at(gains)) << 12;
            let mut commands = [
                ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), DCO_UNSET),
                ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), DCO_UNSET),
                ForceTest::new(
                    PbusPoint::new(Selector::DcoA, PbusPath::Second),
                    baseband[0],
                ),
                ForceTest::new(
                    PbusPoint::new(Selector::DcoB, PbusPath::Second),
                    baseband[1],
                ),
                set_rx_gain_transaction(encoded, pbus_rx_path_value, 0),
                set_rx_gain_transaction(encoded, pbus_rx_path_value, 1),
                set_rx_gain_transaction(encoded, pbus_rx_path_value, 2),
            ]
            .into_iter();
            for command in &mut commands {
                force(self.counter, registers, command, record, SITE)?;
            }
            if bank == PhyRxGainDcBank::Shared {
                force(
                    self.counter,
                    registers,
                    shared_mixer_dgain_transaction(index, pbus_rx_path_value),
                    record,
                    SITE,
                )?;
            }
            let request = PhyRxDcCalibrationRequest {
                shared_radio: bank == PhyRxGainDcBank::Shared,
                stage: PhyRxDcCalibrationStage::Baseband,
                control: SEARCH_CONTROL,
                initial: if index == 0 {
                    [DCO_UNSET; 2]
                } else {
                    Ordinal::<N>::FIRST.at(index_dc)
                },
                gain_index: index,
                rx_saturation_detected: self.dc.rx_saturation_detected,
            };
            let outcome = self.search::<D, R>(
                registers,
                record,
                request,
                #[cfg(feature = "radio-health")]
                None,
            )?;
            *gain.slot(index_dc) = outcome.configuration;
            match bank {
                PhyRxGainDcBank::Shared => self.quality.record_shared(index, outcome.converged),
                PhyRxGainDcBank::Wifi => {
                    self.quality.record_wifi_baseband(index, outcome.converged);
                }
            }
            if bank == PhyRxGainDcBank::Wifi && index == 0 {
                self.fine::<D, R>(registers, record, fine_dc)?;
            }
            position = gain.next();
        }
        Ok(())
    }

    /// `phy_rxdc_fine_cal`: a radio search at each fine code, each from
    /// the last one's codes.
    fn fine<D: PhyShortDelay, R: SharedPhyContext>(
        &mut self,
        registers: &mut R,
        record: &mut PhyRecord,
        fine_dc: &mut [[u16; 2]; FINE_CODES],
    ) -> Result<(), PhyFault> {
        let mut current = [DCO_UNSET; 2];
        let mut position = Some(FinePosition::FIRST);
        while let Some(fine) = position {
            crate::analog::pbus::force(
                self.counter,
                registers,
                ForceTest::new(crate::analog::pbus::BB_SECOND, fine_code(fine)),
                record,
                SITE,
            )?;
            let request = PhyRxDcCalibrationRequest {
                shared_radio: false,
                stage: PhyRxDcCalibrationStage::Radio,
                control: SEARCH_CONTROL,
                initial: current,
                gain_index: 0,
                rx_saturation_detected: self.dc.rx_saturation_detected,
            };
            let outcome = self.search::<D, R>(
                registers,
                record,
                request,
                #[cfg(feature = "radio-health")]
                Some(fine),
            )?;
            self.quality.record_wifi_fine(fine.get(), outcome.converged);
            current = outcome.configuration;
            *fine.slot(fine_dc) = outcome.configuration;
            position = fine.next();
        }
        Ok(())
    }

    /// `phy_pbus_rx_dco_cal_1step_new`, one search: the control field held
    /// cleared, the population of the PBUS result's six low bits, then
    /// rounds of the forced codes, the level, the settle and the minimum
    /// until the policy ends it; the codes it found are forced last.
    fn search<D: PhyShortDelay, R: SharedPhyContext>(
        &mut self,
        registers: &mut R,
        record: &mut PhyRecord,
        request: PhyRxDcCalibrationRequest,
        // The fine code names a health observation only.
        #[cfg(feature = "radio-health")] fine: Option<FinePosition>,
    ) -> Result<PhyRxDcCalibrationOutcome, PhyFault> {
        use crate::analog::pbus::{BB_SECOND, force};
        let counter = self.counter;
        let mut cleared = ControlCleared::open(registers, record, SITE)?;
        let (registers, record) = cleared.parts();
        let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, BB_SECOND);
        let population = (value & 0x3f).count_ones() as u8;
        let threshold = calibration_threshold(request, population);
        let path = calibration_path(request.stage);
        let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
        let mut forced = ForcedCodes::open(counter, registers, record, path, request.initial);
        let (registers, record) = forced.parts();
        let baseband = request.stage == PhyRxDcCalibrationStage::Baseband;
        let levels: &[(bool, Option<u16>)] = if baseband {
            &BASEBAND_LEVELS
        } else {
            &RADIO_LEVELS
        };
        let outcome = loop {
            for (selector, code) in [
                (Selector::DcoA, policy.current[0]),
                (Selector::DcoB, policy.current[1]),
            ] {
                force(
                    counter,
                    registers,
                    ForceTest::new(PbusPoint::new(selector, path), code),
                    record,
                    SITE,
                )?;
            }
            let mut terminal = None;
            for &(high, level) in levels {
                if let Some(level) = level {
                    force(
                        counter,
                        registers,
                        ForceTest::new(BB_SECOND, level),
                        record,
                        SITE,
                    )?;
                }
                D::settle(counter, SEARCH_SETTLE);
                let minimum = PhyRxDcMinimumRequest {
                    measurement: policy
                        .iteration
                        .wrapping_mul(2)
                        .wrapping_add(u8::from(high)),
                    control: request.control,
                    mode: u8::from(baseband),
                    rx_saturation_detected: request.rx_saturation_detected,
                    previous: if baseband && !high {
                        policy.low
                    } else {
                        policy.measurement
                    },
                };
                #[cfg(feature = "radio-health")]
                let context = crate::tracking::observation::health::Context {
                    gain: request.gain_index,
                    measurement: minimum.measurement,
                    shared_radio: request.shared_radio,
                    radio_stage: !baseband,
                    fine_code: fine.map(FinePosition::get),
                    high_level: high,
                    frequency_code: Some(CALIBRATION_FREQUENCY.mhz()),
                };
                let phases = &mut *self.phases;
                let found = rx_dc_minimum::<D, K>(
                    counter,
                    registers,
                    minimum,
                    record,
                    SITE,
                    |estimate: &PhyDcIqEstimateOutcome| {
                        #[cfg(feature = "radio-health")]
                        phases.health(Event::DcIq(
                            crate::tracking::observation::health::DcIq::observed(context, estimate),
                        ));
                        #[cfg(not(feature = "radio-health"))]
                        let _: (&PhyDcIqEstimateOutcome, &mut Phases<O>) = (estimate, phases);
                    },
                )?;
                terminal = policy.accept(
                    request,
                    population,
                    threshold,
                    high,
                    found.estimate,
                    found.readiness_activity_edges,
                );
                #[cfg(feature = "radio-health")]
                if let Some(outcome) = terminal {
                    self.phases.health(Event::RxDcCorrection(
                        crate::tracking::observation::health::Correction {
                            context,
                            configuration: outcome.configuration,
                            iterations: outcome.iterations,
                            converged: outcome.converged,
                        },
                    ));
                }
            }
            if let Some(outcome) = terminal {
                break outcome;
            }
        };
        forced.end(outcome.configuration)?;
        cleared.end()?;
        Ok(outcome)
    }
}

/// One bank's gain memory, published: `phy_wr_rx_gain_mem_new` inside its
/// PBUS level. The receive paths on, both clocks on, every entry of the
/// bank's generated table with its DC pairs, both clocks off, the paths
/// forced again.
fn publish<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    memory: PhyRxGainMemoryParameters,
    tables: &PhyRxGainTables,
    bank: PhyRxGainBank,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    use oer_chips_esp32s31_hal::radio::phy::{memory as gain_memory, pbus};
    let mut level = Debug::<D, K, R>::open(counter, registers);
    let registers = level.registers();
    for index in 0..RX_ON_COUNT {
        crate::analog::pbus::force(
            counter,
            registers,
            rx_on(index, memory.parameter_002),
            record,
            SITE,
        )?;
    }
    pbus::configure_rx_clock(registers, PhyClockPair::Enabled);
    pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
    let table = generated_table(bank);
    let mut entry = PhyRxGainEntry::FIRST;
    loop {
        gain_memory::program_gain_memory_entry(
            registers,
            phy_generated_rx_gain_memory_entry(tables, memory, bank, table, entry),
        );
        match entry.next() {
            Some(next) if entry.get() != table.last_index => entry = next,
            _ => break,
        }
    }
    pbus::configure_rx_clock(registers, PhyClockPair::Disabled);
    pbus::configure_tx_clock(registers, PhyClockPair::Disabled);
    for index in 0..RX_ON_COUNT {
        crate::analog::pbus::force(
            counter,
            registers,
            rx_on(index, memory.parameter_002),
            record,
            SITE,
        )?;
    }
    Ok(())
}

/// PBUS in its debug mode, made by that write; the work mode is its
/// take-down, a write and its two settles, which nothing can refuse.
struct Debug<'a, D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    delay: PhantomData<fn() -> D>,
}

impl<'a, D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    Debug<'a, D, K, R>
{
    fn open(counter: &'a K, registers: &'a mut R) -> Self {
        oer_chips_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
        );
        Self {
            counter,
            registers,
            delay: PhantomData,
        }
    }

    fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Drop
    for Debug<'_, D, K, R>
{
    fn drop(&mut self) {
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
    }
}

/// A take-down owed, held by one level alone.
struct Owed(());

/// One bank's calibration set-up as a level: the DC calibration's
/// registers, the table frequency, PBUS's debug mode, the receive paths
/// forced on and both clocks on. Its take-down is `phy_rxdc_cal_clear`'s:
/// both clocks off, three paths forced off, the work mode, the registers
/// back.
struct CalibrationBank<
    'a,
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    /// The take-down still owed. The one `Option` "A state is a sum"
    /// admits: [`CalibrationBank::end`] gives it away through `&mut self`,
    /// so that the destructor does not run it twice.
    owed: Option<Owed>,
    delay: PhantomData<fn() -> D>,
}

impl<'a, D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    CalibrationBank<'a, D, K, R>
{
    /// The registers' write opens the level; the rest of the set-up runs
    /// inside it, so that a fault in it takes the whole level down.
    fn open(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut PhyRecord,
        pbus_rx_path_value: u8,
    ) -> Result<Self, PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
        crate::hardware::configure_phy_rx_gain_dc_registers(
            registers,
            PhyRxGainDcCalibration::Enabled,
        );
        let mut level = Self {
            counter,
            registers,
            record,
            owed: Some(Owed(())),
            delay: PhantomData,
        };
        let (registers, record) = level.parts();
        crate::analog::rfpll::set_table_frequency::<D, K>(
            counter,
            registers,
            CALIBRATION_FREQUENCY,
            record,
            WaitSite::RxProgramFrequency,
        )?;
        oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(registers));
        for index in 0..RX_ON_COUNT {
            crate::analog::pbus::force(
                counter,
                registers,
                rx_on(index, pbus_rx_path_value),
                record,
                SITE,
            )?;
        }
        pbus::configure_rx_clock(registers, PhyClockPair::Enabled);
        pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
        Ok(level)
    }

    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
        self.owed.take()?;
        pbus::configure_rx_clock(self.registers, PhyClockPair::Disabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Disabled);
        let mut first = None;
        for index in 0..RX_OFF_COUNT {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                rx_off(index),
                self.record,
                SITE,
            ) {
                first = first.or(Some(fault));
            }
        }
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        crate::hardware::configure_phy_rx_gain_dc_registers(
            self.registers,
            PhyRxGainDcCalibration::Disabled,
        );
        first
    }

    /// The take-down on the success arm: what it observed is the bank's
    /// fault.
    fn end(mut self) -> Result<(), PhyFault> {
        self.take_down().map_or(Ok(()), Err)
    }
}

impl<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Drop
    for CalibrationBank<'_, D, K, R>
{
    fn drop(&mut self) {
        // The last resort, on a way out that carries its own fault: a
        // force test that ran out is in the record, and nobody is left
        // to answer.
        self.take_down();
    }
}

/// The shared RX gain calibration's enable held off for the shared
/// bank's searches, made by that write; its take-down writes it on.
struct SharedCalibrationOff<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    /// The take-down still owed, given away by [`SharedCalibrationOff::end`]
    /// through `&mut self`: the one `Option` "A state is a sum" admits.
    owed: Option<Owed>,
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    SharedCalibrationOff<'a, K, R>
{
    fn open(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut PhyRecord,
    ) -> Result<Self, PhyFault> {
        i2c::write_field(
            counter,
            registers,
            SHARED_CALIBRATION_OFF,
            record,
            WaitSite::RxProgramField,
        )?;
        Ok(Self {
            counter,
            registers,
            record,
            owed: Some(Owed(())),
        })
    }

    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        self.owed.take()?;
        i2c::write_field(
            self.counter,
            self.registers,
            SHARED_CALIBRATION_ON,
            self.record,
            WaitSite::RxProgramField,
        )
        .err()
    }

    /// The take-down on the success arm: what it observed is the bank's
    /// fault.
    fn end(mut self) -> Result<(), PhyFault> {
        self.take_down().map_or(Ok(()), Err)
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Drop
    for SharedCalibrationOff<'_, K, R>
{
    fn drop(&mut self) {
        // The last resort: a write that ran out is in the record, and
        // nobody is left to answer.
        self.take_down();
    }
}

/// A search's DCO codes forced at its stage's path, made by the first
/// round's force tests; its take-down forces the codes the search ends
/// with: the ones it found on the success arm, its initial ones on every
/// other way out.
struct ForcedCodes<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    path: PbusPath,
    /// The codes the take-down forces, while it is owed; given away by
    /// [`ForcedCodes::end`] through `&mut self`: the one `Option` "A state
    /// is a sum" admits.
    owed: Option<[u16; 2]>,
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> ForcedCodes<'a, K, R> {
    fn open(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut PhyRecord,
        path: PbusPath,
        initial: [u16; 2],
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            path,
            owed: Some(initial),
        }
    }

    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        let codes = self.owed.take()?;
        let mut first = None;
        for (selector, code) in [(Selector::DcoA, codes[0]), (Selector::DcoB, codes[1])] {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                ForceTest::new(PbusPoint::new(selector, self.path), code),
                self.record,
                SITE,
            ) {
                first = first.or(Some(fault));
            }
        }
        first
    }

    /// The take-down on the success arm, with the codes the search found:
    /// what it observed is the search's fault.
    fn end(mut self, found: [u16; 2]) -> Result<(), PhyFault> {
        if let Some(codes) = self.owed.as_mut() {
            *codes = found;
        }
        self.take_down().map_or(Ok(()), Err)
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Drop for ForcedCodes<'_, K, R> {
    fn drop(&mut self) {
        // The last resort, with the initial codes: a force test that ran
        // out is in the record, and nobody is left to answer.
        self.take_down();
    }
}
