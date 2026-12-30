//! The TX DC measurement as a device model for the journal of register
//! accesses: told of the writes of its control and status word, it counts
//! the measurements its start begins, and answers its ready flag and its I
//! and Q comparators as the run scripts them. The word's other fields read
//! as written.

use core::cell::Cell;

use oer_ip_espressif_fe_block::registers::{Baseband, SIZE, tx_dc_measurement_control_status};
use oer_portable_machine_model::{BlockWords, Read, Write, offset};

use crate::pbus::Pbus;
use oer_ip_espressif_fe_block::registers::pbus_command::{Path as PbusPath, Selector};

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = SIZE / 4;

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
#[derive(Clone, Copy, Debug)]
pub enum Comparator {
    /// Always high or always low.
    Constant(bool),
    /// High at the read that follows `n` reads while `n` modulo `every`
    /// lies in `from..until`: a comparator that moves with the reads.
    Cycling { every: u32, from: u32, until: u32 },
    /// High where the codes PBUS last forced at the first paths of DCO A and DCO B say so (none
    /// forced: 0), and low before the first measurement: a residual offset that the codes cancel.
    OfDcos(fn([u16; 2]) -> bool),
}

impl Comparator {
    /// The comparator at the read that follows `earlier` ones, `codes` forced; none before the first measurement.
    fn at(self, earlier: u32, codes: Option<[u16; 2]>) -> bool {
        match self {
            Self::Constant(high) => high,
            Self::OfDcos(high) => codes.is_some_and(high),
            Self::Cycling { every, from, until } => earlier
                .checked_rem(every)
                .is_some_and(|phase| (from..until).contains(&phase)),
        }
    }
}

/// How a run scripts the TX DC measurement.
#[derive(Clone, Copy, Debug)]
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
/// SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL (the enable set, the start cleared then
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
        Baseband::host(&mut words).is_ok_and(|fe| {
            fe.read_tx_dc_measurement_control_status()
                .measurement_start()
        })
    }

    /// Told of `write`: a write of the word. A start is the bit's rise over what the word held.
    pub fn written(&self, write: &Write) {
        if write.offset != offset!(tx_dc_measurement_control_status::OFFSET) {
            return;
        }
        if Self::started(write.word) && !Self::started(write.before) {
            self.since_start.set(Some(0));
            self.measurements
                .set(self.measurements.get().saturating_add(1));
        }
        self.control.set(write.word);
    }

    /// `read` comes: what the device holds then in a word of its own is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read, pbus: &Pbus) {
        if let Some((said, word)) = self.found(read, pbus) {
            block.put(read.offset, said, word);
        }
    }

    /// The word `read` finds if it is the measurement's.
    fn found(&self, read: &Read, pbus: &Pbus) -> Option<(u32, u32)> {
        use tx_dc_measurement_control_status::{
            I_COMPARATOR_HIGH_MASK as I, MEASUREMENT_READY_MASK as READY,
            Q_COMPARATOR_HIGH_MASK as Q,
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
        let codes = since.map(|_| {
            [Selector::DcoA, Selector::DcoB]
                .map(|selector| pbus.forced(selector, PbusPath::First).unwrap_or(0))
        });
        let when = |condition: bool, mask: u32| if condition { mask } else { 0 };
        Some((
            READY | I | Q,
            when(ready, READY)
                | when(self.script.i.at(earlier, codes), I)
                | when(self.script.q.at(earlier, codes), Q),
        ))
    }
}
