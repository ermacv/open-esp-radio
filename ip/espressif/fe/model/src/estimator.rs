//! The DC/IQ estimator as a device model for the journal of register
//! accesses: told of the writes of its control word, it holds its enables
//! and the counts its answers need, and answers its ready status, its
//! activity indication, its three DC accumulators and its four
//! signal-power words as the run scripts them. Every other word reads as
//! written.

use core::cell::Cell;

use oer_ip_espressif_fe_block::registers::{
    self as fe, correlation_0, correlation_1, correlation_2, correlation_3, dc_i_accumulator,
    dc_q_accumulator, estimator_control, estimator_ready_status, power_accumulator,
    word_08d0_opaque,
};
use oer_portable_machine_model::{BlockWords, Read, Write, offset};

use crate::pbus::Pbus;
use oer_ip_espressif_fe_block::registers::pbus_command::{Path as PbusPath, Selector};

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = oer_ip_espressif_fe_block::registers::SIZE / 4;

/// When the ready status reads ready (made up for a test: the device gives
/// no count of its own).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    /// From the read that follows this many reads since the control word's
    /// last write (none written: since the run's beginning).
    After(u32),
    /// Never: every read finds the estimator busy.
    Never,
    /// For the run's first this many reads, then never: with each estimate
    /// ready at its first read, the first this many estimates.
    For(u32),
}

/// When the activity indication reads active (made up for a test).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Activity {
    /// For the run's first this many reads of it.
    First(u32),
    /// From the estimate this many estimates (reads of the I accumulator)
    /// into the run on.
    FromEstimate(u32),
}

/// What the I, Q and power accumulators read (made up for a test: a
/// receiver's offset and power).
#[derive(Clone, Copy, Debug)]
pub enum Accumulators {
    /// The same at every estimate.
    Constant([i32; 3]),
    /// `before` at each word's reads before its read `from`, counted from
    /// 0, and `after` from it on.
    Changing {
        before: [i32; 3],
        from: u32,
        after: [i32; 3],
    },
    /// `raised` while the BB group's second path (its level) holds a value
    /// other than 0, `level_0` while it holds 0 or nothing.
    ByLevel { level_0: [i32; 3], raised: [i32; 3] },
    /// A receiver whose offset the DCO codes cancel: the I and Q
    /// accumulators the codes the DCO's second paths hold less `second`,
    /// and, while the level holds a value other than 0, the codes its first
    /// paths hold less `first`, each code `scale` in the accumulators; the
    /// power accumulator `power`.
    ByCodes {
        first: [u16; 2],
        second: [u16; 2],
        scale: i32,
        power: i32,
    },
    /// By the codes PBUS last forced at the two DCOs, whatever the level (none forced: 0).
    OfDcos(fn(DcoCodes) -> [i32; 3]),
}

/// The codes of DCO A and DCO B, those of the first paths and those of the second.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DcoCodes {
    pub first: [u16; 2],
    pub second: [u16; 2],
}

/// What the four signal-power words read (made up for a test). A
/// measurement is a read of each word, counted by the word's own reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Signal {
    /// The same words at every measurement, in the order sum of I,
    /// difference of I, difference of Q, sum of Q.
    Constant([i32; 4]),
    /// The first words at two measurements, the second at the next two,
    /// and so on in turn.
    InPairs([i32; 4], [i32; 4]),
    /// The `low` words at `count` measurements from the measurement `from`
    /// on, counted from 0, and `words` at every other.
    Dip {
        words: [i32; 4],
        low: [i32; 4],
        from: u32,
        count: u32,
    },
}

impl Signal {
    /// The words of the measurement that follows `earlier` ones.
    const fn at(self, earlier: u32) -> [i32; 4] {
        match self {
            Self::Constant(words) => words,
            Self::InPairs(first, second) => {
                if (earlier / 2).is_multiple_of(2) {
                    first
                } else {
                    second
                }
            }
            Self::Dip {
                words,
                low,
                from,
                count,
            } => {
                if let Some(since) = earlier.checked_sub(from)
                    && since < count
                {
                    low
                } else {
                    words
                }
            }
        }
    }
}

/// How a run scripts the estimator.
#[derive(Clone, Copy, Debug)]
pub struct EstimatorScript {
    /// When the ready status reads ready.
    pub ready: Readiness,
    /// What the status's low half reads beside the ready bit. No source says what it holds, so a run
    /// says it.
    pub beside: u16,
    /// When the activity indication reads active.
    pub activity: Activity,
    /// What the accumulators read.
    pub accumulators: Accumulators,
    /// What the signal-power words read.
    pub signal: Signal,
}

impl EstimatorScript {
    /// Ready at its first read, never active, every word zero.
    pub const QUIET: Self = Self {
        ready: Readiness::After(0),
        beside: 0,
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0; 3]),
        signal: Signal::Constant([0; 4]),
    };
}

/// The DC/IQ estimator.
///
/// - A write of the control word holds its enables; the reads of the ready
///   status count from it.
/// - The ready status, the activity indication, the accumulators and the
///   signal-power words read as the script says; each is read-only, and
///   its answer is placed by the generated mask over the word as written.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable`: the enables,
/// the ready poll with the activity read while not ready; `phy_dc_iq_est`:
/// the three accumulators; `phy_rxiq_get_mis`, `phy_get_rx_sig_pwr`: the
/// four signal words), BLOB_LIBPHY_PHY_CHECK_RX_SAT (the activity pair).
#[derive(Debug)]
pub struct Estimator {
    script: EstimatorScript,
    /// The control word as last written.
    control: Cell<u32>,
    /// The reads of the ready status since the control word's last write;
    /// none before its first.
    since_control: Cell<Option<u32>>,
    /// The reads of the ready status.
    ready_reads: Cell<u32>,
    /// The reads of the activity indication.
    activity_reads: Cell<u32>,
    /// The estimates: the reads of the I accumulator.
    estimates: Cell<u32>,
    /// The measurements: the reads of the sum of I.
    measurements: Cell<u32>,
    /// The reads of each accumulator and signal word: a script's answer at
    /// a word's read follows them.
    reads: AnsweredReads,
}

/// The reads of each [`Answered`] word, one cell a word.
#[derive(Debug)]
struct AnsweredReads {
    dc_i: Cell<u32>,
    dc_q: Cell<u32>,
    power: Cell<u32>,
    first: Cell<u32>,
    second: Cell<u32>,
    third: Cell<u32>,
    fourth: Cell<u32>,
}

/// The words whose reads the estimator counts, each its own count.
#[derive(Clone, Copy)]
enum Answered {
    DcI,
    DcQ,
    Power,
    Correlation0,
    Correlation1,
    Correlation2,
    Correlation3,
}

impl Estimator {
    /// The estimator as `script` says, its enables off.
    pub const fn new(script: EstimatorScript) -> Self {
        Self {
            script,
            control: Cell::new(0),
            since_control: Cell::new(None),
            ready_reads: Cell::new(0),
            activity_reads: Cell::new(0),
            estimates: Cell::new(0),
            measurements: Cell::new(0),
            reads: AnsweredReads {
                dc_i: Cell::new(0),
                dc_q: Cell::new(0),
                power: Cell::new(0),
                first: Cell::new(0),
                second: Cell::new(0),
                third: Cell::new(0),
                fourth: Cell::new(0),
            },
        }
    }

    /// The reads of `word` before this one; counts this one.
    fn earlier(&self, word: Answered) -> u32 {
        let reads = &self.reads;
        let count = match word {
            Answered::DcI => &reads.dc_i,
            Answered::DcQ => &reads.dc_q,
            Answered::Power => &reads.power,
            Answered::Correlation0 => &reads.first,
            Answered::Correlation1 => &reads.second,
            Answered::Correlation2 => &reads.third,
            Answered::Correlation3 => &reads.fourth,
        };
        let earlier = count.get();
        count.set(earlier.saturating_add(1));
        earlier
    }

    /// The start's and the measurement's enables, as the control word was
    /// last written.
    pub fn enables(&self) -> (bool, bool) {
        use estimator_control::{EstimatorEnable, MeasurementStart};
        let mut words = [0; FE_WORDS];
        let Some(word) = words.get_mut(estimator_control::OFFSET / 4) else {
            return (false, false);
        };
        *word = self.control.get();
        let Ok(estimator) = fe::Estimator::host(&mut words) else {
            return (false, false);
        };
        let control = estimator.read_estimator_control();
        (
            matches!(control.estimator_enable(), EstimatorEnable::Enabled),
            matches!(control.measurement_start(), MeasurementStart::Started),
        )
    }

    /// The reads of the ready status.
    pub fn ready_reads(&self) -> u32 {
        self.ready_reads.get()
    }

    /// The reads of the activity indication.
    pub fn activity_reads(&self) -> u32 {
        self.activity_reads.get()
    }

    /// The estimates read: the reads of the I accumulator.
    pub fn estimates(&self) -> u32 {
        self.estimates.get()
    }

    /// The signal-power measurements read: the reads of the sum of I.
    pub fn measurements(&self) -> u32 {
        self.measurements.get()
    }

    /// Told of `write`: a write of the control word.
    pub fn written(&self, write: &Write) {
        if write.offset.get() / 4 == offset!(estimator_control::OFFSET).get() / 4 {
            self.control.set(write.word);
            self.since_control.set(Some(0));
        }
    }

    /// `read` comes: what the device holds then in a word of its own is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read, pbus: &Pbus) {
        if let Some((said, word)) = self.found(read, pbus) {
            block.put(read.offset, said, word);
        }
    }

    /// The word `read` finds if it is one of the estimator's, the DCO codes and the level taken from
    /// `pbus`.
    fn found(&self, read: &Read, pbus: &Pbus) -> Option<(u32, u32)> {
        let bump = |cell: &Cell<u32>| cell.set(cell.get().saturating_add(1));
        let word = |value: i32| Some((u32::MAX, value.cast_unsigned()));
        let signal = |word: Answered, at: fn([i32; 4]) -> i32| {
            let value = at(self.script.signal.at(self.earlier(word)));
            Some((u32::MAX, value.cast_unsigned()))
        };
        match read.offset {
            at if at == offset!(estimator_ready_status::OFFSET) => {
                let earlier = self.ready_reads.get();
                let ready = match self.script.ready {
                    // Nothing was started, so nothing becomes ready.
                    Readiness::After(reads) => {
                        self.since_control.get().is_some_and(|since| since >= reads)
                    }
                    Readiness::Never => false,
                    Readiness::For(reads) => earlier < reads,
                };
                self.since_control.set(
                    self.since_control
                        .get()
                        .map(|reads| reads.saturating_add(1)),
                );
                bump(&self.ready_reads);
                use estimator_ready_status::{BITS_0_15_OPAQUE_MASK, READY_MASK};
                Some((
                    READY_MASK | BITS_0_15_OPAQUE_MASK,
                    if ready { READY_MASK } else { 0 } | u32::from(self.script.beside),
                ))
            }
            at if at == offset!(word_08d0_opaque::OFFSET) => {
                let active = match self.script.activity {
                    Activity::First(reads) => self.activity_reads.get() < reads,
                    Activity::FromEstimate(estimate) => self.estimates.get() >= estimate,
                };
                bump(&self.activity_reads);
                use word_08d0_opaque::BITS_20_21_OPAQUE_MASK as ACTIVE;
                Some((ACTIVE, if active { ACTIVE } else { 0 }))
            }
            at if at == offset!(dc_i_accumulator::OFFSET) => {
                bump(&self.estimates);
                word(self.accumulators(self.earlier(Answered::DcI), pbus)[0])
            }
            at if at == offset!(dc_q_accumulator::OFFSET) => {
                word(self.accumulators(self.earlier(Answered::DcQ), pbus)[1])
            }
            at if at == offset!(power_accumulator::OFFSET) => {
                word(self.accumulators(self.earlier(Answered::Power), pbus)[2])
            }
            at if at == offset!(correlation_0::OFFSET) => {
                bump(&self.measurements);
                signal(Answered::Correlation0, |[first, ..]| first)
            }
            at if at == offset!(correlation_1::OFFSET) => {
                signal(Answered::Correlation1, |[_, second, ..]| second)
            }
            at if at == offset!(correlation_2::OFFSET) => {
                signal(Answered::Correlation2, |[_, _, third, _]| third)
            }
            at if at == offset!(correlation_3::OFFSET) => {
                signal(Answered::Correlation3, |[.., fourth]| fourth)
            }
            _ => None,
        }
    }

    /// The accumulators at a word's read that follows `earlier` ones.
    fn accumulators(&self, earlier: u32, pbus: &Pbus) -> [i32; 3] {
        let level = || {
            pbus.forced(Selector::Bb, PbusPath::Second)
                .is_some_and(|level| level != 0)
        };
        match self.script.accumulators {
            Accumulators::Constant(dc) => dc,
            Accumulators::Changing {
                before,
                from,
                after,
            } => {
                if earlier < from {
                    before
                } else {
                    after
                }
            }
            Accumulators::ByLevel { level_0, raised } => {
                if level() {
                    raised
                } else {
                    level_0
                }
            }
            Accumulators::OfDcos(offset) => {
                let codes = |path: PbusPath| {
                    [Selector::DcoA, Selector::DcoB]
                        .map(|selector| pbus.forced(selector, path).unwrap_or(0))
                };
                offset(DcoCodes {
                    first: codes(PbusPath::First),
                    second: codes(PbusPath::Second),
                })
            }
            Accumulators::ByCodes {
                first,
                second,
                scale,
                power,
            } => {
                let side = |selector: Selector, cancel: [u16; 2], side: usize| {
                    let offset = |path: PbusPath, cancel: u16| {
                        pbus.forced(selector, path)
                            .map_or(0, |code| i32::from(code).wrapping_sub(i32::from(cancel)))
                    };
                    let mut codes =
                        offset(PbusPath::Second, second.get(side).copied().unwrap_or(0));
                    if level() {
                        codes = codes.wrapping_add(offset(
                            PbusPath::First,
                            cancel.get(side).copied().unwrap_or(0),
                        ));
                    }
                    codes.wrapping_mul(scale)
                };
                [
                    side(Selector::DcoA, first, 0),
                    side(Selector::DcoB, first, 1),
                    power,
                ]
            }
        }
    }
}
