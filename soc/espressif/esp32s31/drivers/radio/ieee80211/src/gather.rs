//! A measure: when a round takes the units that are down. It asks for no fact of the chip and does not
//! say who serves the ring: it is told of units as they come down, by whoever sends them.

use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_portable_time_values::{Duration, Instant};

/// What a unit that is of no aggregate does to a wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lone {
    /// It ends it.
    Ends,
    /// It waits as the others.
    Waits,
}

/// How long units may wait for others.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    /// So many end the wait.
    pub units: usize,
    /// So does this age of the first.
    pub age: Duration,
    /// And so may one of no aggregate.
    pub lone: Lone,
    /// A landing that ends no wait is answered in the wait itself.
    pub cheap: bool,
    /// Instead of all that: a round that took units closes the cause of a landing for so long.
    pub pause: Option<Duration>,
}

/// The cause of a landing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    Open,
    /// Closed by a round: the pause begins at the next look.
    Fresh,
    /// Closed until then.
    Until(Instant),
}

/// What a look does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Looks {
    /// By what the handler said.
    AsSaid,
    /// It goes over the ring, whatever was said.
    Anyway,
    /// It leaves the ring alone.
    Not,
}

/// What ended the waits, and what was seen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    pub rounds: u32,
    pub units: u32,
    pub most_a_round: u32,
    pub most_landed: u32,
    pub most_down: u32,
    pub most_staged: u32,
    /// Behind a silence, by the number, by the age, by a lone unit, beside other work; the last by
    /// no rule.
    pub by: [u32; 6],
    pub offered: u32,
    /// Cycles from a unit's landing to its loan to the network, in 64s.
    pub waited: u32,
    pub longest: u32,
    /// The ring's service, the staging and the look at the facts, the first of all in it: the
    /// instructions and the cycles, in 64s, and how often.
    pub steps: [[u32; 3]; 4],
    /// Microseconds from a unit's PPDU's begin to its loan, of all, and the most.
    pub age: [u32; 2],
}

/// When a step began.
#[inline(always)]
pub fn begins() -> (u32, u32) {
    (
        oer_portable_machine_riscv::instret32(),
        oer_portable_machine_riscv::cycle32().count(),
    )
}

impl Counts {
    /// The step `at` ended.
    #[inline(always)]
    pub fn ends(&mut self, at: usize, (ran, cycles): (u32, u32)) {
        let (now, cycle) = begins();
        if let Some([of, took, often]) = self.steps.get_mut(at) {
            *of = of.wrapping_add(now.wrapping_sub(ran));
            *took = took.wrapping_add(cycle.wrapping_sub(cycles));
            *often = often.wrapping_add(1);
        }
    }
}

/// Why a round goes: an index of [`Counts::by`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Why {
    Silence = 0,
    Number = 1,
    Age = 2,
    Lone = 3,
    Beside = 4,
    NoRule = 5,
}

/// The units that wait now.
#[derive(Clone, Copy)]
struct Waiting {
    /// When the first came down.
    since: Instant,
    /// It needs no more.
    now: Option<Why>,
    /// Some are of an aggregate.
    streams: bool,
}

pub struct Gather {
    rule: Option<Rule>,
    waiting: Option<Waiting>,
    /// When the last round that had units of an aggregate was.
    last: Option<Instant>,
    /// The answer was to wait: until then.
    until: Option<Instant>,
    /// The cause of a landing.
    pub cause: Cause,
    /// What the handler said and no look answered.
    pub kept: MacInterruptSeenSet,
    /// When the round opened.
    pub at: Option<Instant>,
    pub counts: Counts,
}

impl Gather {
    pub const fn new() -> Self {
        Self {
            rule: None,
            waiting: None,
            last: None,
            until: None,
            cause: Cause::Open,
            kept: MacInterruptSeenSet::EMPTY,
            at: None,
            counts: Counts {
                rounds: 0,
                units: 0,
                most_a_round: 0,
                most_landed: 0,
                most_down: 0,
                most_staged: 0,
                by: [0; 6],
                offered: 0,
                waited: 0,
                longest: 0,
                steps: [[0; 3]; 4],
                age: [0; 2],
            },
        }
    }

    /// Go by `rule` from now on; what was counted.
    pub fn go_by(&mut self, rule: Option<Rule>) -> Counts {
        self.rule = rule;
        core::mem::take(&mut self.counts)
    }

    /// Whether a landing is answered in the wait.
    pub fn cheap(&self) -> bool {
        self.rule.is_some_and(|rule| rule.cheap)
    }

    /// What a look does at `now`, beside other work.
    pub fn looks(&mut self, now: Instant, beside: bool) -> Looks {
        let pause = self.rule.and_then(|rule| rule.pause);
        if self.cause == Cause::Fresh {
            self.cause = Cause::Until(now.saturating_add(pause.unwrap_or(Duration::ZERO)));
        }
        match self.cause {
            Cause::Open | Cause::Fresh => Looks::AsSaid,
            Cause::Until(until) if until <= now || beside => Looks::Anyway,
            Cause::Until(_) => Looks::Not,
        }
    }

    /// Whether the cause opens: a pause is over and nothing lies in the ring.
    pub fn opens(&mut self, now: Instant, works: bool) -> bool {
        let over = matches!(self.cause, Cause::Until(until) if until <= now) && !works;
        if over {
            self.cause = Cause::Open;
        }
        over
    }

    /// A round that took units or none is over: whether the cause is to be closed or opened.
    pub fn closes(&mut self, units: usize) -> Option<bool> {
        let pauses = self.rule.is_some_and(|rule| rule.pause.is_some());
        match (pauses && units > 0, self.cause) {
            (true, Cause::Open) => {
                self.cause = Cause::Fresh;
                Some(true)
            }
            (true, _) => {
                self.cause = Cause::Fresh;
                None
            }
            (false, Cause::Open) => None,
            (false, _) if pauses => None,
            (false, _) => {
                self.cause = Cause::Open;
                Some(false)
            }
        }
    }

    /// Whether a unit is asked what it is of.
    pub fn asks(&self) -> bool {
        self.rule
            .is_some_and(|rule| rule.lone == Lone::Ends && rule.pause.is_none())
    }

    /// A unit came down, of an aggregate or not.
    pub fn came(&mut self, now: Instant, streams: bool) {
        let Some(rule) = self.rule else {
            return;
        };
        let last = self.last;
        let waiting = self.waiting.get_or_insert_with(|| {
            let behind = last.is_none_or(|last| now.saturating_duration_since(last) > rule.age);
            Waiting {
                since: now,
                now: behind.then_some(Why::Silence),
                streams: false,
            }
        });
        waiting.streams |= streams;
        if !streams && waiting.now.is_none() {
            waiting.now = Some(Why::Lone);
        }
    }

    /// Whether a round takes the `units` that are down: beside other work it does.
    pub fn goes(&mut self, now: Instant, units: usize, beside: bool) -> bool {
        self.until = None;
        if units == 0 {
            self.waiting = None;
            return false;
        }
        let (Some(rule), Some(waiting)) = (self.rule, &self.waiting) else {
            return true;
        };
        if rule.pause.is_some() {
            return true;
        }
        let until = waiting.since.saturating_add(rule.age);
        let why = waiting
            .now
            .or((units >= rule.units).then_some(Why::Number))
            .or((until <= now).then_some(Why::Age))
            .or(beside.then_some(Why::Beside));
        if let (Some(why), Some(waiting)) = (why, &mut self.waiting) {
            waiting.now = Some(why);
            return true;
        }
        self.until = Some(until);
        false
    }

    /// When a round is due without another word.
    pub const fn until(&self) -> Option<Instant> {
        match self.cause {
            Cause::Until(until) => Some(until),
            Cause::Open | Cause::Fresh => self.until,
        }
    }

    /// A round takes `units`.
    pub fn served(&mut self, now: Instant, units: usize) {
        self.until = None;
        let Some(count) = u32::try_from(units).ok().filter(|units| *units > 0) else {
            return;
        };
        let was = self.waiting.take();
        let why = match (self.rule, was) {
            (Some(_), Some(waiting)) => waiting.now.unwrap_or(Why::Beside),
            _ => Why::NoRule,
        };
        if was.is_some_and(|waiting| waiting.streams) {
            self.last = Some(now);
        }
        let counts = &mut self.counts;
        if let Some(by) = counts.by.get_mut(why as usize) {
            *by = by.wrapping_add(1);
        }
        counts.rounds = counts.rounds.wrapping_add(1);
        counts.units = counts.units.wrapping_add(count);
        counts.most_a_round = counts.most_a_round.max(count);
    }

    /// `units` were found landed at one look, and `down` wait now.
    pub fn saw(&mut self, units: usize, down: usize) {
        let of = |units: usize| u32::try_from(units).unwrap_or(u32::MAX);
        self.counts.most_landed = self.counts.most_landed.max(of(units));
        self.counts.most_down = self.counts.most_down.max(of(down));
    }

    /// A unit went to the network so many cycles behind its landing.
    pub fn offered(&mut self, cycles: u32) {
        self.counts.offered = self.counts.offered.wrapping_add(1);
        self.counts.waited = self.counts.waited.wrapping_add(cycles / 64);
        self.counts.longest = self.counts.longest.max(cycles);
    }
}
