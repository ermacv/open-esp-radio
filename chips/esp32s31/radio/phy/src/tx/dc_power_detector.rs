//! Rust-owned TX-DC calibration through the power detector.
//!
//! The pinned esp-phy-lib supplies the 562-byte root
//! `phy_txdc_cal_pwdet_init` and its 948-byte search child
//! `phy_txdc_cal_pwdet_new`. Runtime Wi-Fi and BT/154 use the cleanup-enabled
//! form; vendor diagnostic branches are omitted.
//! The semantic model exposes every delay, SAR observation and PBus force as
//! an externally completed action. The production target executes the same
//! finite graph inside an owned PHY transaction. PBus work stays direct;
//! each SAR/PWDET conversion transfers hardware custody to the P2 timer
//! handler and returns before the search advances.

use crate::analog::pbus::ForceTest;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use oer_chips_esp32s31_hal::types::PhyClockPair;
use oer_portable_bounded::Index;

#[cfg(test)]
const COMPONENT_COUNT: u8 = 2;
const DEFAULT_DCO: [u16; 4] = [0x100; 4];
const TX_BB_GAIN: [u16; 3] = [0, 0x80, 0x100];

type Row = Index<{ TX_BB_GAIN.len() }>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetSearchRequest {
    pub identity: u8,
    pub initial: [u16; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetSearchOutcome {
    pub identity: u8,
    pub dco: [u16; 4],
    pub measurements: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetParameters {
    pub dco: [[u16; 4]; 3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxDcPwdetOutcome {
    pub dco: [[u16; 4]; 3],
    pub total_measurements: u16,
}

/// Which use of `phy_txdc_cal_pwdet_init` runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyTxDcPwdetMode {
    /// Wi-Fi's.
    Wifi,
    /// Bluetooth's `(1, 0, 1)`: its path's PBUS read and force after the
    /// entry.
    Bluetooth,
}

const fn tx_off(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
    }
}

const fn rx_off(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

const fn tx_on(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x80),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x7c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x0b),
        // Complete ROM phy_pbus_xpd_tx_on(15, 0) ends with selector 5.
        // This precedes SAR setup and the per-row gain selection.
        _ => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1cf),
    }
}

const fn default_dco(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            DEFAULT_DCO[0],
        ),
        1 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            DEFAULT_DCO[1],
        ),
        2 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            DEFAULT_DCO[2],
        ),
        _ => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
            DEFAULT_DCO[3],
        ),
    }
}

/// The 10 µs before each measurement of the search.
const SEARCH_SETTLE: oer_portable_settle::SettleLimit =
    match oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(10)) {
        Some(limit) => limit,
        None => panic!("the search's settle lies within the longest a settle may wait"),
    };

/// The measurements one component can take: its search's limit.
#[cfg(test)]
const COMPONENT_MEASUREMENTS: u64 = crate::tx::dc_parabola::MEASUREMENT_LIMIT as u64;

/// The longest one measurement spins: four force tests, 10 µs and two
/// tone conversions.
#[cfg(test)]
const MEASUREMENT_BOUND: u64 = 4 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
    + 10
    + 2 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros();

/// The longest [`tx_dc_pwdet_search`] spins: both components' every
/// measurement and the four force tests of the commit.
#[cfg(test)]
pub(crate) const TX_DC_PWDET_SEARCH_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        COMPONENT_COUNT as u64 * COMPONENT_MEASUREMENTS * MEASUREMENT_BOUND
            + 4 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros(),
    );

/// The longest [`tx_dc_pwdet`] spins, its Bluetooth use the longer: the
/// entry's nineteen force tests, the tone's 1 µs and Bluetooth's two; for
/// each row its two force tests and its search; the cleanup's nine force
/// tests and the work mode's two settles.
#[cfg(test)]
pub(crate) const TX_DC_PWDET_BOUND: oer_portable_time::Duration = {
    let force = crate::analog::pbus::FORCE_TEST_BOUND.as_micros();
    oer_portable_time::Duration::from_micros(
        (5 + 3 + 11 + 2) * force
            + 1
            + TX_BB_GAIN.len() as u64 * (2 * force + TX_DC_PWDET_SEARCH_BOUND.as_micros())
            + (4 + 5) * force
            + 1
            + 2,
    )
};

/// TRIAL (tasks/657): the measurements of the found word's leakage.
const LEAK_REPEATS: u8 = 10;

/// The two places of a DCO word the search moves: its last two entries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Component {
    First,
    Second,
}

impl Component {
    const fn of(self, word: [u16; 4]) -> u16 {
        let [_, _, first, second] = word;
        match self {
            Self::First => first,
            Self::Second => second,
        }
    }

    /// Its place among the two, as the record names it.
    const fn index(self) -> u8 {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }

    fn set(self, word: &mut [u16; 4], value: u16) {
        let [_, _, first, second] = word;
        *(match self {
            Self::First => first,
            Self::Second => second,
        }) = value;
    }
}

/// The four DCO force tests of `word`, in the archive's order.
fn force_dco<K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    word: [u16; 4],
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    let [a_first, b_first, a_second, b_second] = word;
    for command in [
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), a_first),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), b_first),
        ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), a_second),
        ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), b_second),
    ] {
        crate::analog::pbus::force(counter, registers, command, record, site)?;
    }
    Ok(())
}

/// The search of `phy_txdc_cal_pwdet_new`'s place: for each of the two
/// components, the parabola's search from the request's code
/// ([`crate::tx::dc_parabola::search`]), the other component at its code
/// so far; then the four DCO force tests of the found word. A measurement
/// forces the working word, waits 10 µs and averages two tone conversions
/// ([`crate::tx::sar::convert`] by [`crate::tx::sar::ReadyPoll::Tone`]),
/// each told to `watch`. A component whose search found no vertex keeps
/// the code of its least reading, and `record` keeps the fact
/// ([`crate::record::MissedVertex`]).
///
/// DEPARTURE (same result, tasks/657): the vendor scans each component
/// code by code from two prechecks, up then down until its samples leave
/// the least's band, and takes the band's middle, 103 to 122 measurements
/// a pass; this search fits a parabola through three points twelve codes
/// apart, 18 a pass from a start near the least. SOURCE: pinned esp-phy-lib
/// `phy_txdc_cal_pwdet_new`, size 948 (the vendor's scan); the stand
/// record of tasks/653 (oer-notes `research/653-dense-scan-2026-12-12.md`:
/// the leakage left by the vendor's code and by the parabola's, 1 646.2
/// and 1 646.4, sd 1.7, s31-a, channel 13); the same under another source
/// (`research/657-loud-series-2026-12-12.md`). "Same result" is within the
/// detector's noise: the two may part by a few codes, and three codes from
/// the least read 0.182 · 3² ≈ 1.6 above it, against a reading's noise of
/// about 2. The vendor-run comparison over a modelled parabola whose least
/// lies beyond a spacing from the start (`registration --detector far`,
/// least 276 and 239) finds the parabola's codes at the least and the
/// vendor's at 273 and 241, three and two codes off; both are written in
/// the gain memory's first data word, at bits 22 and 13
/// (`PhyGainMemoryEntry::transmit`, SOURCE `ROM_REV0_PHY_WRITE_GAIN_MEM`).
///
/// The search is the span [`crate::executor::wait::Span::TxDcPowerDetector`]:
/// `counter` is told its edges before its first access and after its
/// last, on every way out.
///
/// # Errors
///
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out, the record
/// keeping its command and `site`; [`crate::fault::PhyFault::SarReady`]: a
/// conversion's poll never saw ready, the record keeping `site`.
pub(crate) fn tx_dc_pwdet_search<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyTxDcPwdetSearchRequest,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxDcPwdetSearchOutcome, crate::fault::PhyFault> {
    use crate::executor::wait::{Edge, Span};
    counter.span(Span::TxDcPowerDetector, Edge::Began);
    let searched = search_within::<D, K, W>(counter, registers, request, watch, record, site);
    counter.span(Span::TxDcPowerDetector, Edge::Ended);
    searched
}

/// [`tx_dc_pwdet_search`] between its span's edges.
// INLINE: the span adds no code where its tally marks nothing; one body,
// as before the span, keeps the image's text unchanged (tasks/657).
#[inline(always)]
fn search_within<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyTxDcPwdetSearchRequest,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxDcPwdetSearchOutcome, crate::fault::PhyFault> {
    let arm = crate::tx::calibration::TONE_ARM;
    let mut measure = |registers: &mut _, record: &mut _, word| {
        force_dco(counter, registers, word, record, site)?;
        D::settle(counter, SEARCH_SETTLE);
        let mut sum = 0_u32;
        for _ in 0..2 {
            let value = crate::tx::sar::convert::<D, K, W>(
                counter,
                registers,
                crate::tx::sar::ReadyPoll::Tone,
                arm,
                watch,
                record,
                site,
            )?;
            sum = sum.wrapping_add(u32::from(value));
        }
        // The mean of two 16-bit samples fits 16 bits.
        Ok::<u16, crate::fault::PhyFault>((sum / 2) as u16)
    };
    let mut working = request.initial;
    let mut measurements = 0_u8;
    for component in [Component::First, Component::Second] {
        let searched = crate::tx::dc_parabola::search(component.of(request.initial), |code| {
            component.set(&mut working, code);
            let sar = measure(&mut *registers, &mut *record, working)?;
            // TRIAL (tasks/657): each measured point, as the vendor scan's
            // "up" points are recorded (direction 2).
            counter.scan(crate::executor::wait::ScanEvent::TxPoint {
                component: component.index(),
                direction: 2,
                code,
                sar,
            });
            Ok(sar)
        })?;
        measurements = measurements.saturating_add(searched.measurements);
        let vertex = searched.vertex;
        component.set(&mut working, vertex.code());
        if let crate::tx::dc_parabola::Vertex::Missed { code } = vertex {
            record.missed_vertex(crate::record::MissedVertex {
                row: request.identity,
                component: component.index(),
                fits: searched.fits,
                code,
            });
        }
    }
    // TRIAL (tasks/657): the leakage left by the found word, measured
    // LEAK_REPEATS times while the journal records; then committed below.
    if counter.trial_leak() {
        for _ in 0..LEAK_REPEATS {
            let sar = measure(&mut *registers, &mut *record, working)?;
            counter.scan(crate::executor::wait::ScanEvent::TxLeak {
                candidate: 0,
                first: Component::First.of(working),
                second: Component::Second.of(working),
                sar,
            });
        }
    }
    force_dco(counter, registers, working, record, site)?;
    Ok(PhyTxDcPwdetSearchOutcome {
        identity: request.identity,
        dco: working,
        measurements,
    })
}

/// The calibration's path for `phy_txdc_cal_pwdet_init`, a level run by
/// [`crate::scope::within`]: the TX clock, the power detector and PBUS's
/// debug mode its set-up, which cannot fail; the cleanup's nine force
/// tests, the tone's stop, the work mode with its pulse and the TX clock
/// off its take-down, every write of it run.
struct PwdetPath<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    delay: core::marker::PhantomData<D>,
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for PwdetPath<'_, D, K, R>
{
    type Fault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), crate::fault::PhyFault> {
        use oer_chips_esp32s31_hal::radio::phy::{pbus, power_detector};
        pbus::configure_tx_clock(self.registers, PhyClockPair::Enabled);
        power_detector::configure_enabled(self.registers);
        oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(self.registers));
        Ok(())
    }

    fn take_down(&mut self) -> Option<crate::fault::PhyFault> {
        let mut first = None;
        for command in (0..4).map(default_dco).chain((0..5).map(tx_off)) {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                self.site,
            ) {
                first = first.or(Some(fault));
            }
        }
        crate::hardware::configure_phy_calibration_tone_wide(self.registers, false, 0x80, 0x78);
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
            self.registers,
            PhyClockPair::Disabled,
        );
        first
    }
}

impl<D, K: ?Sized, R> PwdetPath<'_, D, K, R> {
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

/// `phy_txdc_cal_pwdet_init`, whole but the restore slot's two fields,
/// which its caller prepares before and restores after: inside its path
/// ([`PwdetPath`]) the TX and RX off and on force tests around the wide
/// tone, in `mode`'s Bluetooth use its path, the SAR's mode, and for each
/// of the three rows its two force tests and its search
/// ([`tx_dc_pwdet_search`] at [`crate::record::WaitSite::TxDcPowerDetectorSearch`]),
/// each row read from `dc` and its result written back there. It answers
/// the searches' measurements.
///
/// SOURCE: pinned esp-phy-lib `phy_txdc_cal_pwdet_init`, size 562, in
/// its cleanup-enabled form.
///
/// # Errors
///
/// [`crate::fault::PhyFault::Pbus`]: a force test ran out;
/// [`crate::fault::PhyFault::SarReady`]: a search's conversion never saw
/// ready. The body's fault is the answer over the cleanup's.
pub(crate) fn tx_dc_pwdet<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    W: crate::tx::sar::Watch,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    dc: &mut crate::tx::dc_offset::TxDc,
    mode: PhyTxDcPwdetMode,
    watch: &mut W,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<u16, crate::fault::PhyFault> {
    use crate::analog::pbus::force;
    crate::scope::within(
        PwdetPath::<D, K, _> {
            counter,
            registers,
            record,
            site,
            delay: core::marker::PhantomData,
        },
        |path| {
            let (registers, record) = path.parts();
            for command in (0..5).map(tx_off).chain((0..3).map(rx_off)) {
                force(counter, registers, command, record, site)?;
            }
            crate::hardware::configure_phy_calibration_tone_wide(registers, true, 0x200, 0x78);
            D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
            for command in (0..11).map(tx_on) {
                force(counter, registers, command, record, site)?;
            }
            if let PhyTxDcPwdetMode::Bluetooth = mode {
                let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                    registers,
                    crate::analog::pbus::BB_FIRST,
                );
                for command in [
                    ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), value | 2),
                    ForceTest::new(
                        PbusPoint::new(Selector::RftxA, PbusPath::Second),
                        u16::from(crate::analog::pbus::BLUETOOTH_TX_PATH) << 3,
                    ),
                ] {
                    force(counter, registers, command, record, site)?;
                }
            }
            oer_chips_esp32s31_hal::radio::phy::power_detector::configure_txdc_sar(registers);
            let mut total_measurements = 0_u16;
            let mut next = Some(Row::FIRST);
            while let Some(row) = next {
                next = row.next();
                for command in [
                    ForceTest::new(
                        PbusPoint::new(Selector::RftxB, PbusPath::First),
                        if next.is_none() { 0x1e7 } else { 0x1ef },
                    ),
                    ForceTest::new(
                        PbusPoint::new(Selector::Bb, PbusPath::Second),
                        row.read(&TX_BB_GAIN),
                    ),
                ] {
                    force(counter, registers, command, record, site)?;
                }
                counter.scan(crate::executor::wait::ScanEvent::TxRow {
                    row: row.to_u8(),
                    gain: row.read(&TX_BB_GAIN),
                });
                let outcome = tx_dc_pwdet_search::<D, K, W>(
                    counter,
                    registers,
                    PhyTxDcPwdetSearchRequest {
                        identity: row.to_u8(),
                        initial: dc.power_detector_row(row),
                    },
                    watch,
                    record,
                    crate::record::WaitSite::TxDcPowerDetectorSearch,
                )?;
                *dc.power_detector_row_mut(row) = outcome.dco;
                total_measurements =
                    total_measurements.wrapping_add(u16::from(outcome.measurements));
            }
            Ok(total_measurements)
        },
    )
}
