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
    scope::{Level, within},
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

/// Explicit vendor `phy_param` inputs of complete
/// `libphy.a[phy_rx_gain.o]::phy_set_rx_gain_table`, size 650.
///
/// The vendor's two completion bits (`0x80`, DC calibrated; `0x200`,
/// tables initialized) skip the DC calibration and the publication when
/// set. Both are clear at every caller: the registration reads them right
/// after its profile step cleared them, and the tracking's parent clears
/// them before its call. So the procedure always calibrates and publishes,
/// and the bits are not inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainInitParameters {
    pub dc: PhyRxGainDcParameters,
    pub memory: PhyRxGainMemoryParameters,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxGainInitOutcome {
    /// The DC calibration's convergence; its tables are in the place the
    /// caller lent.
    pub dc: PhyRxGainDcQuality,
}

/// The generated gain tables' last indices, capped at the RX table's entry
/// count as the vendor's `phy_set_rx_gain_table` stores them
/// (`phy_param+0x121` for Wi-Fi, `+0x120` for the shared bank): constants
/// of the build, evaluated here at compile time.
pub(crate) const WIFI_TABLE_LAST_INDEX: u8 =
    capped(generate_phy_rx_gain_table(PhyRxGainBank::Wifi).last_index);
pub(crate) const SHARED_TABLE_LAST_INDEX: u8 =
    capped(generate_phy_rx_gain_table(PhyRxGainBank::Shared).last_index);

const fn capped(last: u8) -> u8 {
    if last < crate::calibration::baseband::PHY_RX_TABLE_ENTRY_COUNT {
        last
    } else {
        crate::calibration::baseband::PHY_RX_TABLE_ENTRY_COUNT
    }
}

/// The proof that [`rx_gain`] wrote its tables' place whole; a reader
/// borrows the place from it.
pub struct RxGainWritten<'a> {
    place: &'a PhyRxGainTables,
    outcome: PhyRxGainInitOutcome,
}

impl<'a> RxGainWritten<'a> {
    /// The tables the procedure wrote.
    pub const fn place(&self) -> &'a PhyRxGainTables {
        self.place
    }

    /// The procedure's outcome beside its tables.
    pub const fn outcome(&self) -> PhyRxGainInitOutcome {
        self.outcome
    }
}

/// Every PBUS force test and DC/IQ estimate of the RX gain's procedure is
/// recorded at this site.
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
/// calibration writes every pair before it reads one, so it reads nothing
/// the caller lent; the publication reads them.
/// The caller publishes them after `Ok`. `observe` is given each phase's
/// edges and, with `radio-health`, each estimate and each search's
/// correction.
///
/// Every level is run by its scope ([`within`]): the DC control's
/// clearing, each bank's set-up, the shared bank's field, each search's
/// control clearing and its forced codes, and each bank's publication.
/// Every way out takes them down, a set-up that failed in its middle
/// included.
///
/// # Errors
///
/// The first fault: a force test ([`PhyFault::Pbus`]) or an estimate
/// ([`PhyFault::EstimatorReady`]) at [`WaitSite::RxGain`], the table frequency at
/// [`WaitSite::RxGainFrequency`], the shared field's write at
/// [`WaitSite::RxGainField`].
pub(crate) fn rx_gain<
    'a,
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
    O: FnMut(Operation, Event),
>(
    counter: &K,
    registers: &mut R,
    parameters: PhyRxGainInitParameters,
    tables: &'a mut PhyRxGainTables,
    record: &mut PhyRecord,
    observe: O,
) -> Result<RxGainWritten<'a>, PhyFault> {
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
    let outcome = result?;
    Ok(RxGainWritten {
        place: tables,
        outcome,
    })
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
    parameters: PhyRxGainInitParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
    phases: &mut Phases<O>,
) -> Result<PhyRxGainInitOutcome, PhyFault> {
    phases.enter(Operation::RxGainControlPhase);
    let dc = within(ControlCleared::new(&mut *registers), |root| {
        phases.enter(Operation::RxGainDcPhase);
        let quality = calibrate::<D, K, R, O>(
            counter,
            root.registers(),
            parameters.dc,
            tables,
            record,
            phases,
        )?;
        phases.enter(Operation::RxGainControlPhase);
        Ok(quality)
    })?;
    phases.enter(Operation::RxGainPublishPhase);
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        publish::<D, K, R>(counter, registers, parameters.memory, tables, bank, record)?;
    }
    phases.enter(Operation::RxGainControlPhase);
    oer_chips_esp32s31_hal::radio::phy::agc::configure_rx_gain_limits(
        registers,
        generated_table(PhyRxGainBank::Wifi).last_index,
    );
    // REDUNDANT: the IQ correction's enable, the second of three in a
    // registration's baseband: the RX table's init's `phy_reg_init` wrote
    // it before, the register init's `phy_reg_init` writes it after
    // (`hardware::configure_phy_registers`); no write between clears it by
    // the program's calls. Not known: whether a level of this procedure
    // writes that bit in its other baseband words (its take-downs are not
    // read for it), and whether the tracking's RX gain, which runs without
    // the register init after it, needs it; so it stays.
    oer_chips_esp32s31_hal::radio::phy::baseband::enable_iq_correction(registers);
    Ok(PhyRxGainInitOutcome { dc })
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
        let level = CalibrationBank::<D, K, R>::new(counter, &mut *registers, &mut *record);
        within(level, |level| {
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
                    let field = SharedCalibrationOff::new(counter, registers, record);
                    within(field, |field| {
                        let (registers, record) = field.parts();
                        search.bank::<D, R, { SHARED_CALIBRATION_GAIN.len() }>(
                            registers,
                            record,
                            bank,
                            &SHARED_CALIBRATION_GAIN,
                            &mut tables.shared_index_dc,
                            &mut tables.wifi_fine_dc,
                        )
                    })
                }
                PhyRxGainDcBank::Wifi => search.bank::<D, R, { WIFI_CALIBRATION_GAIN.len() }>(
                    registers,
                    record,
                    bank,
                    &WIFI_CALIBRATION_GAIN,
                    &mut tables.wifi_index_dc,
                    &mut tables.wifi_fine_dc,
                ),
            }
        })?;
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
                set_rx_gain_transaction(encoded, 0),
                set_rx_gain_transaction(encoded, 1),
                set_rx_gain_transaction(encoded, 2),
            ]
            .into_iter();
            for command in &mut commands {
                force(self.counter, registers, command, record, SITE)?;
            }
            if bank == PhyRxGainDcBank::Shared {
                force(
                    self.counter,
                    registers,
                    shared_mixer_dgain_transaction(index),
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
                rx_saturation: self.dc.rx_saturation,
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
                rx_saturation: self.dc.rx_saturation,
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
        within(ControlCleared::new(registers), |cleared| {
            let registers = cleared.registers();
            let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, BB_SECOND);
            let population = (value & 0x3f).count_ones() as u8;
            let threshold = calibration_threshold(request, population);
            let path = calibration_path(request.stage);
            let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
            let forced = ForcedCodes::new(counter, registers, &mut *record, path, request.initial);
            within(forced, |forced| {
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
                            control: request.control,
                            mode: u8::from(baseband),
                            rx_saturation: request.rx_saturation,
                            previous: if baseband && !high {
                                policy.low
                            } else {
                                policy.measurement
                            },
                        };
                        #[cfg(feature = "radio-health")]
                        let context = crate::tracking::observation::health::Context {
                            gain: request.gain_index,
                            // The search's measurement: two a round, the high one
                            // second.
                            measurement: policy
                                .iteration
                                .wrapping_mul(2)
                                .wrapping_add(u8::from(high)),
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
                                    crate::tracking::observation::health::DcIq::observed(
                                        context, estimate,
                                    ),
                                ));
                                #[cfg(not(feature = "radio-health"))]
                                let _: (
                                    &PhyDcIqEstimateOutcome,
                                    &mut Phases<O>,
                                ) = (estimate, phases);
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
                // The found codes are what the take-down forces.
                forced.leave(outcome.configuration);
                Ok(outcome)
            })
        })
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
    let level = Debug::<D, K, R> {
        counter,
        registers,
        delay: PhantomData,
    };
    within(level, |level| {
        let registers = level.registers();
        for index in 0..RX_ON_COUNT {
            crate::analog::pbus::force(counter, registers, rx_on(index), record, SITE)?;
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
            crate::analog::pbus::force(counter, registers, rx_on(index), record, SITE)?;
        }
        Ok(())
    })
}

/// PBUS in its debug mode, a level run by [`within`]: the debug mode its
/// set-up, the work mode with its two settles its take-down; neither can
/// fail.
struct Debug<'a, D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    delay: PhantomData<fn() -> D>,
}

impl<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    Debug<'_, D, K, R>
{
    fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level
    for Debug<'_, D, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), PhyFault> {
        oer_chips_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        None
    }
}

/// One bank's calibration set-up as a level run by [`within`]: the DC
/// calibration's registers (the first write, which cannot fail), the
/// table frequency, PBUS's debug mode, the receive paths forced on and
/// both clocks on. Its take-down is `phy_rxdc_cal_clear`'s: both clocks
/// off, three paths forced off, the work mode, the registers back, of
/// known values all.
pub(crate) struct CalibrationBank<
    'a,
    D: PhyShortDelay,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    delay: PhantomData<fn() -> D>,
}

impl<'a, D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    CalibrationBank<'a, D, K, R>
{
    pub(crate) fn new(counter: &'a K, registers: &'a mut R, record: &'a mut PhyRecord) -> Self {
        Self {
            counter,
            registers,
            record,
            delay: PhantomData,
        }
    }

    pub(crate) fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level
    for CalibrationBank<'_, D, K, R>
{
    /// The registers' write, then the rest of the set-up: a fault in it
    /// ends the set-up there, and the whole take-down follows.
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
        crate::hardware::configure_phy_rx_gain_dc_registers(
            self.registers,
            PhyRxGainDcCalibration::Enabled,
        );
        crate::analog::rfpll::set_table_frequency::<D, K>(
            self.counter,
            self.registers,
            CALIBRATION_FREQUENCY,
            self.record,
            WaitSite::RxGainFrequency,
        )?;
        oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(self.registers));
        for index in 0..RX_ON_COUNT {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                rx_on(index),
                self.record,
                SITE,
            )?;
        }
        pbus::configure_rx_clock(self.registers, PhyClockPair::Enabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Enabled);
        Ok(())
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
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
}

/// The shared RX gain calibration's enable held off for the shared
/// bank's searches, a level run by [`within`]: its set-up writes it off,
/// its take-down writes it on, even after a set-up whose write was issued
/// and whose completion ran out.
pub(crate) struct SharedCalibrationOff<
    'a,
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>
    SharedCalibrationOff<'a, K, R>
{
    pub(crate) fn new(counter: &'a K, registers: &'a mut R, record: &'a mut PhyRecord) -> Self {
        Self {
            counter,
            registers,
            record,
        }
    }

    pub(crate) fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level
    for SharedCalibrationOff<'_, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), PhyFault> {
        i2c::write_field(
            self.counter,
            self.registers,
            SHARED_CALIBRATION_OFF,
            self.record,
            WaitSite::RxGainField,
        )
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        i2c::write_field(
            self.counter,
            self.registers,
            SHARED_CALIBRATION_ON,
            self.record,
            WaitSite::RxGainField,
        )
        .err()
    }
}

/// A search's DCO codes forced at its stage's path, a level run by
/// [`within`] with no set-up of its own (the first round's force tests are
/// its body's). Its take-down forces the codes it [`leave`](Self::leave)s:
/// the search's initial ones from its making, the ones it found once the
/// body has them.
pub(crate) struct ForcedCodes<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    path: PbusPath,
    /// The codes the take-down forces.
    leave: [u16; 2],
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> ForcedCodes<'a, K, R> {
    /// The level, its take-down to force `initial` until the body says
    /// otherwise.
    pub(crate) fn new(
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
            leave: initial,
        }
    }

    pub(crate) fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }

    /// The codes the take-down forces from now on: the ones the search
    /// found.
    pub(crate) fn leave(&mut self, codes: [u16; 2]) {
        self.leave = codes;
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level for ForcedCodes<'_, K, R> {
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), PhyFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        let mut first = None;
        for (selector, code) in [
            (Selector::DcoA, self.leave[0]),
            (Selector::DcoB, self.leave[1]),
        ] {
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
}
