//! Rust-owned ESP32-S31 TX-DC calibration.
//!
//! The mandatory Wi-Fi root is `libphy.a[phy_tx_cal.o]::phy_txdc_cal_init`,
//! size 272 bytes. Its current `phy_bb_init` call is fixed to
//! `(&phy_param[0xa8], 15, 0, 0)`. The only algorithmic child outside the
//! archive is rev0 ROM `phy_txdc_cal` at `0x2f82_abbe`, size 476 bytes.
//!
//! Rust owns all five four-halfword results. PBus transactions, two
//! microsecond timer edges, comparator reads and restoration are explicit
//! actions. No completion interrupt for the PAC measurement-ready bit is
//! evidenced, so the readiness poll is retained as one owned sample per
//! issued binding under an outer finite async deadline.

use crate::analog::pbus::{RX_ON, TransmitPath, tx_on};
use oer_ip_espressif_fe_block::pbus::ForceTest;
use oer_ip_espressif_fe_block::pbus::PhyClockPair;
use oer_ip_espressif_fe_block::pbus_memory::DcCode;
use oer_ip_espressif_fe_block::transmit_dc_offset::{OffsetReads, TxDcComparators};
use oer_ip_espressif_fe_block::{
    pbus::PbusPoint,
    registers::pbus_command::{Path as PbusPath, Selector},
};

pub const PHY_TX_DC_GAIN_COUNT: u8 = 5;
pub const PHY_TX_DC_ITERATION_COUNT: u8 = 12;
const TONE_SELECTOR: crate::hardware::ToneSelector = crate::hardware::ToneSelector::TxDc;
const TONE_ATTENUATION: crate::tx::calibration::ToneAttenuation =
    crate::tx::calibration::ToneAttenuation::MOST;
const TX_GAINS: [u16; PHY_TX_DC_GAIN_COUNT as usize] = [0, 128, 256, 32, 160];

type GainPosition = oer_portable_values_bounded::Index<{ PHY_TX_DC_GAIN_COUNT as usize }>;

/// A code of a transmit DC point, nine bits wide.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TransmitDcCode(oer_portable_values_bounded::bits::U16<9>);

impl TransmitDcCode {
    const ZERO: Self = Self(oer_portable_values_bounded::bits::U16::constant::<0>());
    /// The middle of the field, where a search begins.
    const MIDDLE: Self = Self(oer_portable_values_bounded::bits::U16::constant::<0x100>());

    /// `code`, or the greatest where it lies above the field.
    pub(crate) const fn clamped(code: u16) -> Self {
        match oer_portable_values_bounded::bits::U16::new(code) {
            Ok(code) => Self(code),
            Err(_) => Self(oer_portable_values_bounded::bits::U16::constant::<0x1ff>()),
        }
    }

    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The code `code`, which a test writes within the field.
    #[cfg(test)]
    pub(crate) const fn of(code: u16) -> Self {
        match oer_portable_values_bounded::bits::U16::new(code) {
            Ok(code) => Self(code),
            Err(_) => panic!("a test writes nine bits"),
        }
    }

    /// The code `step` away, held to the field.
    pub(crate) const fn moved(self, step: CodeDistance, direction: DcoMove) -> Self {
        Self::clamped(match direction {
            DcoMove::Down => self.get().saturating_sub(step.0),
            DcoMove::Up => self.get().saturating_add(step.0),
        })
    }
}

/// How far one transmit DC code lies from another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CodeDistance(u16);

impl CodeDistance {
    pub(crate) const fn new(codes: u16) -> Self {
        Self(codes)
    }

    pub(crate) const fn get(self) -> u16 {
        self.0
    }

    /// The next step of the comparators' search.
    ///
    /// SOURCE: libphy `phy_txdc_cal_new`: half a step and one, and one behind two.
    const fn next(self) -> Self {
        Self(if self.0 == 2 {
            1
        } else {
            // The ROM's byte arithmetic: half a step plus one cannot wrap.
            (self.0 >> 1).wrapping_add(1)
        })
    }
}

/// The codes of the four transmit DC points: the PBUS's two DCO selectors, each on its two paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransmitDcPoints {
    pub(crate) a_first: TransmitDcCode,
    pub(crate) b_first: TransmitDcCode,
    pub(crate) a_second: TransmitDcCode,
    pub(crate) b_second: TransmitDcCode,
}

impl TransmitDcPoints {
    /// Before a calibration: every code zero, as the vendor's initial data.
    pub const UNMEASURED: Self = Self::all(TransmitDcCode::ZERO);
    /// Every point in the middle of its field.
    pub const MIDDLE: Self = Self::all(TransmitDcCode::MIDDLE);

    const fn all(code: TransmitDcCode) -> Self {
        Self {
            a_first: code,
            b_first: code,
            a_second: code,
            b_second: code,
        }
    }

    /// The points of `codes`, in the order of [`Self::codes`].
    #[cfg(test)]
    pub(crate) const fn of([a_first, b_first, a_second, b_second]: [u16; 4]) -> Self {
        Self {
            a_first: TransmitDcCode::of(a_first),
            b_first: TransmitDcCode::of(b_first),
            a_second: TransmitDcCode::of(a_second),
            b_second: TransmitDcCode::of(b_second),
        }
    }

    /// The codes in the vendor's order: A's and B's on the first path, then on the second.
    pub const fn codes(self) -> [DcCode; 4] {
        [
            self.a_first.0,
            self.b_first.0,
            self.a_second.0,
            self.b_second.0,
        ]
    }

    /// The force tests that set the four points, in the same order: `phy_pbus_set_dco`.
    pub(crate) const fn forces(self) -> [ForceTest; 4] {
        [
            ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                self.a_first.get(),
            ),
            ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                self.b_first.get(),
            ),
            ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::Second),
                self.a_second.get(),
            ),
            ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::Second),
                self.b_second.get(),
            ),
        ]
    }
}

/// The TX DC offset's place: one row of four points a gain. Written whole
/// by [`tx_dc`]; its first three rows revised by the power detector's
/// search (`crate::tx::dc_power_detector`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TxDc {
    dco: [TransmitDcPoints; PHY_TX_DC_GAIN_COUNT as usize],
}

/// A row the power detector's search revises: the first three gains.
pub type PowerDetectorRow = oer_portable_values_bounded::Index<3>;

impl TxDc {
    /// The place before its calibration: every word zero, as the vendor's
    /// initial data.
    pub const UNMEASURED: Self = Self {
        dco: [TransmitDcPoints::UNMEASURED; PHY_TX_DC_GAIN_COUNT as usize],
    };

    /// A place holding `dco`, for the tests of its readers.
    #[cfg(test)]
    pub(crate) const fn from_rows(dco: [TransmitDcPoints; PHY_TX_DC_GAIN_COUNT as usize]) -> Self {
        Self { dco }
    }

    /// A place holding `rows` as its first three rows, for a reviser that
    /// keeps its rows apart (the tracking's search).
    pub(crate) const fn with_power_detector_rows(rows: [TransmitDcPoints; 3]) -> Self {
        let [first, second, third] = rows;
        Self {
            dco: [
                first,
                second,
                third,
                TransmitDcPoints::UNMEASURED,
                TransmitDcPoints::UNMEASURED,
            ],
        }
    }

    /// The power detector's three rows set, for the tests of their readers.
    #[cfg(test)]
    pub(crate) const fn set_power_detector_rows(&mut self, rows: [TransmitDcPoints; 3]) {
        let [first, second, third] = rows;
        let [_, _, _, fourth, fifth] = self.dco;
        self.dco = [first, second, third, fourth, fifth];
    }

    /// The first gain's row: the calibrations' environment.
    pub fn first_row(&self) -> TransmitDcPoints {
        GainPosition::FIRST.read(&self.dco)
    }

    /// The power detector's three rows.
    pub const fn power_detector_rows(&self) -> [TransmitDcPoints; 3] {
        let [first, second, third, _, _] = self.dco;
        [first, second, third]
    }

    /// Every row: a diagnostic report's copy.
    pub const fn rows(&self) -> [TransmitDcPoints; PHY_TX_DC_GAIN_COUNT as usize] {
        self.dco
    }

    /// One of the power detector's rows.
    pub(crate) fn power_detector_row(&self, row: PowerDetectorRow) -> TransmitDcPoints {
        row.widen::<{ PHY_TX_DC_GAIN_COUNT as usize }>()
            .read(&self.dco)
    }

    /// One of the power detector's rows, to revise.
    pub(crate) fn power_detector_row_mut(
        &mut self,
        row: PowerDetectorRow,
    ) -> &mut TransmitDcPoints {
        row.widen::<{ PHY_TX_DC_GAIN_COUNT as usize }>()
            .slot(&mut self.dco)
    }
}

/// The proof that [`tx_dc`] wrote its place: it holds the place
/// exclusively, since the power detector's search revises it next; a
/// reader borrows the place from it.
#[derive(Debug)]
pub struct TxDcWritten<'a> {
    place: &'a mut TxDc,
}

impl<'a> TxDcWritten<'a> {
    /// The written place, to read.
    pub const fn place(&self) -> &TxDc {
        self.place
    }

    /// Hand the place to the power detector's search, `revise`, and take
    /// its proof back, or its error.
    pub(crate) fn revise<E>(
        self,
        revise: impl FnOnce(&mut TxDc) -> Result<(), E>,
    ) -> Result<TxDcRevised<'a>, E> {
        revise(self.place)?;
        Ok(TxDcRevised { place: self.place })
    }
}

/// The proof that the power detector's search revised the place [`tx_dc`]
/// wrote; nothing revises it after.
#[derive(Debug)]
pub struct TxDcRevised<'a> {
    place: &'a TxDc,
}

impl TxDcRevised<'_> {
    /// The revised place, to read.
    pub const fn place(&self) -> &TxDc {
        self.place
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Search {
    gain_index: GainPosition,
    iteration: u8,
    i: TransmitDcCode,
    q: TransmitDcCode,
    step: CodeDistance,
    i_sum: u16,
    q_sum: u16,
}

impl Search {
    const fn new(gain_index: GainPosition) -> Self {
        Self {
            gain_index,
            iteration: 0,
            i: TransmitDcCode::MIDDLE,
            q: TransmitDcCode::MIDDLE,
            step: CodeDistance::new(124),
            i_sum: 0,
            q_sum: 0,
        }
    }

    fn apply_comparators(&mut self, comparators: TxDcComparators) {
        // Down when the comparator reads high, up when it reads low.
        let [i, q] = [comparators.i, comparators.q].map(|reads| match reads {
            OffsetReads::High => DcoMove::Down,
            OffsetReads::Low => DcoMove::Up,
        });
        self.i = self.i.moved(self.step, i);
        self.q = self.q.moved(self.step, q);
        self.step = self.step.next();
        if self.iteration > 7 {
            self.i_sum = self.i_sum.wrapping_add(self.i.get());
            self.q_sum = self.q_sum.wrapping_add(self.q.get());
        }
        // At most the search's iterations: no wrap.
        self.iteration = self.iteration.wrapping_add(1);
    }

    /// The rounded means of the last four codes, codes again.
    const fn average(self) -> [TransmitDcCode; 2] {
        [
            TransmitDcCode::clamped(self.i_sum.wrapping_add(2) >> 2),
            TransmitDcCode::clamped(self.q_sum.wrapping_add(2) >> 2),
        ]
    }
}

/// The PBus force selecting the Bluetooth transmit path.
const fn bluetooth_tx_path_transaction() -> ForceTest {
    ForceTest::new(
        PbusPoint::new(Selector::RftxA, PbusPath::Second),
        oer_ip_espressif_fe_block::pbus::transmit_path_value(
            crate::analog::pbus::BLUETOOTH_TX_PATH,
        )
        .get(),
    )
}

/// Which graph of `phy_txdc_cal` runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxDcMode {
    /// `phy_txdc_cal_init`'s: five gains.
    Wifi,
    /// `phy_bt_txdc_cal_new`'s: three gains, after the Bluetooth path's
    /// PBUS preparation.
    Bluetooth,
}

impl PhyTxDcMode {
    /// The baseband gains the mode searches, in order: Wi-Fi's five of
    /// `phy_get_tx_bb_gain`'s table, Bluetooth's three of
    /// `phy_bt_index_to_bb`.
    const fn gains(self) -> &'static [u16] {
        match self {
            Self::Wifi => each_has_a_row(&TX_GAINS),
            Self::Bluetooth => {
                each_has_a_row(&crate::calibration::bluetooth::BLUETOOTH_GAIN_BASEBAND)
            }
        }
    }
}

/// `gains`, of which a table has a row for each: a longer list does not compile.
const fn each_has_a_row<const GAINS: usize>(gains: &'static [u16; GAINS]) -> &'static [u16] {
    const {
        if GAINS > PHY_TX_DC_GAIN_COUNT as usize {
            panic!("a mode searches no more gains than a table has rows");
        }
    }
    gains
}

/// Which way a DC code moves after its comparator's reading: down when
/// the comparator reads high, up when it reads low.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DcoMove {
    Down,
    Up,
}

/// The 2 µs before each comparator measurement.
const COMPARATOR_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    crate::wait::SETTLE_TWO_MICROS;
/// The 5 µs between the tone's paths and its stop control.
const TONE_STOP_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<5>();

/// PBUS in its debug mode with the entry's force tests, and in
/// Bluetooth's graph its path's preparation, a level run by
/// [`crate::scope::within`]: the work mode with its pulse its take-down.
struct Entered<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    mode: PhyTxDcMode,
    site: crate::record::WaitSite,
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: crate::registers::access::SharedPhyContext,
> crate::scope::Level for Entered<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        crate::analog::pbus::debug_mode(self.registers);
        for command in tx_on(TransmitPath::DcCalibration) {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                self.site,
            )?;
        }
        if let PhyTxDcMode::Bluetooth = self.mode {
            let value =
                crate::registers::pbus(self.registers).read_result(crate::analog::pbus::BB_FIRST);
            for command in [
                ForceTest::new(crate::analog::pbus::BB_FIRST, value.with_bit_1()),
                bluetooth_tx_path_transaction(),
            ] {
                crate::analog::pbus::force(
                    self.counter,
                    self.registers,
                    command,
                    self.record,
                    self.site,
                )?;
            }
        }
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        Ok(())
    }
}

impl<K: ?Sized, R> Entered<'_, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// The exit's seven force tests, a level run by [`crate::scope::within`]
/// inside [`Entered`], with nothing to set up.
struct Exiting<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: crate::registers::access::SharedPhyContext,
> crate::scope::Level for Exiting<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        let mut first = Ok(());
        for command in RX_ON {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                self.site,
            ) {
                first = first.and(Err(fault));
            }
        }
        first
    }
}

impl<K: ?Sized, R> Exiting<'_, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// A gain's tone, a level run by [`crate::scope::within`]: the tone at
/// 600 and 120 its set-up; the tone's stop and its 5 µs its take-down,
/// which cannot fail.
struct Tone<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    R: crate::registers::access::SharedPhyAccess,
> crate::scope::Level for Tone<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        // Rev0 ROM `phy_txdc_cal+0x56` calls the original
        // `phy_start_tx_tone_step`, not the archive `_new` replacement. The
        // original leaf deliberately leaves DAC scale and TX-gain
        // compensation disabled while the comparator search is active.
        crate::hardware::configure_phy_power_control_tone(
            self.registers,
            TONE_SELECTOR,
            TONE_ATTENUATION,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        // Rev0 ROM `phy_txdc_cal+0x1b2` ends by a tail jump to
        // `phy_start_tx_tone_step(0, 600, 0x78, 0, 0, 0)`: the selectors and
        // paths, 5 µs, then the stop control, the TX gain compensation and
        // the DAC scale.
        crate::hardware::disarm_phy_power_control_tone(
            self.registers,
            TONE_SELECTOR,
            TONE_ATTENUATION,
        );
        crate::wait::short_settle(self.counter, TONE_STOP_SETTLE);
        crate::hardware::release_phy_power_control_tone(self.registers);
        Ok(())
    }
}

impl<K: ?Sized, R> Tone<'_, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// The comparators' ready poll: one observation settle of reads, tallied
/// as [`crate::wait::Polled::TxDcReady`].
///
/// # Errors
///
/// [`crate::fault::PhyFault`]: no read saw ready; the record
/// keeps `site`.
fn await_ready<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl crate::registers::access::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    use crate::wait::poll::{poll_ended, poll_started, settled};
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let ready = crate::wait::Seen::of(&settled(counter, || {
        reads = reads.saturating_add(1);
        crate::hardware::read_phy_tx_dc_ready_status(registers).then_some(())
    }));
    poll_ended(
        counter,
        crate::wait::Polled::TxDcReady,
        started,
        reads,
        ready,
    );
    if ready == crate::wait::Seen::Ready {
        Ok(())
    } else {
        record.exhausted(site, crate::record::Transaction::TxDcReady);
        Err(crate::fault::PhyFault)
    }
}

/// `phy_txdc_cal`, whole, in `mode`'s graph: PBUS in its debug mode with
/// the entry's force tests ([`Entered`]), the exit's force tests on every
/// way out after it ([`Exiting`]), and for each gain its force tests, the
/// TX clock and its tone ([`Tone`]) around twelve comparator iterations,
/// the found codes forced and the measurement cleared.
///
/// SOURCE: rev0 ROM `phy_txdc_cal` at `0x2f82_abbe`, libphy
/// `phy_txdc_cal_init` and `phy_bt_txdc_cal_new`.
///
/// # Errors
///
/// [`crate::fault::PhyFault`]: a force test ran out, the record
/// keeping its command and `site`; [`crate::fault::PhyFault`]:
/// the comparators never reported ready, the record keeping `site`.
pub fn tx_dc<
    'a,
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl crate::registers::access::SharedPhyContext,
    mode: PhyTxDcMode,
    place: &'a mut TxDc,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<TxDcWritten<'a>, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    crate::scope::within(
        Entered::<K, _> {
            counter,
            registers,
            record,
            mode,
            site,
        },
        |entered| {
            let (registers, record) = entered.parts();
            crate::scope::within(
                Exiting {
                    counter,
                    registers,
                    record,
                    site,
                },
                |exiting| {
                    let (registers, record) = exiting.parts();
                    place.dco = [TransmitDcPoints::MIDDLE; PHY_TX_DC_GAIN_COUNT as usize];
                    for (this, &baseband) in GainPosition::every().zip(mode.gains()) {
                        for command in [
                            ForceTest::new(
                                PbusPoint::new(Selector::Bb, PbusPath::Second),
                                baseband,
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoA, PbusPath::Second),
                                TransmitDcCode::MIDDLE.get(),
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoB, PbusPath::Second),
                                TransmitDcCode::MIDDLE.get(),
                            ),
                        ] {
                            force(counter, registers, command, record, site)?;
                        }
                        crate::registers::pbus(registers).set_tx_clock_pair(PhyClockPair::Enabled);
                        *this.slot(&mut place.dco) = crate::scope::within(
                            Tone::<K, _> {
                                counter,
                                registers,
                                record,
                            },
                            |tone| {
                                let (registers, record) = tone.parts();
                                let mut search = Search::new(this);
                                while search.iteration < PHY_TX_DC_ITERATION_COUNT {
                                    for command in [
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoB, PbusPath::First),
                                            search.q.get(),
                                        ),
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoA, PbusPath::First),
                                            search.i.get(),
                                        ),
                                    ] {
                                        force(counter, registers, command, record, site)?;
                                    }
                                    crate::wait::short_settle(counter, COMPARATOR_SETTLE);
                                    crate::hardware::trigger_phy_tx_dc_measurement(registers);
                                    await_ready(counter, registers, record, site)?;
                                    search.apply_comparators(
                                        crate::hardware::read_phy_tx_dc_comparator_status(
                                            registers,
                                        ),
                                    );
                                }
                                let [i, q] = search.average();
                                for command in [
                                    ForceTest::new(
                                        PbusPoint::new(Selector::DcoB, PbusPath::First),
                                        q.get(),
                                    ),
                                    ForceTest::new(
                                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                                        i.get(),
                                    ),
                                ] {
                                    force(counter, registers, command, record, site)?;
                                }
                                crate::hardware::clear_phy_tx_dc_measurement(registers);
                                Ok::<_, crate::fault::PhyFault>(TransmitDcPoints {
                                    a_first: i,
                                    b_first: q,
                                    ..TransmitDcPoints::MIDDLE
                                })
                            },
                        )?;
                    }
                    Ok::<_, crate::fault::PhyFault>(())
                },
            )
        },
    )?;
    Ok(TxDcWritten { place })
}

#[cfg(test)]
mod tests;
