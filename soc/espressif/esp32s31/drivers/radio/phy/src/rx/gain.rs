//! The RX gain's calibration and publication, whole ([`rx_gain`]), its
//! inputs and its outcome. The gain encodings are generated at compile
//! time; the measured DC tables live in the caller's place.

use oer_portable_values_bounded::Index;

use crate::{
    analog::{
        i2c::{self, FieldValue},
        pbus::{ForceTest, PbusPath, PbusPoint, Selector},
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::baseband::{
        PhyGeneratedRxGainTable, PhyRxGainBank, PhyRxGainEntry, PhyRxGainMemoryParameters,
        phy_generated_rx_gain_memory_entry,
    },
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    rx::{
        dc_offset::{ControlCleared, PhyRxDcMinimumRequest, rx_dc_minimum},
        gain_calibration::{
            Convergence, Correction, DcLevel, FINE_CODES, FinePosition, PhyRxDcCalibrationOutcome,
            PhyRxDcCalibrationPolicyState, PhyRxDcCalibrationRequest, PhyRxDcCalibrationStage,
            PhyRxGainDcBank, PhyRxGainDcParameters, PhyRxGainDcQuality, PhyRxGainTables, RX_OFF,
            RX_ON, Round, SHARED_CALIBRATION_GAIN, WIFI_CALIBRATION_GAIN, calibration_path,
            calibration_threshold, fine_code, set_rx_gain, shared_mixer_dgain_transaction,
        },
    },
    scope::{Level, within},
    wait::WaitTally,
};
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_soc_espressif_esp32s31_hal::{
    system::owner::SharedPhyContext,
    types::{PhyClockPair, PhyRxGainDcCalibration},
};

/// Fixed gain encodings depend only on the hardware bank. They are generated
/// once at compile time; measured DC corrections remain in each PHY owner.
pub(crate) const fn generated_table(bank: PhyRxGainBank) -> &'static PhyGeneratedRxGainTable {
    static WIFI: PhyGeneratedRxGainTable = crate::calibration::baseband::WIFI_RX_GAIN_TABLE;
    static SHARED: PhyGeneratedRxGainTable = crate::calibration::baseband::SHARED_RX_GAIN_TABLE;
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

/// The generated gain tables' last indices, capped at the RX table's entry
/// count as the vendor's `phy_set_rx_gain_table` stores them
/// (`phy_param+0x121` for Wi-Fi, `+0x120` for the shared bank): constants
/// of the build, evaluated here at compile time.
pub(crate) const WIFI_TABLE_LAST_INDEX: u8 = capped(
    crate::calibration::baseband::WIFI_RX_GAIN_TABLE
        .last
        .to_u8(),
);
pub(crate) const SHARED_TABLE_LAST_INDEX: u8 = capped(
    crate::calibration::baseband::SHARED_RX_GAIN_TABLE
        .last
        .to_u8(),
);

const fn capped(last: u8) -> u8 {
    if last < crate::calibration::baseband::PHY_RX_TABLE_ENTRY_COUNT {
        last
    } else {
        crate::calibration::baseband::PHY_RX_TABLE_ENTRY_COUNT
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
const SEARCH_SETTLE: SettleLimit = match SettleLimit::new(
    oer_portable_time_values::Duration::from_micros(SEARCH_SETTLE_MICROS),
) {
    Some(limit) => limit,
    None => panic!("the search's settle lies within the longest a settle may wait"),
};

/// A search round's measurements: whether each is the high one, and the
/// level forced before it. A baseband round measures at its low level and
/// then its high one; a radio round once, with no level.
const BASEBAND_LEVELS: [(DcLevel, Option<u16>); 2] =
    [(DcLevel::Low, Some(0)), (DcLevel::High, Some(0x20))];
const RADIO_LEVELS: [(DcLevel, Option<u16>); 1] = [(DcLevel::Low, None)];

/// The DCO's code of the radio and baseband stages before a search.
const DCO_UNSET: u16 = 0x100;

/// The longest [`rx_gain`] spins: both banks' set-ups and take-downs, the
/// shared field's two writes, every gain's force tests and search, the five
/// fine searches, then both banks' publication.
#[cfg(test)]
pub(crate) const RX_GAIN_BOUND: oer_portable_time_values::Duration = {
    use crate::analog::pbus::FORCE_TEST_BOUND;
    let force = FORCE_TEST_BOUND.as_micros();
    let field = crate::analog::i2c::FIELD_WRITE_WAITS * crate::wait::poll::OBSERVATION_MICROS;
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
        + (RX_ON.len() + RX_OFF.len()) as u64 * force
        + 3;
    let publish = 2 * (2 * RX_ON.len() as u64 * force + 3);
    oer_portable_time_values::Duration::from_micros(
        2 * bank + force + 2 * field + gains + fine + publish,
    )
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
/// The caller publishes them after `Ok`.
///
/// Every level is run by its scope ([`within`]): the DC control's
/// clearing, each bank's set-up, the shared bank's field, each search's
/// control clearing and its forced codes, and each bank's publication.
/// Every way out takes them down, a set-up that failed in its middle
/// included.
///
/// # Errors
///
/// The first fault: a force test ([`PhyFault`]) or an estimate
/// ([`PhyFault`]) at [`WaitSite::RxGain`], the table frequency at
/// [`WaitSite::RxGainFrequency`], the shared field's write at
/// [`WaitSite::RxGainField`].
pub(crate) fn rx_gain<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    parameters: PhyRxGainInitParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    rx_gain_whole::<K, R>(counter, registers, parameters, tables, record)
}

fn rx_gain_whole<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    parameters: PhyRxGainInitParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    // The vendor reads the control word here to write it back; ours
    // leaves it as every calibration leaves it.
    counter.departed(crate::wait::Departure::RxDcoControlSavedByRxGainTable);
    let dc = within(ControlCleared::new(&mut *registers), |root| {
        calibrate::<K, R>(counter, root.registers(), parameters.dc, tables, record)
    })?;
    // The searches' convergence, kept in the record (tasks/661).
    record.rx_dc_calibrated(dc);
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        publish::<K, R>(counter, registers, parameters.memory, tables, bank, record)?;
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::agc::configure_rx_gain_limits(
        registers,
        generated_table(PhyRxGainBank::Wifi).last.to_u8(),
    );
    // REDUNDANT: the IQ correction's enable, the second of three in a
    // registration's baseband: the RX table's init's `phy_reg_init` wrote
    // it before, the register init's `phy_reg_init` writes it after
    // (`hardware::configure_phy_registers`); no write between clears it by
    // the program's calls. A build without it (tasks/717, s31-a, 2026-12-23,
    // one cold run between eight of the build with it; oer-notes
    // research/717-marks-session-2026-12-23.md) held the enable's bits after
    // the registration, after a tracking pass that recalibrated and after a
    // wake, and received as the others. Not known: other boards and
    // temperatures, and an effect of the write beyond its value; so it stays.
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband::enable_iq_correction(registers);
    Ok(())
}

/// Both banks' DC searches, the shared bank first: each in its bank's
/// level, the shared one inside its field's.
fn calibrate<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    dc: PhyRxGainDcParameters,
    tables: &mut PhyRxGainTables,
    record: &mut PhyRecord,
) -> Result<PhyRxGainDcQuality, PhyFault> {
    use crate::analog::pbus::{BB_FIRST, force};
    let mut search = Search {
        counter,
        dc,
        quality: PhyRxGainDcQuality::EMPTY,
    };
    for bank in [PhyRxGainDcBank::Shared, PhyRxGainDcBank::Wifi] {
        let level = CalibrationBank::<K, R>::new(counter, &mut *registers, &mut *record);
        within(level, |level| {
            let (registers, record) = level.parts();
            match bank {
                PhyRxGainDcBank::Shared => {
                    let value = oer_soc_espressif_esp32s31_hal::radio::phy::pbus::read_result(
                        registers, BB_FIRST,
                    );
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
                        search.bank::<R, SharedGains, { SHARED_CALIBRATION_GAIN.len() }>(
                            registers,
                            record,
                            &SHARED_CALIBRATION_GAIN,
                            &mut tables.shared_index_dc,
                            &mut tables.wifi_fine_dc,
                        )
                    })
                }
                PhyRxGainDcBank::Wifi => search
                    .bank::<R, WifiGains, { WIFI_CALIBRATION_GAIN.len() }>(
                        registers,
                        record,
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
struct Search<'a, K: ?Sized> {
    counter: &'a K,
    dc: PhyRxGainDcParameters,
    /// Each search's convergence, as the searches end.
    quality: PhyRxGainDcQuality,
}

/// A bank of baseband gains: its name and where its searches' convergence
/// lies, by its gains' index.
trait GainBank<const N: usize> {
    const BANK: PhyRxGainDcBank;
    fn recorded(quality: &mut PhyRxGainDcQuality, gain: Index<N>, convergence: Convergence);
    /// The force `gain` adds after its gain's three, if any.
    fn mixer(gain: Index<N>) -> Option<ForceTest>;
    /// How far `gain`'s baseband rounds move each code.
    fn correction(gain: Index<N>) -> Correction;
}

/// The shared radio's eleven gains.
struct SharedGains;

impl GainBank<{ SHARED_CALIBRATION_GAIN.len() }> for SharedGains {
    const BANK: PhyRxGainDcBank = PhyRxGainDcBank::Shared;
    fn recorded(quality: &mut PhyRxGainDcQuality, gain: Index<11>, convergence: Convergence) {
        quality.record_shared(gain, convergence);
    }
    fn mixer(gain: Index<11>) -> Option<ForceTest> {
        Some(shared_mixer_dgain_transaction(gain))
    }
    fn correction(_: Index<11>) -> Correction {
        Correction::Whole
    }
}

/// Wi-Fi's eight gains.
struct WifiGains;

impl GainBank<{ WIFI_CALIBRATION_GAIN.len() }> for WifiGains {
    const BANK: PhyRxGainDcBank = PhyRxGainDcBank::Wifi;
    fn recorded(quality: &mut PhyRxGainDcQuality, gain: Index<8>, convergence: Convergence) {
        quality.record_wifi_baseband(gain, convergence);
    }
    fn mixer(_: Index<8>) -> Option<ForceTest> {
        None
    }
    fn correction(gain: Index<8>) -> Correction {
        if gain.get() > 1 {
            Correction::Saturated
        } else {
            Correction::Whole
        }
    }
}

impl<K: SettleCounter + WaitTally + ?Sized> Search<'_, K> {
    /// One bank's gains in order, each set up and searched; after the
    /// Wi-Fi bank's first gain, the five fine searches.
    fn bank<R: SharedPhyContext, B: GainBank<N>, const N: usize>(
        &mut self,
        registers: &mut R,
        record: &mut PhyRecord,
        gains: &[u16; N],
        index_dc: &mut [[u16; 2]; N],
        fine_dc: &mut [[u16; 2]; FINE_CODES],
    ) -> Result<(), PhyFault> {
        use crate::analog::pbus::force;
        let bank = B::BANK;
        let mut position = Some(Index::<N>::FIRST);
        while let Some(gain) = position {
            let first = gain == Index::<N>::FIRST;
            let baseband = if bank == PhyRxGainDcBank::Wifi && !first {
                FinePosition::FIRST.read(fine_dc)
            } else {
                [DCO_UNSET; 2]
            };
            let encoded = u32::from(gain.read(gains)) << 12;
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
            ]
            .into_iter()
            .chain(set_rx_gain(encoded))
            .chain(B::mixer(gain));
            for command in &mut commands {
                force(self.counter, registers, command, record, SITE)?;
            }
            let request = PhyRxDcCalibrationRequest {
                bank,
                stage: PhyRxDcCalibrationStage::Baseband,
                control: SEARCH_CONTROL,
                initial: if first {
                    [DCO_UNSET; 2]
                } else {
                    Index::<N>::FIRST.read(index_dc)
                },
                correction: B::correction(gain),
                rx_saturation: self.dc.rx_saturation,
            };
            let outcome = self.search::<R>(registers, record, request)?;
            *gain.slot(index_dc) = outcome.configuration;
            B::recorded(&mut self.quality, gain, outcome.converged);
            if bank == PhyRxGainDcBank::Wifi && first {
                self.fine::<R>(registers, record, fine_dc)?;
            }
            position = gain.next();
        }
        Ok(())
    }

    /// `phy_rxdc_fine_cal`: a radio search at each fine code, each from
    /// the last one's codes.
    fn fine<R: SharedPhyContext>(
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
                bank: PhyRxGainDcBank::Wifi,
                stage: PhyRxDcCalibrationStage::Radio,
                control: SEARCH_CONTROL,
                initial: current,
                correction: Correction::Whole,
                rx_saturation: self.dc.rx_saturation,
            };
            let outcome = self.search::<R>(registers, record, request)?;
            self.quality.record_wifi_fine(fine, outcome.converged);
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
    fn search<R: SharedPhyContext>(
        &mut self,
        registers: &mut R,
        record: &mut PhyRecord,
        request: PhyRxDcCalibrationRequest,
    ) -> Result<PhyRxDcCalibrationOutcome, PhyFault> {
        use crate::analog::pbus::{BB_SECOND, force};
        let counter = self.counter;
        // The vendor reads the control word here to write it back; ours
        // leaves it as every calibration leaves it.
        counter.departed(crate::wait::Departure::RxDcoControlSavedByDcoStep);
        within(ControlCleared::new(registers), |cleared| {
            let registers = cleared.registers();
            let value =
                oer_soc_espressif_esp32s31_hal::radio::phy::pbus::read_result(registers, BB_SECOND);
            let population = oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(
                (value & 0x3f).count_ones(),
            )
            .get();
            let threshold = calibration_threshold(request, population);
            let path = calibration_path(request.stage);
            let mut policy = PhyRxDcCalibrationPolicyState::new(request.initial);
            let forced = ForcedCodes::new(counter, registers, &mut *record, path, request.initial);
            within(forced, |forced| {
                let (registers, record) = forced.parts();
                let baseband = request.stage == PhyRxDcCalibrationStage::Baseband;
                let levels: &[(DcLevel, Option<u16>)] = if baseband {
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
                    // A round's last measurement decides it.
                    let mut round = Round::Again;
                    for &(which, level) in levels {
                        if let Some(level) = level {
                            force(
                                counter,
                                registers,
                                ForceTest::new(BB_SECOND, level),
                                record,
                                SITE,
                            )?;
                        }
                        crate::wait::short_settle(counter, SEARCH_SETTLE);
                        let minimum = PhyRxDcMinimumRequest {
                            control: request.control,
                            mode: if baseband {
                                crate::calibration::estimator::PhyDcIqEstimateMode::Baseband
                            } else {
                                crate::calibration::estimator::PhyDcIqEstimateMode::Radio
                            },
                            rx_saturation: request.rx_saturation,
                            previous: if baseband && which == DcLevel::Low {
                                policy.low
                            } else {
                                policy.measurement
                            },
                        };
                        let found = rx_dc_minimum::<K>(counter, registers, minimum, record, SITE)?;
                        round = policy.accept(
                            request,
                            population,
                            threshold,
                            which,
                            found.estimate,
                            found.readiness_activity_edges,
                        );
                    }
                    if let Round::Complete(outcome) = round {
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
fn publish<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    memory: PhyRxGainMemoryParameters,
    tables: &PhyRxGainTables,
    bank: PhyRxGainBank,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{memory as gain_memory, pbus};
    let level = Debug::<K, R> { counter, registers };
    within(level, |level| {
        let registers = level.registers();
        for command in RX_ON {
            crate::analog::pbus::force(counter, registers, command, record, SITE)?;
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
                Some(next) if entry != table.last => entry = next,
                _ => break,
            }
        }
        pbus::configure_rx_clock(registers, PhyClockPair::Disabled);
        pbus::configure_tx_clock(registers, PhyClockPair::Disabled);
        for command in RX_ON {
            crate::analog::pbus::force(counter, registers, command, record, SITE)?;
        }
        Ok(())
    })
}

/// PBUS in its debug mode, a level run by [`within`]: the debug mode its
/// set-up, the work mode with its two settles its take-down; neither can
/// fail.
struct Debug<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Debug<'_, K, R> {
    fn registers(&mut self) -> &mut R {
        self.registers
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level for Debug<'_, K, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        Ok(())
    }
}

/// One bank's calibration set-up as a level run by [`within`]: the DC
/// calibration's registers (the first write, which cannot fail), the
/// table frequency, PBUS's debug mode, the receive paths forced on and
/// both clocks on. Its take-down is `phy_rxdc_cal_clear`'s: both clocks
/// off, three paths forced off, the work mode, the registers back, of
/// known values all.
pub(crate) struct CalibrationBank<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> CalibrationBank<'a, K, R> {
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
    for CalibrationBank<'_, K, R>
{
    /// The registers' write, then the rest of the set-up: a fault in it
    /// ends the set-up there, and the whole take-down follows.
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
        crate::hardware::configure_phy_rx_gain_dc_registers(
            self.registers,
            PhyRxGainDcCalibration::Enabled,
        );
        crate::analog::rfpll::set_table_frequency::<K>(
            self.counter,
            self.registers,
            CALIBRATION_FREQUENCY,
            self.record,
            WaitSite::RxGainFrequency,
        )?;
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(
            self.registers,
        ));
        for command in RX_ON {
            crate::analog::pbus::force(self.counter, self.registers, command, self.record, SITE)?;
        }
        pbus::configure_rx_clock(self.registers, PhyClockPair::Enabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Enabled);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
        pbus::configure_rx_clock(self.registers, PhyClockPair::Disabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Disabled);
        let mut first = Ok(());
        for command in RX_OFF {
            if let Err(fault) =
                crate::analog::pbus::force(self.counter, self.registers, command, self.record, SITE)
            {
                first = first.and(Err(fault));
            }
        }
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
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
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        i2c::write_field(
            self.counter,
            self.registers,
            SHARED_CALIBRATION_OFF,
            self.record,
            WaitSite::RxGainField,
        )
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        i2c::write_field(
            self.counter,
            self.registers,
            SHARED_CALIBRATION_ON,
            self.record,
            WaitSite::RxGainField,
        )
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
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        let mut first = Ok(());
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
                first = first.and(Err(fault));
            }
        }
        first
    }
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < SEARCH_SETTLE_MICROS {
    panic!("the spun limit holds the search's settle");
};

#[cfg(test)]
mod tests {
    use super::{Correction, GainBank, Index, SharedGains, WifiGains};

    /// The Wi-Fi bank's baseband search above its second gain is saturated,
    /// at its first two whole; the shared bank's always whole, and only it
    /// forces the mixer.
    #[test]
    fn each_bank_s_gains_name_their_correction_and_mixer() {
        use Correction::{Saturated, Whole};
        let expected = [
            Whole, Whole, Saturated, Saturated, Saturated, Saturated, Saturated, Saturated,
        ];
        for gain in Index::<8>::every() {
            assert_eq!(
                WifiGains::correction(gain),
                gain.read(&expected),
                "{gain:?}"
            );
            assert_eq!(WifiGains::mixer(gain), None);
        }
        for gain in Index::<11>::every() {
            assert_eq!(SharedGains::correction(gain), Correction::Whole);
            assert!(SharedGains::mixer(gain).is_some());
        }
    }
}
