//! The RX gain's calibration and publication, whole ([`rx_gain`]), its
//! inputs and its outcome. The gain encodings are generated at compile
//! time; the measured DC tables live in the caller's place.

use crate::rx::gain_calibration::{FineCode, FineStep};
use oer_portable_values_bounded::Index;

use crate::{
    analog::{
        i2c::{self, FieldValue},
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::baseband::{
        PhyGeneratedRxGainTable, PhyRxGainBank, PhyRxGainEntry, PhyRxGainMemoryParameters,
        phy_generated_rx_gain_memory_entry,
    },
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    rx::{
        dc_offset::{ControlCleared, PhyRxDcMinimumRequest, ReceiveDcPair, rx_dc_minimum},
        gain_calibration::{
            Convergence, Correction, DcLevel, FINE_CODES, FinePosition, PhyRxDcCalibrationOutcome,
            PhyRxDcCalibrationPolicyState, PhyRxDcCalibrationRequest, PhyRxDcCalibrationStage,
            PhyRxGainDcBank, PhyRxGainDcParameters, PhyRxGainDcQuality, PhyRxGainTables,
            ReceiveGainWord, Round, SHARED_CALIBRATION_GAIN, WIFI_CALIBRATION_GAIN,
            calibration_path, calibration_threshold, fine_force, set_rx_gain,
            shared_mixer_dgain_transaction,
        },
    },
    scope::{Level, within},
    wait::WaitTally,
};
use oer_ip_espressif_fe_block::pbus::PhyClockPair;
use oer_ip_espressif_fe_block::registers::rx_gain_dc_control::Bits5_6Opaque as PhyRxGainDcCalibration;
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext;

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
pub(crate) const WIFI_TABLE_LIMIT: crate::calibration::baseband::TableLimit =
    crate::calibration::baseband::TableLimit::clamped(
        crate::calibration::baseband::WIFI_RX_GAIN_TABLE.last.get(),
    );
pub(crate) const SHARED_TABLE_LIMIT: crate::calibration::baseband::TableLimit =
    crate::calibration::baseband::TableLimit::clamped(
        crate::calibration::baseband::SHARED_RX_GAIN_TABLE
            .last
            .get(),
    );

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

/// The estimate's window of every search of the calibration.
/// SOURCE: `phy_pbus_rx_dco_cal_1step_new`'s callers in `phy_rx_cal.o`.
const SEARCH_WINDOW: crate::calibration::estimator::Window =
    crate::calibration::estimator::Window::constant::<0x800>();

/// The settle before each search's estimate.
pub(crate) const SEARCH_SETTLE: SettleLimit = SettleLimit::constant::<10>();

/// A search round's measurements: whether each is the high one, and the
/// level forced before it. A baseband round measures at its low level and
/// then its high one; a radio round once, with no level.
const BASEBAND_LEVELS: [(DcLevel, Option<u16>); 2] =
    [(DcLevel::Low, Some(0)), (DcLevel::High, Some(0x20))];
const RADIO_LEVELS: [(DcLevel, Option<u16>); 1] = [(DcLevel::Low, None)];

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
    let dc = within(ControlCleared::new(&mut *registers), |root| {
        calibrate::<K, R>(counter, root.registers(), parameters.dc, tables, record)
    })?;
    // The searches' convergence, kept in the record.
    record.rx_dc_calibrated(dc);
    for bank in [PhyRxGainBank::Wifi, PhyRxGainBank::Shared] {
        publish::<K, R>(counter, registers, parameters.memory, tables, bank, record)?;
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
        .configure_rx_gain_limits(generated_table(PhyRxGainBank::Wifi).last.widen());
    // REDUNDANT: the IQ correction's enable, the second of three in a
    // registration's baseband: the RX table's init's `phy_reg_init` wrote it
    // before, the register init's `phy_reg_init` writes it after
    // (`hardware::configure_phy_registers`); no write between clears it by
    // the program's calls. A build without it (HW_S31_PHY_MARKS_20261223)
    // held the enable's bits after the registration, after a tracking pass
    // that recalibrated and after a wake, and received as the others. Not
    // known: other boards and temperatures, and an effect of the write beyond
    // its value; so it stays.
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .enable_iq_correction_modes();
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
                    let value = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
                        .read_result(BB_FIRST);
                    force(
                        counter,
                        registers,
                        ForceTest::new(BB_FIRST, value.with_bit_1()),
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
        gains: &[ReceiveGainWord; N],
        index_dc: &mut [ReceiveDcPair; N],
        fine_dc: &mut [ReceiveDcPair; FINE_CODES],
    ) -> Result<(), PhyFault> {
        use crate::analog::pbus::force;
        let bank = B::BANK;
        let mut position = Some(Index::<N>::FIRST);
        while let Some(gain) = position {
            let first = gain == Index::<N>::FIRST;
            let baseband = if bank == PhyRxGainDcBank::Wifi && !first {
                FinePosition::FIRST.read(fine_dc)
            } else {
                ReceiveDcPair::MIDDLE
            };
            let unset = ReceiveDcPair::MIDDLE.i.get();
            let encoded = gain.read(gains).encoded(FineCode::NONE, FineStep::FIRST);
            let mut commands = [
                ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), unset),
                ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), unset),
                ForceTest::new(
                    PbusPoint::new(Selector::DcoA, PbusPath::Second),
                    baseband.i.get(),
                ),
                ForceTest::new(
                    PbusPoint::new(Selector::DcoB, PbusPath::Second),
                    baseband.q.get(),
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
                window: SEARCH_WINDOW,
                initial: if first {
                    ReceiveDcPair::MIDDLE
                } else {
                    Index::<N>::FIRST.read(index_dc)
                },
                correction: B::correction(gain),
                rx_saturation: self.dc.rx_saturation,
            };
            let outcome = self.search::<R>(registers, record, request)?;
            *gain.slot(index_dc) = outcome.dc;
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
        fine_dc: &mut [ReceiveDcPair; FINE_CODES],
    ) -> Result<(), PhyFault> {
        let mut current = ReceiveDcPair::MIDDLE;
        let mut position = Some(FinePosition::FIRST);
        while let Some(fine) = position {
            crate::analog::pbus::force(self.counter, registers, fine_force(fine), record, SITE)?;
            let request = PhyRxDcCalibrationRequest {
                bank: PhyRxGainDcBank::Wifi,
                stage: PhyRxDcCalibrationStage::Radio,
                window: SEARCH_WINDOW,
                initial: current,
                correction: Correction::Whole,
                rx_saturation: self.dc.rx_saturation,
            };
            let outcome = self.search::<R>(registers, record, request)?;
            self.quality.record_wifi_fine(fine, outcome.converged);
            current = outcome.dc;
            *fine.slot(fine_dc) = outcome.dc;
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
        within(ControlCleared::new(registers), |cleared| {
            let registers = cleared.registers();
            let value =
                oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers).read_result(BB_SECOND);
            let population = crate::rx::dc_offset::ControlPopulation::of(value);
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
                        (Selector::DcoA, policy.current.i.get()),
                        (Selector::DcoB, policy.current.q.get()),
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
                            window: request.window,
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
                forced.leave(outcome.dc);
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
    let level = Debug::<K, R> { counter, registers };
    within(level, |level| {
        let registers = level.registers();
        for command in crate::analog::pbus::RX_ON {
            crate::analog::pbus::force(counter, registers, command, record, SITE)?;
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
            .set_rx_clock_pair(PhyClockPair::Enabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
            .set_tx_clock_pair(PhyClockPair::Enabled);
        let table = generated_table(bank);
        let mut entry = PhyRxGainEntry::FIRST;
        loop {
            oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(registers).write_gain_entry(
                phy_generated_rx_gain_memory_entry(tables, memory, bank, table, entry),
            );
            match entry.next() {
                Some(next) if entry != table.last => entry = next,
                _ => break,
            }
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
            .set_rx_clock_pair(PhyClockPair::Disabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers)
            .set_tx_clock_pair(PhyClockPair::Disabled);
        for command in crate::analog::pbus::RX_ON {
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
        crate::analog::pbus::debug_mode(self.registers);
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
        crate::analog::pbus::debug_mode(self.registers);
        for command in crate::analog::pbus::RX_ON {
            crate::analog::pbus::force(self.counter, self.registers, command, self.record, SITE)?;
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_rx_clock_pair(PhyClockPair::Enabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_tx_clock_pair(PhyClockPair::Enabled);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_rx_clock_pair(PhyClockPair::Disabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_tx_clock_pair(PhyClockPair::Disabled);
        let mut first = Ok(());
        for command in crate::analog::pbus::RX_OFF {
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
    leave: ReceiveDcPair,
}

impl<'a, K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> ForcedCodes<'a, K, R> {
    /// The level, its take-down to force `initial` until the body says
    /// otherwise.
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut PhyRecord,
        path: PbusPath,
        initial: ReceiveDcPair,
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
    pub(crate) fn leave(&mut self, codes: ReceiveDcPair) {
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
            (Selector::DcoA, self.leave.i.get()),
            (Selector::DcoB, self.leave.q.get()),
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

/// MEASURE (762/3, not for a merge): the book of the readings, a pass a row.
pub mod trial {
    use core::sync::atomic::AtomicU32;
    pub const ESTIMATES: usize = 24;
    /// The noise floor's code and the frequency; the cycles of the levels up, of the forces at 7 and at 9, of the levels
    /// down, of the gain's calibration behind; the estimates at 7, then at 9: activity, power and cycles of each.
    pub const ROW: usize = 6 + 2 * ESTIMATES;
    pub const ROWS: usize = 48;
    /// 0: no reading. Else the frequency of it in MHz.
    pub static MHZ: AtomicU32 = AtomicU32::new(0);
    pub static ROWS_WRITTEN: AtomicU32 = AtomicU32::new(0);
    pub static BOOK: [[AtomicU32; ROW]; ROWS] =
        [const { [const { AtomicU32::new(0) }; ROW] }; ROWS];
}

/// MEASURE: the reading of the surroundings, its levels as the search has them.
pub(crate) fn trial_surroundings<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    tables: &PhyRxGainTables,
    record: &mut PhyRecord,
) -> Result<(), PhyFault> {
    use crate::analog::pbus::{BB_FIRST, force};
    use core::sync::atomic::Ordering::SeqCst;
    let mhz = trial::MHZ.load(SeqCst);
    let Some(row) = trial::BOOK.get(trial::ROWS_WRITTEN.load(SeqCst) as usize) else {
        return Ok(());
    };
    let Some(frequency) = u16::try_from(mhz).ok().and_then(TableFrequency::new) else {
        return Ok(());
    };
    let keep = |at: usize, word: u32| {
        if let Some(place) = row.get(at) {
            place.store(word, SeqCst);
        }
    };
    keep(
        0,
        oer_soc_espressif_esp32s31_hal::radio::phy::trial_noise_floor() << 16 | mhz,
    );
    let began = counter.sample();
    let mut down = began;
    within(ControlCleared::new(&mut *registers), |root| {
        let level = CalibrationBank::<K, R>::new(counter, root.registers(), &mut *record);
        within(level, |level| {
            let (registers, record) = level.parts();
            crate::analog::rfpll::set_table_frequency::<K>(
                counter,
                registers,
                frequency,
                record,
                WaitSite::RxGainFrequency,
            )?;
            let value =
                oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers).read_result(BB_FIRST);
            force(
                counter,
                registers,
                ForceTest::new(BB_FIRST, value.with_bit_1()),
                record,
                SITE,
            )?;
            let field = SharedCalibrationOff::new(counter, registers, record);
            within(field, |field| {
                let (registers, record) = field.parts();
                keep(1, counter.sample().since(began).count());
                for (half, gain) in [Index::<11>::constant::<7>(), Index::<11>::constant::<9>()]
                    .into_iter()
                    .enumerate()
                {
                    let from = counter.sample();
                    let unset = ReceiveDcPair::MIDDLE.i.get();
                    let codes = gain.read(&tables.shared_index_dc);
                    let encoded = gain
                        .read(&SHARED_CALIBRATION_GAIN)
                        .encoded(FineCode::NONE, FineStep::FIRST);
                    let path = calibration_path(PhyRxDcCalibrationStage::Baseband);
                    for command in [
                        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), unset),
                        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), unset),
                        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), unset),
                        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), unset),
                    ]
                    .into_iter()
                    .chain(set_rx_gain(encoded))
                    .chain(SharedGains::mixer(gain))
                    .chain([
                        ForceTest::new(PbusPoint::new(Selector::DcoA, path), codes.i.get()),
                        ForceTest::new(PbusPoint::new(Selector::DcoB, path), codes.q.get()),
                    ]) {
                        force(counter, registers, command, record, SITE)?;
                    }
                    crate::wait::short_settle(counter, SEARCH_SETTLE);
                    keep(2 + half, counter.sample().since(from).count());
                    for at in 0..trial::ESTIMATES {
                        let from = counter.sample();
                        let outcome = crate::calibration::estimator::dc_iq::<K>(
                            counter,
                            registers,
                            crate::calibration::estimator::PhyDcIqEstimateRequest {
                                window: SEARCH_WINDOW,
                                mode: crate::calibration::estimator::PhyDcIqEstimateMode::Baseband,
                            },
                            record,
                            SITE,
                        )?;
                        let cycles = counter.sample().since(from).count();
                        let [power, _] = outcome.estimate.power.trial().to_le_bytes();
                        keep(
                            6 + half * trial::ESTIMATES + at,
                            u32::from(outcome.readiness_activity_edges.min(255)) << 24
                                | u32::from(power) << 16
                                | cycles.min(0xffff),
                        );
                    }
                }
                down = counter.sample();
                Ok::<(), PhyFault>(())
            })
        })
    })?;
    keep(4, counter.sample().since(down).count());
    Ok(())
}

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
