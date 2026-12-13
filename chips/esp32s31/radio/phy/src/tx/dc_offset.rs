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

use crate::analog::pbus::ForceTest;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use oer_chips_esp32s31_hal::types::PhyClockPair;

pub const PHY_TX_DC_GAIN_COUNT: u8 = 5;
pub const PHY_TX_DC_ITERATION_COUNT: u8 = 12;
const ENTER_PBUS_COUNT: u8 = 11;
const EXIT_PBUS_COUNT: u8 = 7;
const INITIAL_DCO: u16 = 0x100;
pub(crate) const MAX_DCO: u16 = 0x1ff;
const TONE_SELECTOR: u16 = 600;
const TONE_STEP: u8 = 120;
const TX_GAINS: [u16; PHY_TX_DC_GAIN_COUNT as usize] = [0, 128, 256, 32, 160];

type GainPosition = oer_portable_bounded::Index<{ PHY_TX_DC_GAIN_COUNT as usize }>;

/// The TX DC offset's place: one four-halfword row a gain. Written whole
/// by [`tx_dc`]; its first three rows revised by the power detector's
/// search (`crate::tx::dc_power_detector`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TxDc {
    dco: [[u16; 4]; PHY_TX_DC_GAIN_COUNT as usize],
}

/// A row the power detector's search revises: the first three gains.
pub(crate) type PowerDetectorRow = oer_portable_bounded::Index<3>;

impl TxDc {
    /// The place before its calibration: every word zero, as the vendor's
    /// initial data.
    pub const UNMEASURED: Self = Self {
        dco: [[0; 4]; PHY_TX_DC_GAIN_COUNT as usize],
    };

    /// A place holding `dco`, for the tests of its readers.
    #[cfg(test)]
    pub(crate) const fn from_rows(dco: [[u16; 4]; PHY_TX_DC_GAIN_COUNT as usize]) -> Self {
        Self { dco }
    }

    /// A place holding `rows` as its first three rows, for a reviser that
    /// keeps its rows apart (the tracking's search).
    pub(crate) const fn with_power_detector_rows(rows: [[u16; 4]; 3]) -> Self {
        let [first, second, third] = rows;
        Self {
            dco: [first, second, third, [0; 4], [0; 4]],
        }
    }

    /// Revise the power detector's three rows: the tracking's search, whose
    /// rows come back apart.
    pub(crate) const fn set_power_detector_rows(&mut self, rows: [[u16; 4]; 3]) {
        let [first, second, third] = rows;
        let [_, _, _, fourth, fifth] = self.dco;
        self.dco = [first, second, third, fourth, fifth];
    }

    /// The first gain's row: the calibrations' environment.
    pub fn first_row(&self) -> [u16; 4] {
        GainPosition::FIRST.read(&self.dco)
    }

    /// The power detector's three rows.
    pub const fn power_detector_rows(&self) -> [[u16; 4]; 3] {
        let [first, second, third, _, _] = self.dco;
        [first, second, third]
    }

    /// Every row: a diagnostic report's copy.
    pub const fn rows(&self) -> [[u16; 4]; PHY_TX_DC_GAIN_COUNT as usize] {
        self.dco
    }

    /// One of the power detector's rows.
    pub(crate) fn power_detector_row(&self, row: PowerDetectorRow) -> [u16; 4] {
        row.widen::<{ PHY_TX_DC_GAIN_COUNT as usize }>()
            .read(&self.dco)
    }

    /// One of the power detector's rows, to revise.
    pub(crate) fn power_detector_row_mut(&mut self, row: PowerDetectorRow) -> &mut [u16; 4] {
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
    /// its proof back: the search's measurements, or its error.
    pub(crate) fn revise<E>(
        self,
        revise: impl FnOnce(&mut TxDc) -> Result<u16, E>,
    ) -> Result<(TxDcRevised<'a>, u16), E> {
        let measurements = revise(self.place)?;
        Ok((TxDcRevised { place: self.place }, measurements))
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
    i: u16,
    q: u16,
    step: u16,
    i_sum: u16,
    q_sum: u16,
}

impl Search {
    const fn new(gain_index: GainPosition) -> Self {
        Self {
            gain_index,
            iteration: 0,
            i: INITIAL_DCO,
            q: INITIAL_DCO,
            step: 124,
            i_sum: 0,
            q_sum: 0,
        }
    }

    fn apply_comparators(&mut self, comparator_high: [bool; 2]) {
        self.i = adjusted_dco(self.i, self.step, DcoMove::after(comparator_high[0]));
        self.q = adjusted_dco(self.q, self.step, DcoMove::after(comparator_high[1]));
        self.step = if self.step == 2 {
            1
        } else {
            // The ROM's byte arithmetic: half a step plus one cannot wrap.
            (self.step >> 1).wrapping_add(1)
        };
        if self.iteration > 7 {
            self.i_sum = self.i_sum.wrapping_add(self.i);
            self.q_sum = self.q_sum.wrapping_add(self.q);
        }
        // At most the search's iterations: no wrap.
        self.iteration = self.iteration.wrapping_add(1);
    }

    const fn average(self) -> [u16; 2] {
        [
            self.i_sum.wrapping_add(2) >> 2,
            self.q_sum.wrapping_add(2) >> 2,
        ]
    }
}

/// The PBus force selecting the Bluetooth transmit path.
const fn bluetooth_tx_path_transaction() -> ForceTest {
    ForceTest::new(
        PbusPoint::new(Selector::RftxA, PbusPath::Second),
        (crate::analog::pbus::BLUETOOTH_TX_PATH as u16) << 3,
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
    const fn gain_count(self) -> u8 {
        match self {
            Self::Wifi => PHY_TX_DC_GAIN_COUNT,
            Self::Bluetooth { .. } => 3,
        }
    }

    const fn selected_gain(self, gain_index: u8) -> u16 {
        match self {
            Self::Wifi => tx_bb_gain(gain_index),
            Self::Bluetooth { .. } => {
                crate::calibration::bluetooth::bluetooth_gain_index_to_baseband(gain_index as u32)
                    as u16
            }
        }
    }
}

/// The gain of `index`. An index past the table is the ROM's own case,
/// which answers 128.
pub const fn tx_bb_gain(index: u8) -> u16 {
    match TX_GAINS.split_at_checked(index as usize) {
        Some((_, [gain, ..])) => *gain,
        _ => 128,
    }
}

/// Which way a DC code moves after its comparator's reading: down when
/// the comparator reads high, up when it reads low.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DcoMove {
    Down,
    Up,
}

impl DcoMove {
    /// The move a comparator's reading asks for.
    pub const fn after(comparator_high: bool) -> Self {
        if comparator_high {
            Self::Down
        } else {
            Self::Up
        }
    }
}

pub const fn adjusted_dco(current: u16, step: u16, direction: DcoMove) -> u16 {
    match direction {
        DcoMove::Down => current.saturating_sub(step),
        DcoMove::Up => {
            let value = current.saturating_add(step);
            if value > MAX_DCO { MAX_DCO } else { value }
        }
    }
}

const fn enter_pbus_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x080),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x07c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x00b),
        _ => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1cf),
    }
}

const fn exit_pbus_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x040),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

/// The 2 µs before each comparator measurement.
const COMPARATOR_SETTLE: oer_portable_settle::SettleLimit =
    crate::executor::wait::SETTLE_TWO_MICROS;
/// The 5 µs between the tone's paths and its stop control.
const TONE_STOP_MICROS: u64 = 5;
const TONE_STOP_SETTLE: oer_portable_settle::SettleLimit =
    match oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(
        TONE_STOP_MICROS,
    )) {
        Some(limit) => limit,
        None => panic!("the tone's stop settle lies within the longest a settle may wait"),
    };

/// The longest [`tx_dc`] spins, its Wi-Fi graph the longer: the entry's
/// eleven force tests; each gain's three force tests, its twelve
/// iterations of two force tests, the 2 µs and the ready poll's
/// observation settle, its two final force tests and its tone's 5 µs; the
/// exit's seven force tests and the work mode's two settles.
#[cfg(test)]
pub(crate) const TX_DC_BOUND: oer_portable_time::Duration = {
    let force = crate::analog::pbus::FORCE_TEST_BOUND.as_micros();
    let iteration = 2 * force + 2 + crate::executor::wait::poll::OBSERVATION_MICROS;
    let gain =
        3 * force + PHY_TX_DC_ITERATION_COUNT as u64 * iteration + 2 * force + TONE_STOP_MICROS;
    oer_portable_time::Duration::from_micros(
        ENTER_PBUS_COUNT as u64 * force
            + PHY_TX_DC_GAIN_COUNT as u64 * gain
            + EXIT_PBUS_COUNT as u64 * force
            + 1
            + 2,
    )
};

/// PBUS in its debug mode with the entry's force tests, and in
/// Bluetooth's graph its path's preparation, a level run by
/// [`crate::scope::within`]: the work mode with its pulse its take-down.
struct Entered<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    mode: PhyTxDcMode,
    site: crate::record::WaitSite,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for Entered<'_, D, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        oer_chips_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        for index in 0..ENTER_PBUS_COUNT {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                enter_pbus_transaction(index),
                self.record,
                self.site,
            )?;
        }
        if let PhyTxDcMode::Bluetooth = self.mode {
            let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                self.registers,
                crate::analog::pbus::BB_FIRST,
            );
            for command in [
                ForceTest::new(crate::analog::pbus::BB_FIRST, value | 2),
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

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        None
    }
}

impl<D, K: ?Sized, R> Entered<'_, D, K, R> {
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
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for Exiting<'_, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        let mut first = None;
        for index in 0..EXIT_PBUS_COUNT {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                exit_pbus_transaction(index),
                self.record,
                self.site,
            ) {
                first = first.or(Some(fault));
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
struct Tone<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
> crate::scope::Level for Tone<'_, D, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        // Rev0 ROM `phy_txdc_cal+0x56` calls the original
        // `phy_start_tx_tone_step`, not the archive `_new` replacement. The
        // original leaf deliberately leaves DAC scale and TX-gain
        // compensation disabled while the comparator search is active.
        crate::hardware::configure_phy_power_control_tone(self.registers, TONE_SELECTOR, TONE_STEP);
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        // Rev0 ROM `phy_txdc_cal+0x1b2` ends by a tail jump to
        // `phy_start_tx_tone_step(0, 600, 0x78, 0, 0, 0)`: the selectors and
        // paths, 5 µs, then the stop control, the TX gain compensation and
        // the DAC scale.
        crate::hardware::disarm_phy_power_control_tone(self.registers, TONE_SELECTOR, TONE_STEP);
        D::settle(self.counter, TONE_STOP_SETTLE);
        crate::hardware::release_phy_power_control_tone(self.registers);
        None
    }
}

impl<D, K: ?Sized, R> Tone<'_, D, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// The comparators' ready poll: one observation settle of reads, tallied
/// as [`crate::executor::wait::Polled::TxDcReady`].
///
/// # Errors
///
/// [`crate::fault::PhyFault::TxDcReady`]: no read saw ready; the record
/// keeps `site`.
fn await_ready<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    use crate::executor::wait::poll::{poll_ended, poll_started, settled};
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let ready = settled(counter, || {
        reads = reads.saturating_add(1);
        crate::hardware::read_phy_tx_dc_ready_status(registers).then_some(())
    })
    .is_ok();
    poll_ended(
        counter,
        crate::executor::wait::Polled::TxDcReady,
        started,
        reads,
        ready,
    );
    if ready {
        Ok(())
    } else {
        record.exhausted(site, crate::record::Transaction::TxDcReady);
        Err(crate::fault::PhyFault::TxDcReady)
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
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out, the record
/// keeping its command and `site`; [`crate::fault::PhyFault::TxDcReady`]:
/// the comparators never reported ready, the record keeping `site`.
pub fn tx_dc<
    'a,
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    mode: PhyTxDcMode,
    place: &'a mut TxDc,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<TxDcWritten<'a>, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    const {
        if (D::MAX_MICROS as u64) < TONE_STOP_MICROS {
            panic!("the backend completes the tone's stop settle");
        }
    }
    crate::scope::within(
        Entered::<D, K, _> {
            counter,
            registers,
            record,
            mode,
            site,
            delay: core::marker::PhantomData,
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
                    place.dco = [[INITIAL_DCO; 4]; PHY_TX_DC_GAIN_COUNT as usize];
                    let mut gain = Some(GainPosition::FIRST);
                    while let Some(this) = gain.filter(|gain| gain.to_u8() < mode.gain_count()) {
                        for command in [
                            ForceTest::new(
                                PbusPoint::new(Selector::Bb, PbusPath::Second),
                                mode.selected_gain(this.to_u8()),
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoA, PbusPath::Second),
                                INITIAL_DCO,
                            ),
                            ForceTest::new(
                                PbusPoint::new(Selector::DcoB, PbusPath::Second),
                                INITIAL_DCO,
                            ),
                        ] {
                            force(counter, registers, command, record, site)?;
                        }
                        oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
                            registers,
                            PhyClockPair::Enabled,
                        );
                        *this.slot(&mut place.dco) = crate::scope::within(
                            Tone::<D, K, _> {
                                counter,
                                registers,
                                record,
                                delay: core::marker::PhantomData,
                            },
                            |tone| {
                                let (registers, record) = tone.parts();
                                let mut search = Search::new(this);
                                while search.iteration < PHY_TX_DC_ITERATION_COUNT {
                                    for command in [
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoB, PbusPath::First),
                                            search.q,
                                        ),
                                        ForceTest::new(
                                            PbusPoint::new(Selector::DcoA, PbusPath::First),
                                            search.i,
                                        ),
                                    ] {
                                        force(counter, registers, command, record, site)?;
                                    }
                                    D::settle(counter, COMPARATOR_SETTLE);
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
                                        q,
                                    ),
                                    ForceTest::new(
                                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                                        i,
                                    ),
                                ] {
                                    force(counter, registers, command, record, site)?;
                                }
                                crate::hardware::clear_phy_tx_dc_measurement(registers);
                                Ok([i, q, INITIAL_DCO, INITIAL_DCO])
                            },
                        )?;
                        gain = this.next();
                    }
                    Ok(())
                },
            )
        },
    )?;
    Ok(TxDcWritten { place })
}

#[cfg(test)]
mod tests;
