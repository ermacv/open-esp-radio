//! What was done of the last request, in the memory that a reset keeps: nobody can ask while the
//! console is off USB, and a sleep that nothing ends is told by the next start.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use oer_hil_services_light_sleep::{Ended, Last, Record, Sleep};
use oer_portable_machine_mmio::write_volatile;
use oer_portable_memory_placement::retained::RetainedGuard;

oer_soc_espressif_family_contracts_layout::retained_static! {
    static RECORD: Words;
}

/// What tells a record from what another image, or none, left here.
const MARK: u32 = 0x6c73_6c73;

/// The record as the memory has it: every bit pattern is a value.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Words {
    mark: u32,
    asked: u32,
    begun: u32,
    ended: u32,
    woke: u32,
    refused: u32,
    /// Which of [`Ended`], and its word of causes.
    how: u32,
    causes: u32,
    shortest: u32,
    longest: u32,
    slow_hz: [u32; 2],
    wrong: u32,
    pll: u32,
    given: u32,
    alarms: u32,
    alarm_after: [u32; 2],
    times: [[u32; 3]; 3],
}

/// How many of each time there were, by the microsecond: a shelf for each of the three.
#[derive(Clone, Copy)]
pub struct Shelves([[u16; SHELF]; 3]);

const SHELF: usize = 2_048;

impl Shelves {
    pub const fn new() -> Self {
        Self([[0; SHELF]; 3])
    }

    pub fn empty(&mut self) {
        self.0.iter_mut().flatten().for_each(|count| *count = 0);
    }

    pub fn put(&mut self, times: [u32; 3]) {
        for (shelf, time) in self.0.iter_mut().zip(times) {
            let at = usize::try_from(time).unwrap_or(SHELF).min(SHELF - 1);
            if let Some(count) = shelf.get_mut(at) {
                *count = count.saturating_add(1);
            }
        }
    }

    pub fn told(&self) -> [[u32; 3]; 3] {
        self.0.each_ref().map(|shelf| {
            let all: u32 = shelf
                .iter()
                .fold(0, |all: u32, &count| all.saturating_add(count.into()));
            let at = |nth: u32| {
                let mut seen = 0_u32;
                let mut which = 0_u32;
                for &count in shelf {
                    seen = seen.saturating_add(count.into());
                    if seen > nth {
                        return which;
                    }
                    which = which.saturating_add(1);
                }
                u32::MAX
            };
            [at(0), at(all / 2), at(all.saturating_sub(1))]
        })
    }
}

/// From the console's ask for its clocks to the first question: [begun, took].
pub static CONSOLE: AtomicU32 = AtomicU32::new(0);

const WOKE: u32 = 1;
const REFUSED: u32 = 2;
const NO_OUTCOME: u32 = 3;
const NOT_ASKED: u32 = 4;

/// The record held by one request.
pub struct Kept(RetainedGuard<'static, Words>);

impl Kept {
    /// A new record; none while another has it, which none does.
    pub fn new(asked: Sleep) -> Option<Self> {
        let mut words = RECORD.try_lock()?;
        write_volatile(
            &mut *words,
            Words {
                mark: MARK,
                asked: asked.times.into(),
                begun: 0,
                ended: 0,
                woke: 0,
                refused: 0,
                how: 0,
                causes: 0,
                shortest: u32::MAX,
                longest: 0,
                slow_hz: [u32::MAX, 0],
                wrong: 0,
                pll: 0,
                given: 0,
                alarms: 0,
                alarm_after: [u32::MAX, 0],
                times: [[0; 3]; 3],
            },
        );
        Some(Self(words))
    }

    /// The slow clock had this rate ahead of a sleep, in hertz.
    pub fn measured(&mut self, rate: u32) {
        let words = &mut *self.0;
        let [least, most] = words.slow_hz;
        write_volatile(&mut words.slow_hz, [least.min(rate), most.max(rate)]);
    }

    /// Behind a sleep: the 480 MHz PLL calibrated in `pll`, and the system timer was given `given`, in microseconds.
    pub fn back(&mut self, pll: u32, given: u32) {
        write_volatile(&mut self.0.pll, pll);
        write_volatile(&mut self.0.given, given);
    }

    pub fn timed(&mut self, times: [[u32; 3]; 3]) {
        write_volatile(&mut self.0.times, times);
    }

    /// The alarm came `times`, the last time `after` microseconds behind the sleep's end.
    pub fn alarmed(&mut self, times: u32, after: u32) {
        let words = &mut *self.0;
        let alarms = words.alarms.saturating_add(times);
        write_volatile(&mut words.alarms, alarms);
        if times > 0 {
            let [least, most] = words.alarm_after;
            write_volatile(&mut words.alarm_after, [least.min(after), most.max(after)]);
        }
    }

    /// A sleep is asked for next.
    pub fn begins(&mut self) {
        let begun = self.0.begun.saturating_add(1);
        write_volatile(&mut self.0.begun, begun);
    }

    /// It ended so, after `steps` of the slow clock, and `wrong` words of the pattern were changed behind it.
    pub fn ended(&mut self, ended: Ended, steps: u32, wrong: u32) {
        let words = &mut *self.0;
        let wrong = words.wrong.saturating_add(wrong);
        write_volatile(&mut words.wrong, wrong);
        let (how, causes) = match ended {
            Ended::Woke(causes) => (WOKE, causes),
            Ended::Refused(causes) => (REFUSED, causes),
            Ended::NoOutcome => (NO_OUTCOME, 0),
            Ended::NotAsked => (NOT_ASKED, 0),
        };
        write_volatile(&mut words.how, how);
        write_volatile(&mut words.causes, causes);
        let more = |count: u32| count.saturating_add(1);
        match ended {
            Ended::Woke(_) => {
                let (least, most) = (words.shortest.min(steps), words.longest.max(steps));
                let woke = more(words.woke);
                write_volatile(&mut words.woke, woke);
                write_volatile(&mut words.shortest, least);
                write_volatile(&mut words.longest, most);
            }
            Ended::Refused(_) => {
                let refused = more(words.refused);
                write_volatile(&mut words.refused, refused);
            }
            Ended::NoOutcome | Ended::NotAsked => {}
        }
        let ended = more(words.ended);
        write_volatile(&mut words.ended, ended);
    }
}

/// The record of the last request, of this start or one before.
pub fn last() -> Record {
    let words = RECORD
        .try_lock()
        .map(|words| *words)
        .filter(|words| words.mark == MARK);
    let count = |word: u32| u16::try_from(word).unwrap_or(u16::MAX);
    Record {
        last: words.map(|words| Last {
            asked: count(words.asked),
            begun: count(words.begun),
            ended: count(words.ended),
            woke: count(words.woke),
            refused: count(words.refused),
            outcome: match words.how {
                WOKE => Some(Ended::Woke(words.causes)),
                REFUSED => Some(Ended::Refused(words.causes)),
                NO_OUTCOME => Some(Ended::NoOutcome),
                NOT_ASKED => Some(Ended::NotAsked),
                _ => None,
            },
            shortest: words.shortest,
            longest: words.longest,
            slow_hz: (words.slow_hz != [u32::MAX, 0]).then_some(words.slow_hz),
            wrong: words.wrong,
            pll_us: words.pll,
            given_us: words.given,
            alarms: count(words.alarms),
            alarm_after_us: (words.alarms > 0).then_some(words.alarm_after),
            woke_us: words.times[0],
            memory_us: words.times[1],
            all_us: words.times[2],
            console_us: CONSOLE.load(SeqCst),
        }),
    }
}
