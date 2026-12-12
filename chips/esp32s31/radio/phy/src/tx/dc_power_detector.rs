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
#[cfg(test)]
const SCAN_DIRECTION_COUNT: u8 = 2;
const SCAN_POINT_LIMIT: u8 = 50;
const PRECHECK_LIMIT: u8 = 2;
const MEASUREMENT_CAPACITY: usize = 100;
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

/// The measurements one component can take: two prechecks of two, and
/// both directions of the scan.
#[cfg(test)]
const COMPONENT_MEASUREMENTS: u64 =
    2 * PRECHECK_LIMIT as u64 + SCAN_DIRECTION_COUNT as u64 * SCAN_POINT_LIMIT as u64;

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

/// TRIAL (tasks/653): the dense scan's reach around the search's start.
const DENSE_REACH: i16 = 12;
/// TRIAL (tasks/653): the measurements of each candidate's leakage.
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

    fn set(self, word: &mut [u16; 4], value: u16) {
        let [_, _, first, second] = word;
        *(match self {
            Self::First => first,
            Self::Second => second,
        }) = value;
    }
}

/// A direction of the scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    Up,
    Down,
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

/// A component's result from its scan's `count` samples, the first
/// `boundary + 1` of them upward: each sample smoothed toward its
/// neighbour, then the middle of the codes whose samples lie within the
/// threshold of the minimum.
fn component_result(
    samples: &mut [u16; MEASUREMENT_CAPACITY],
    count: u8,
    boundary: u8,
    base: u16,
    positive_step: u8,
    negative_step: u8,
) -> u16 {
    let count = usize::from(count).min(MEASUREMENT_CAPACITY);
    let boundary = usize::from(boundary);
    let scanned = samples.get_mut(..count).unwrap_or_default();
    for index in 0..count {
        let head = index == 0 || index == boundary + 1;
        let neighbour = if head {
            scanned.get(index.wrapping_add(1)).copied()
        } else {
            index
                .checked_sub(1)
                .and_then(|before| scanned.get(before).copied())
        };
        if let (Some(neighbour), Some(place)) = (neighbour, scanned.get_mut(index))
            && (if head {
                neighbour < *place
            } else {
                *place < neighbour
            })
        {
            *place = neighbour;
        }
    }
    let [first, ..] = *samples;
    let first_negative = samples
        .get(..count)
        .and_then(|scanned| scanned.get(boundary + 1).or(scanned.last()))
        .copied()
        .unwrap_or(first);
    let threshold = first.abs_diff(first_negative).max(20);
    let minimum = first.min(first_negative);
    let base = base as i16;
    let mut upper = base.wrapping_add(i16::from(positive_step));
    let low_bound = base.wrapping_sub(i16::from(negative_step));
    let mut lower = low_bound;
    for (index, sample) in samples.iter().take(count).enumerate() {
        if *sample <= minimum.wrapping_add(threshold) {
            let mut candidate = base
                .wrapping_add(boundary as i16)
                .wrapping_add(1)
                .wrapping_sub(i16::from(negative_step))
                .wrapping_sub(index as i16);
            if index <= boundary {
                upper = base
                    .wrapping_add(i16::from(positive_step))
                    .wrapping_add(index as i16);
                candidate = low_bound;
            }
            lower = candidate;
        }
    }
    (upper.wrapping_add(lower).wrapping_add(1) / 2) as u16
}

/// `phy_txdc_cal_pwdet_new`, whole: for each of the two components its
/// prechecks, which narrow the steps up and down, its scan up then down
/// until the samples leave the minimum's band, and its result; then the
/// four DCO force tests of the found word. A measurement forces the
/// working word, waits 10 µs and averages two tone conversions
/// ([`crate::tx::sar::convert`] by [`crate::tx::sar::ReadyPoll::Tone`]),
/// each told to `watch`.
///
/// SOURCE: pinned esp-phy-lib `phy_txdc_cal_pwdet_new`, size 948.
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
    let mut measurements = 0_u8;
    let mut measure =
        |registers: &mut _, record: &mut _, word: [u16; 4], component: Component, direction: u8| {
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
            // TRIAL (tasks/653): the dense scan's points (4, 5) and the
            // leakage's (6) are no part of the search's count.
            if direction < 4 {
                measurements = measurements.wrapping_add(1);
            }
            counter.scan(crate::executor::wait::ScanEvent::TxPoint {
                component: match component {
                    Component::First => 0,
                    Component::Second => 1,
                },
                direction,
                code: component.of(word),
                sar: (sum / 2) as u16,
            });
            Ok::<u16, crate::fault::PhyFault>((sum / 2) as u16)
        };
    // TRIAL (tasks/653): the dense scan, before the vendor's search in the
    // row's state: for each component, every code within DENSE_REACH of the
    // search's start, the other component at its start, twice, in a fixed
    // order (each repeat upward), by the search's own measurement.
    let dense = if counter.trial_dense() {
        [Component::First, Component::Second].as_slice()
    } else {
        [].as_slice()
    };
    for &component in dense {
        let base = component.of(request.initial);
        let mut word = request.initial;
        for repeat in 0..2_u8 {
            for delta in -DENSE_REACH..=DENSE_REACH {
                component.set(&mut word, base.wrapping_add(delta as u16));
                measure(registers, record, word, component, 4 + repeat)?;
            }
        }
    }
    let mut working = request.initial;
    for component in [Component::First, Component::Second] {
        let base = component.of(request.initial);
        let mut positive_step = 10_u8;
        let mut negative_step = 10_u8;
        for _ in 0..PRECHECK_LIMIT {
            component.set(&mut working, base.wrapping_add(u16::from(positive_step)));
            let positive = measure(registers, record, working, component, 0)?;
            component.set(&mut working, base.wrapping_sub(u16::from(negative_step)));
            let negative = measure(registers, record, working, component, 1)?;
            if negative.wrapping_add(15) < positive {
                positive_step = positive_step.wrapping_sub(5);
            } else if negative > positive.wrapping_add(15) {
                negative_step = negative_step.wrapping_sub(5);
            } else {
                break;
            }
        }
        let mut samples = [0_u16; MEASUREMENT_CAPACITY];
        let mut count = 0_u8;
        let mut boundary = 0_u8;
        for direction in [Direction::Up, Direction::Down] {
            let mut minimum = u16::MAX;
            let mut offset = 0_u8;
            loop {
                let delta = match direction {
                    // Two bytes' sum and its negation cannot wrap in 16 bits.
                    Direction::Up => i16::from(positive_step).wrapping_add(i16::from(offset)),
                    Direction::Down => i16::from(negative_step)
                        .wrapping_add(i16::from(offset))
                        .wrapping_neg(),
                };
                component.set(&mut working, base.wrapping_add(delta as u16));
                let sample = measure(
                    registers,
                    record,
                    working,
                    component,
                    match direction {
                        Direction::Up => 2,
                        Direction::Down => 3,
                    },
                )?;
                if let Some(place) = samples.get_mut(usize::from(count)) {
                    *place = sample;
                }
                count = count.saturating_add(1);
                minimum = minimum.min(sample);
                if (offset >= 6 && sample > minimum.wrapping_add(30))
                    || offset.wrapping_add(1) == SCAN_POINT_LIMIT
                {
                    break;
                }
                // Below the scan's limit: no wrap.
                offset = offset.wrapping_add(1);
            }
            if direction == Direction::Up {
                boundary = offset;
            }
        }
        component.set(
            &mut working,
            component_result(
                &mut samples,
                count,
                boundary,
                base,
                positive_step,
                negative_step,
            ),
        );
    }
    // TRIAL (tasks/653): the leakage left by the vendor's result and by
    // each given candidate of this row, each forced and measured
    // LEAK_REPEATS times; the vendor's result is forced again last.
    let given = counter.trial_candidates(request.identity);
    let vendor = [Component::First.of(working), Component::Second.of(working)];
    // TRIAL (tasks/657): only while the journal records.
    let leak = counter.trial_leak();
    for (candidate, codes) in core::iter::once(Some(vendor))
        .filter(|_| leak)
        .chain(given)
        .enumerate()
        .filter_map(|(candidate, codes)| Some((candidate, codes?)))
    {
        let mut word = working;
        Component::First.set(&mut word, codes[0]);
        Component::Second.set(&mut word, codes[1]);
        for _ in 0..LEAK_REPEATS {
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
            counter.scan(crate::executor::wait::ScanEvent::TxLeak {
                candidate: candidate as u8,
                first: codes[0],
                second: codes[1],
                sar: (sum / 2) as u16,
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

#[cfg(test)]
mod tests {
    /// `phy_txdc_cal_pwdet_new`'s result of a component: each scan's head
    /// takes the lesser of itself and the next point, every other point
    /// the greater of itself and the one before; the band is the lesser
    /// head's plus their difference, at least 20; the result is the middle
    /// of the last codes within it each way.
    #[test]
    fn a_component_s_result_is_the_middle_of_its_band_over_the_smoothed_scans() {
        let mut samples = [0_u16; super::MEASUREMENT_CAPACITY];
        // Up from 266: 200, 100, 150, 110; down from 246: 100, 120, 300.
        for (place, sample) in samples.iter_mut().zip([200, 100, 150, 110, 100, 120, 300]) {
            *place = sample;
        }
        // Smoothed: 100, 100, 150, 150 and 100, 120, 300; the band up to
        // 120 reaches 267 up and 245 down: their middle, rounded up, 256.
        assert_eq!(
            super::component_result(&mut samples, 7, 3, 256, 10, 10),
            256
        );
    }

    /// The band is at least 20 above the lesser head: a point 21 above,
    /// heads alike, lies outside it.
    #[test]
    fn the_band_is_at_least_twenty() {
        let mut samples = [0_u16; super::MEASUREMENT_CAPACITY];
        // Up from 266: 100, 100, 121, 121; down from 246: 100, 100, 100.
        for (place, sample) in samples.iter_mut().zip([100, 100, 121, 121, 100, 100, 100]) {
            *place = sample;
        }
        // The band up to 120 reaches 267 up and 244 down: their middle,
        // rounded up, 256.
        assert_eq!(
            super::component_result(&mut samples, 7, 3, 256, 10, 10),
            256
        );
    }
}
