//! The TX DC measurement as a device model for the journal of register
//! accesses: told of the writes of its control and status word, it counts
//! the measurements its start begins, and answers its ready flag and its I
//! and Q comparators as the run scripts them. The word's other fields read
//! as written. Beside it, the view of a journal without the reads of the
//! first tone path's control word.

use core::cell::Cell;

use alloc::vec::Vec;
use oer_portable_machine_model::{Direction, Entry, EntryIndex, Read, Write, offset};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::fe::{
    PhyBasebandConfigOracleFe, tx_dc_measurement_control_status,
};
use oer_soc_espressif_esp32s31_pac::instances;

use crate::regions;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = instances::fe::SIZE / 4;

/// When a measurement reads ready, counted in reads of its word since the
/// start that began it (made up for a test: how long a measurement takes
/// is the stand's).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Measurement {
    /// From the read that follows this many reads since the start; none
    /// begun: never.
    After(u32),
    /// At its first read for the measurements before this one, counted from
    /// 0, and never from it on.
    StuckFrom(u32),
    /// Never: every read finds the measurement busy.
    Never,
}

/// When one comparator reads high, by the reads of the word before (made
/// up for a test: a residual offset's sign as the comparator sees it).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparator {
    /// Always high or always low.
    Constant(bool),
    /// High at the read that follows `n` reads while `n` modulo `every`
    /// lies in `from..until`: a comparator that moves with the reads.
    Cycling { every: u32, from: u32, until: u32 },
}

impl Comparator {
    /// The comparator at the read that follows `earlier` ones.
    fn at(self, earlier: u32) -> bool {
        match self {
            Self::Constant(high) => high,
            Self::Cycling { every, from, until } => earlier
                .checked_rem(every)
                .is_some_and(|phase| (from..until).contains(&phase)),
        }
    }
}

/// How a run scripts the TX DC measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxDcScript {
    /// When a measurement reads ready.
    pub ready: Measurement,
    /// The I comparator.
    pub i: Comparator,
    /// The Q comparator.
    pub q: Comparator,
}

impl TxDcScript {
    /// Each measurement ready at its first read, both comparators low.
    pub const QUIET: Self = Self {
        ready: Measurement::After(0),
        i: Comparator::Constant(false),
        q: Comparator::Constant(false),
    };
}

/// The TX DC measurement.
///
/// - A write of the word whose start rises (set where the word as last
///   written held it clear) begins a measurement; the reads of the word
///   count from it.
/// - The ready flag and the two comparators read as the script says; each
///   is read-only, placed by its generated mask over the word as written.
///
/// SOURCE: ROM_REV0_PHY_TXDC_CAL (the enable set, the start cleared then
/// set, the ready flag polled, the I and Q comparators read one a read).
#[derive(Debug)]
pub struct TxDcMeasurement {
    script: TxDcScript,
    /// The word as last written.
    control: Cell<u32>,
    /// The reads of the word since the last measurement began; none before
    /// the first.
    since_start: Cell<Option<u32>>,
    /// The measurements begun.
    measurements: Cell<u32>,
    /// The reads of the word.
    reads: Cell<u32>,
}

impl TxDcMeasurement {
    /// The measurement as `script` says, none begun.
    pub const fn new(script: TxDcScript) -> Self {
        Self {
            script,
            control: Cell::new(0),
            since_start: Cell::new(None),
            measurements: Cell::new(0),
            reads: Cell::new(0),
        }
    }

    /// The measurements begun.
    pub fn measurements(&self) -> u32 {
        self.measurements.get()
    }

    /// Whether the word `word` holds the start set.
    fn started(word: u32) -> bool {
        let mut words = [0; FE_WORDS];
        let Some(slot) = words.get_mut(tx_dc_measurement_control_status::OFFSET / 4) else {
            return false;
        };
        *slot = word;
        PhyBasebandConfigOracleFe::host(&mut words).is_ok_and(|fe| {
            fe.read_tx_dc_measurement_control_status()
                .measurement_start()
        })
    }

    /// Told of `write`: a write of the word.
    pub fn written(&self, write: &Write) {
        if write.offset != offset!(tx_dc_measurement_control_status::OFFSET) {
            return;
        }
        if Self::started(write.word) && !Self::started(self.control.get()) {
            self.since_start.set(Some(0));
            self.measurements
                .set(self.measurements.get().saturating_add(1));
        }
        self.control.set(write.word);
    }

    /// The answer of `read` if it reads the word.
    pub fn answer(&self, read: &Read) -> Option<u32> {
        use tx_dc_measurement_control_status::{
            I_COMPARATOR_HIGH_START, I_COMPARATOR_HIGH_WIDTH, MEASUREMENT_READY_START,
            MEASUREMENT_READY_WIDTH, Q_COMPARATOR_HIGH_START, Q_COMPARATOR_HIGH_WIDTH,
        };
        if read.offset != offset!(tx_dc_measurement_control_status::OFFSET) {
            return None;
        }
        let since = self.since_start.get();
        let ready = match (self.script.ready, since) {
            (Measurement::After(reads), Some(since)) => since >= reads,
            (Measurement::StuckFrom(stuck), Some(_)) => self.measurements.get() <= stuck,
            (Measurement::After(_) | Measurement::StuckFrom(_), None) | (Measurement::Never, _) => {
                false
            }
        };
        self.since_start
            .set(since.map(|reads| reads.saturating_add(1)));
        let earlier = self.reads.get();
        self.reads.set(earlier.saturating_add(1));
        let word = if ready {
            U32::<MEASUREMENT_READY_WIDTH>::ONES
        } else {
            U32::<MEASUREMENT_READY_WIDTH>::ZERO
        }
        .place::<MEASUREMENT_READY_START>(read.written());
        let word = if self.script.i.at(earlier) {
            U32::<I_COMPARATOR_HIGH_WIDTH>::ONES
        } else {
            U32::<I_COMPARATOR_HIGH_WIDTH>::ZERO
        }
        .place::<I_COMPARATOR_HIGH_START>(word);
        Some(
            if self.script.q.at(earlier) {
                U32::<Q_COMPARATOR_HIGH_WIDTH>::ONES
            } else {
                U32::<Q_COMPARATOR_HIGH_WIDTH>::ZERO
            }
            .place::<Q_COMPARATOR_HIGH_START>(word),
        )
    }
}

/// A journal's `entries` but the reads of the first tone path's control
/// word, each with the index of the record's entry it stands for: a
/// comparison by the view (`compare_runs_by`) of two runs that read the
/// word in different places. Every write of the word stays, so a write
/// back of what a read found shows what was written between the two
/// places.
pub fn without_tone_word_reads<M: Copy>(entries: &[Entry<M>]) -> Vec<(EntryIndex, Entry<M>)> {
    use oer_soc_espressif_esp32s31_pac::fe::tone_path_0_control;
    entries
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, entry)| {
            !matches!(entry, Entry::Access(access)
                if access.region == regions::fe::REGION
                    && access.offset == offset!(tone_path_0_control::OFFSET)
                    && access.direction == Direction::Read)
        })
        .map(|(at, entry)| (EntryIndex::new(at), entry))
        .collect()
}
