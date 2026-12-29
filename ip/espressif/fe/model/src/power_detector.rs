//! The power detector's SAR as a device model for the journal of register
//! accesses: told of the writes of the power detector's control word, it
//! counts the conversions its trigger starts, and answers its ready status
//! and its sample as the run scripts them. Every other word reads as
//! written.

use core::cell::Cell;

use oer_ip_espressif_fe_block::registers::{
    Baseband, SIZE, power_detector_control, power_detector_sar_control_status,
    power_detector_sar_result, power_detector_sar_result_1, power_detector_sar_result_2,
    power_detector_sar_result_3,
};
use oer_portable_machine_model::{BlockWords, Read, Write, offset};
use oer_portable_values_address_space::Offset;

use crate::pbus::Pbus;
use oer_ip_espressif_fe_block::registers::pbus_command::{Path as PbusPath, Selector};

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = SIZE / 4;

/// The three words behind the sample's, which the ROM copies and reads nothing of. SOURCE(esp32s31):
/// ROM_REV0_PHY_POWER_DETECTOR (`phy_read_sar_dout`).
const OTHER_RESULTS: [Offset; 3] = [
    offset!(power_detector_sar_result_1::OFFSET),
    offset!(power_detector_sar_result_2::OFFSET),
    offset!(power_detector_sar_result_3::OFFSET),
];

/// When a conversion reads ready, counted in reads of the ready status
/// since the trigger that started it (made up for a test: how long a
/// conversion takes is the stand's).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conversion {
    /// From the read that follows this many reads since the trigger; none
    /// started: never.
    After(u32),
    /// At its first read for the conversions before this one, counted from
    /// 0, and never from it on.
    StuckFrom(u32),
    /// Never: every read finds the conversion busy.
    Never,
}

/// What the SAR's sample reads, by the reads of it before (made up for a
/// test: a tone's power as the detector measures it). Both lanes of all four result words hold it:
/// what they hold of their own no source says, and nothing reads them but to copy.
#[derive(Clone, Copy, Debug)]
pub enum Samples {
    /// The same at every read.
    Constant(u16),
    /// `base` and, at the read that follows `n` reads, `n` times `step`
    /// modulo `period` above it: a sample that moves with each read.
    Cycling { base: u16, step: u32, period: u32 },
    /// The list's sample at the read that follows as many reads as its
    /// place, its last past its end; an empty list reads zero.
    Listed(&'static [u16]),
    /// The power of the codes PBUS last forced at the second paths of DCO
    /// A and DCO B (none forced: 0): a residual offset the tone carries.
    OfDcos(fn([u16; 2]) -> u16),
}

impl Samples {
    /// The sample of the read that follows `earlier` ones, over `pbus`.
    fn at(self, earlier: u32, pbus: &Pbus) -> u16 {
        match self {
            Self::OfDcos(power) => {
                let code = |selector| pbus.forced(selector, PbusPath::Second).unwrap_or(0);
                power([code(Selector::DcoA), code(Selector::DcoB)])
            }
            Self::Constant(sample) => sample,
            Self::Cycling { base, step, period } => {
                let above = earlier.wrapping_mul(step).checked_rem(period).unwrap_or(0);
                base.wrapping_add(u16::try_from(above).unwrap_or(u16::MAX))
            }
            Self::Listed(list) => usize::try_from(earlier)
                .ok()
                .and_then(|place| list.get(place))
                .or(list.last())
                .copied()
                .unwrap_or(0),
        }
    }
}

/// How a run scripts the SAR.
#[derive(Clone, Copy, Debug)]
pub struct SarScript {
    /// When a conversion reads ready.
    pub ready: Conversion,
    /// What the sample reads.
    pub samples: Samples,
}

impl SarScript {
    /// Each conversion ready at its first read, every sample zero.
    pub const QUIET: Self = Self {
        ready: Conversion::After(0),
        samples: Samples::Constant(0),
    };
}

/// The power detector's SAR.
///
/// - A write of the control word whose trigger rises (set where the word
///   as last written held it clear) starts a conversion; the reads of the
///   ready status count from it.
/// - The ready status's field reads all set when the conversion is ready
///   and clear otherwise, the sample's field as the script says; each is
///   read-only, placed by its generated mask over the word as written.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_tone_start`: the
/// trigger cleared then set, the ready field compared with 7;
/// `phy_get_tone_sar_dout_`: the sample's field).
#[derive(Debug)]
pub struct Sar {
    script: SarScript,
    /// The control word as last written.
    control: Cell<u32>,
    /// The reads of the ready status since the last conversion started;
    /// none before the first.
    since_trigger: Cell<Option<u32>>,
    /// The conversions started.
    conversions: Cell<u32>,
    /// The reads of the sample.
    samples: Cell<u32>,
}

impl Sar {
    /// The SAR as `script` says, no conversion started.
    pub const fn new(script: SarScript) -> Self {
        Self {
            script,
            control: Cell::new(0),
            since_trigger: Cell::new(None),
            conversions: Cell::new(0),
            samples: Cell::new(0),
        }
    }

    /// The conversions started.
    pub fn conversions(&self) -> u32 {
        self.conversions.get()
    }

    /// The reads of the sample.
    pub fn samples(&self) -> u32 {
        self.samples.get()
    }

    /// Whether the control word `word` holds the trigger set.
    fn triggered(word: u32) -> bool {
        let mut words = [0; FE_WORDS];
        let Some(slot) = words.get_mut(power_detector_control::OFFSET / 4) else {
            return false;
        };
        *slot = word;
        Baseband::host(&mut words).is_ok_and(|fe| fe.read_power_detector_control().sar_trigger())
    }

    /// Told of `write`: a write of the control word.
    pub fn written(&self, write: &Write) {
        if write.offset != offset!(power_detector_control::OFFSET) {
            return;
        }
        if Self::triggered(write.word) && !Self::triggered(self.control.get()) {
            self.since_trigger.set(Some(0));
            self.conversions
                .set(self.conversions.get().saturating_add(1));
        }
        self.control.set(write.word);
    }

    /// `read` comes: what the device holds then in a word of its own is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read, pbus: &Pbus) {
        if let Some((said, word)) = self.found(read, pbus) {
            block.put(read.offset, said, word);
        }
    }

    /// The two lanes of a result word as the read behind `earlier` ones of the sample finds them: the
    /// script's sample in each.
    fn lanes(&self, earlier: u32, pbus: &Pbus) -> (u32, u32) {
        use power_detector_sar_result::{
            SAR_SAMPLE_LOW_MASK, SAR_SAMPLE_LOW_START, SAR_SAMPLE_MASK, SAR_SAMPLE_START,
        };
        let sample = u32::from(self.script.samples.at(earlier, pbus));
        (
            SAR_SAMPLE_MASK | SAR_SAMPLE_LOW_MASK,
            (sample << SAR_SAMPLE_START) & SAR_SAMPLE_MASK
                | (sample << SAR_SAMPLE_LOW_START) & SAR_SAMPLE_LOW_MASK,
        )
    }

    /// The word `read` finds if it is the ready status or the sample.
    fn found(&self, read: &Read, pbus: &Pbus) -> Option<(u32, u32)> {
        match read.offset {
            at if at == offset!(power_detector_sar_control_status::OFFSET) => {
                let since = self.since_trigger.get();
                let ready = match (self.script.ready, since) {
                    (Conversion::After(reads), Some(since)) => since >= reads,
                    (Conversion::StuckFrom(stuck), Some(_)) => self.conversions.get() <= stuck,
                    (Conversion::After(_) | Conversion::StuckFrom(_), None)
                    | (Conversion::Never, _) => false,
                };
                self.since_trigger
                    .set(since.map(|reads| reads.saturating_add(1)));
                use power_detector_sar_control_status::SAR_READY_MASK;
                Some((SAR_READY_MASK, if ready { SAR_READY_MASK } else { 0 }))
            }
            at if at == offset!(power_detector_sar_result::OFFSET) => {
                let earlier = self.samples.get();
                self.samples.set(earlier.saturating_add(1));
                Some(self.lanes(earlier, pbus))
            }
            at if OTHER_RESULTS.contains(&at) => Some(self.lanes(self.samples.get(), pbus)),
            _ => None,
        }
    }
}
