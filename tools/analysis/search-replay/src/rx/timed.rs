//! The receive search read by time against a bursty sender (oer-notes
//! `tasks/673`, the record `t674-pulsed` of `tasks/674`): each attempt
//! placed on the sender's scale, on a burst or in silence, what a short
//! reading at a telling gain would have said, and what the bursts cost.
//!
//! The record is the receiver's scan journals in their words, a pass each,
//! the sender's turns, and both boards' clocks read against the host's
//! before and after. A journal's words come in pairs: the kind in bits 7:0
//! of the first. 3 `rx_search` (bank 15:8, 0 shared and 1 Wi-Fi; index
//! 23:16; radio stage bit 24), 4 `rx_codes`, 5 `rx_attempt` (power 31:16;
//! the second word I 15:0 and Q 31:16, signed), then for the same attempt
//! 7 (activity 31:16, the second word the attempt's cycles from enable to
//! ready), 9 (the second word the samples read) and 10 (the second word the
//! attempt's end on the receiver's clock, µs, its low 32 bits); 6 `rx_end`
//! (converged bit 8). Other kinds are read past. The sender's turn is two
//! words: 11 with bit 8 for on, and its time on the sender's clock, µs, low
//! 32 bits. Each journal ends with its count of lost points.
//!
//! A time on either board widens to its full count from the clock reading
//! it lies nearest; the sender's time of a receiver's instant is the
//! receiver's plus the offset the two readings give, drawn as a line
//! between them, plus one shift fitted on the data within the host's bound.

use std::collections::BTreeMap;

use oer_portable_time::{DomainDuration, DomainInstant};
use serde::Deserialize;

use super::{Attempt, Bank, Ended, Stage, estimates};

/// The CPU's rate the attempts' cycles count at: the runtime's default
/// clock profile.
///
/// SOURCE: `soc/espressif/esp32s31/hal/src/system/boot.rs` (`ClockProfile::DEFAULT`
/// is `Mhz320`, the vendor's `ESP_DEFAULT_CPU_FREQ_MHZ`).
pub const CYCLES_PER_MICROSECOND: u32 = 320;
/// The shift's step in the fit, µs.
const STEP: i64 = 100;
/// The readings' lengths in attempts.
pub const READINGS: [usize; 4] = [1, 2, 4, 8];
/// The gains a reading is taken at: the shared baseband's 7 and 9.
pub const READ_AT: [Gain; 2] = [
    Gain {
        stage: Stage::Baseband,
        bank: Bank::Shared,
        index: 7,
    },
    Gain {
        stage: Stage::Baseband,
        bank: Bank::Shared,
        index: 9,
    },
];

/// Why the record is not read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// A file is not its JSON.
    Json(String),
    /// A journal or the sender's turns lost points.
    Dropped { what: &'static str, dropped: u32 },
    /// A journal or the turns have no count of lost points.
    Uncounted { what: &'static str },
    /// A point outside its search or its attempt, or a search unended.
    Outside { pass: usize },
    /// A bank other than the two.
    Bank { pass: usize, bank: u32 },
    /// The clocks were not read twice, before and after.
    Clocks,
    /// A reading puts the sender's instant before its clock's epoch.
    SenderBeforeEpoch,
    /// An off turn without its on.
    Turn,
}

/// A gain: its stage, its bank and its index.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Gain {
    pub stage: Stage,
    pub bank: Bank,
    pub index: u8,
}

/// One attempt with its time and its estimate's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timed {
    pub pass: usize,
    pub gain: Gain,
    pub attempt: Attempt,
    pub activity: u32,
    pub cycles: u32,
    pub samples: u32,
    /// Its end on the receiver's clock, µs, widened.
    pub end: u64,
    /// How its estimate ended; none where no split explains its round.
    pub ended: Option<Ended>,
}

/// An attempt being read: its search's gain and what came so far.
struct Open {
    attempt: Attempt,
    activity: Option<(u32, u32)>,
    samples: Option<u32>,
}

/// A round's attempts as read, before their estimates are known.
struct Round {
    gain: Gain,
    attempts: Vec<(Attempt, u32, u32, u32, u32)>,
}

const fn half(word: u32, high: bool) -> u32 {
    if high { word >> 16 } else { word & 0xffff }
}

fn signed(half: u32) -> i32 {
    i32::from(u16::try_from(half).unwrap_or(0).cast_signed())
}

fn byte(word: u32, shift: u32) -> u32 {
    word.checked_shr(shift).unwrap_or(0) & 0xff
}

/// Words in pairs, the last word (the lost count) apart.
fn pairs(words: &[u32], what: &'static str) -> Result<Vec<(u32, u32)>, Refusal> {
    let (dropped, words) = words.split_last().ok_or(Refusal::Uncounted { what })?;
    if *dropped != 0 {
        return Err(Refusal::Dropped {
            what,
            dropped: *dropped,
        });
    }
    Ok(words
        .chunks_exact(2)
        .filter_map(|pair| match pair {
            [first, second] => Some((*first, *second)),
            _ => None,
        })
        .collect())
}

/// Closes `rounds` into timed attempts, each with its estimate's end.
fn close(pass: usize, round: Option<Round>, timed: &mut Vec<Timed>, near: u64) {
    let Some(round) = round else { return };
    let attempts: Vec<Attempt> = round.attempts.iter().map(|one| one.0).collect();
    let ends: Vec<Option<Ended>> = match estimates(round.gain.stage, &attempts) {
        Some(estimates) => estimates
            .iter()
            .flat_map(|estimate| std::iter::repeat_n(Some(estimate.ended), estimate.attempts))
            .collect(),
        None => vec![None; attempts.len()],
    };
    for ((attempt, activity, cycles, samples, end), ended) in round.attempts.into_iter().zip(ends) {
        timed.push(Timed {
            pass,
            gain: round.gain,
            attempt,
            activity,
            cycles,
            samples,
            end: widen(end, near),
            ended,
        });
    }
}

/// The full count of a low 32-bit time nearest `near`.
pub fn widen(low: u32, near: u64) -> u64 {
    let base = near & !0xffff_ffff;
    [
        base.saturating_sub(1 << 32),
        base,
        base.saturating_add(1 << 32),
    ]
    .into_iter()
    .map(|high| high | u64::from(low))
    .min_by_key(|candidate| candidate.abs_diff(near))
    .unwrap_or(u64::from(low))
}

/// The attempts of the receiver's `journals`, a pass each, their times
/// widened near `near` on the receiver's clock.
///
/// # Errors
///
/// [`Refusal`]: not the journals' JSON, a pass lost points, or a point
/// lies outside its search or attempt.
pub fn attempts(json: &[u8], near: u64) -> Result<Vec<Timed>, Refusal> {
    let journals: Vec<Vec<u32>> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let mut timed = Vec::new();
    for (pass, words) in journals.iter().enumerate() {
        let mut gain: Option<Gain> = None;
        let mut round: Option<Round> = None;
        let mut open: Option<Open> = None;
        for (first, second) in pairs(words, "a receiver's journal")? {
            match first & 0xff {
                3 => {
                    if gain.is_some() {
                        return Err(Refusal::Outside { pass });
                    }
                    let bank = match byte(first, 8) {
                        0 => Bank::Shared,
                        1 => Bank::Wifi,
                        bank => return Err(Refusal::Bank { pass, bank }),
                    };
                    gain = Some(Gain {
                        stage: if first & (1 << 24) != 0 {
                            Stage::Radio
                        } else {
                            Stage::Baseband
                        },
                        bank,
                        index: u8::try_from(byte(first, 16)).unwrap_or(u8::MAX),
                    });
                }
                4 => {
                    close(pass, round.take(), &mut timed, near);
                    round = Some(Round {
                        gain: gain.ok_or(Refusal::Outside { pass })?,
                        attempts: Vec::new(),
                    });
                }
                5 => {
                    if open.is_some() || round.is_none() {
                        return Err(Refusal::Outside { pass });
                    }
                    open = Some(Open {
                        attempt: Attempt {
                            i: signed(half(second, false)),
                            q: signed(half(second, true)),
                            power: signed(half(first, true)),
                        },
                        activity: None,
                        samples: None,
                    });
                }
                7 => {
                    open.as_mut().ok_or(Refusal::Outside { pass })?.activity =
                        Some((half(first, true), second))
                }
                9 => open.as_mut().ok_or(Refusal::Outside { pass })?.samples = Some(second),
                10 => {
                    // The attempt's owner gives it away at its end.
                    let done = open.take().ok_or(Refusal::Outside { pass })?;
                    let (Some((activity, cycles)), Some(samples)) = (done.activity, done.samples)
                    else {
                        return Err(Refusal::Outside { pass });
                    };
                    round
                        .as_mut()
                        .ok_or(Refusal::Outside { pass })?
                        .attempts
                        .push((done.attempt, activity, cycles, samples, second));
                }
                6 => {
                    if open.is_some() || gain.take().is_none() {
                        return Err(Refusal::Outside { pass });
                    }
                    close(pass, round.take(), &mut timed, near);
                }
                _ => {}
            }
        }
        if gain.is_some() || open.is_some() {
            return Err(Refusal::Outside { pass });
        }
    }
    Ok(timed)
}

/// One burst on the sender's clock, µs, widened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Burst {
    pub on: u64,
    pub off: u64,
}

/// The bursts of the sender's `turns`, in their order, widened near `near`.
///
/// # Errors
///
/// [`Refusal`]: not the turns' JSON, lost turns, or an off without its on.
pub fn bursts(json: &[u8], near: u64) -> Result<Vec<Burst>, Refusal> {
    let words: Vec<u32> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let mut bursts = Vec::new();
    let mut on: Option<u64> = None;
    for (first, second) in pairs(&words, "the sender's turns")? {
        if first & 0xff != 11 {
            continue;
        }
        let at = widen(second, near);
        if first & (1 << 8) != 0 {
            on = Some(at);
        } else {
            // The turn's owner gives its on away at its off.
            let on = on.take().ok_or(Refusal::Turn)?;
            bursts.push(Burst { on, off: at });
        }
    }
    Ok(bursts)
}

#[derive(Deserialize)]
struct Reading {
    board: u64,
    host_before: u64,
    host_after: u64,
}

#[derive(Deserialize)]
struct ClockReading {
    receiver: Reading,
    sender: Reading,
}

/// The receiver board's clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiverClock {}

/// The sender board's clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SenderClock {}

/// One reading of the two clocks: the receiver's instant, and the
/// sender's at the same moment of the host's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Paired {
    pub receiver: DomainInstant<ReceiverClock>,
    pub sender: DomainInstant<SenderClock>,
}

impl Paired {
    /// The sender's time less the receiver's, µs.
    fn offset(self) -> i64 {
        signed_micros(self.sender.as_micros())
            .saturating_sub(signed_micros(self.receiver.as_micros()))
    }
}

/// The two clocks against the host's: the two readings, and the bound of
/// each, µs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clocks {
    /// The two readings, in the receiver's order.
    pub readings: [Paired; 2],
    /// Half the two round trips of each reading.
    pub bound: [i64; 2],
}

impl Clocks {
    /// The first reading, for widening the two sides' low 32-bit times.
    pub const fn near(&self) -> Paired {
        let [first, _] = self.readings;
        first
    }

    /// The sender's time at the receiver's instant `at`, µs, on the line
    /// between the two readings: a signed line, as a fitted shift may
    /// carry it before the sender's epoch.
    fn sender_line(&self, at: DomainInstant<ReceiverClock>) -> i64 {
        let [first, second] = self.readings;
        let a0 = signed_micros(first.receiver.as_micros());
        let a1 = signed_micros(second.receiver.as_micros());
        let (o0, o1) = (first.offset(), second.offset());
        let at = signed_micros(at.as_micros());
        let along = i128::from(o1.saturating_sub(o0))
            .saturating_mul(i128::from(at.saturating_sub(a0)))
            .checked_div(i128::from(a1.saturating_sub(a0)))
            .unwrap_or(0);
        at.saturating_add(o0.saturating_add(i64::try_from(along).unwrap_or(0)))
    }

    /// The host's bound: the greater of the two readings'.
    pub fn bound(&self) -> i64 {
        let [b0, b1] = self.bound;
        b0.max(b1)
    }
}

fn signed_micros(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The two readings of `json`.
///
/// # Errors
///
/// [`Refusal::Json`], or [`Refusal::Clocks`] for other than two readings.
pub fn clocks(json: &[u8]) -> Result<Clocks, Refusal> {
    let readings: Vec<ClockReading> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    let [first, second] = readings.as_slice() else {
        return Err(Refusal::Clocks);
    };
    // A reading: the receiver's instant, the sender's at it (the
    // receiver's board time moved by the offset against the host), and the
    // reading's bound.
    let one = |reading: &ClockReading| {
        let middle = |r: &Reading| signed_micros(r.host_before.saturating_add(r.host_after) / 2);
        let half = |r: &Reading| signed_micros(r.host_after.saturating_sub(r.host_before) / 2);
        let receiver = signed_micros(reading.receiver.board);
        let offset = signed_micros(reading.sender.board)
            .saturating_sub(middle(&reading.sender))
            .saturating_sub(receiver.saturating_sub(middle(&reading.receiver)));
        let sender = u64::try_from(receiver.saturating_add(offset))
            .map_err(|_| Refusal::SenderBeforeEpoch)?;
        Ok((
            Paired {
                receiver: DomainInstant::from_micros(reading.receiver.board),
                sender: DomainInstant::from_micros(sender),
            },
            half(&reading.receiver).saturating_add(half(&reading.sender)),
        ))
    };
    let (p0, b0) = one(first)?;
    let (p1, b1) = one(second)?;
    Ok(Clocks {
        readings: [p0, p1],
        bound: [b0, b1],
    })
}

/// Where an attempt fell.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Place {
    /// In silence, farther than the margin from a turn.
    Off,
    /// In a burst, farther than the margin from a turn.
    On,
    /// Within the margin of a turn.
    Edge,
}

/// The record on one scale.
#[derive(Clone, Copy)]
pub struct Scale<'r> {
    pub clocks: Clocks,
    pub bursts: &'r [Burst],
    /// The fitted shift on the host's line, µs.
    pub shift: i64,
    /// Within this many µs of a turn an attempt is [`Place::Edge`].
    pub margin: i64,
}

impl Scale<'_> {
    /// The sender's instant of the receiver's `end`, shifted by `shift`.
    fn sender(clocks: &Clocks, end: u64, shift: i64) -> i64 {
        clocks
            .sender_line(DomainInstant::from_micros(end))
            .saturating_add(shift)
    }

    fn on(bursts: &[Burst], at: i64) -> bool {
        let Ok(at) = u64::try_from(at) else {
            return false;
        };
        let after = bursts.partition_point(|burst| burst.on <= at);
        after
            .checked_sub(1)
            .and_then(|at_or_before| bursts.get(at_or_before))
            .is_some_and(|burst| at <= burst.off)
    }

    /// Where `attempt` fell.
    pub fn place(&self, attempt: &Timed) -> Place {
        let at = Self::sender(&self.clocks, attempt.end, self.shift);
        let near_turn = self.bursts.iter().any(|burst| {
            [burst.on, burst.off].into_iter().any(|turn| {
                i64::try_from(turn)
                    .is_ok_and(|turn| turn.abs_diff(at) <= self.margin.unsigned_abs())
            })
        });
        if near_turn {
            Place::Edge
        } else if Self::on(self.bursts, at) {
            Place::On
        } else {
            Place::Off
        }
    }
}

/// One field's fit: the shifts tried and what each scored.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    /// Each shift tried, µs, with its score; lower is better.
    pub scores: Vec<(i64, i64)>,
}

impl Fit {
    /// The best score and the shifts that reach it, the first and last.
    pub fn best(&self) -> Option<(i64, i64, i64)> {
        let best = self.scores.iter().map(|(_, score)| *score).min()?;
        let at: Vec<i64> = self
            .scores
            .iter()
            .filter(|(_, score)| *score == best)
            .map(|(shift, _)| *shift)
            .collect();
        Some((best, *at.first()?, *at.last()?))
    }

    /// The score at `shift`, if it was tried.
    pub fn at(&self, shift: i64) -> Option<i64> {
        self.scores
            .iter()
            .find(|(tried, _)| *tried == shift)
            .map(|(_, score)| *score)
    }

    /// The middle of the best shifts, on the fit's step.
    pub fn centre(&self) -> Option<i64> {
        let (_, first, last) = self.best()?;
        let middle = first.saturating_add(last) / 2;
        Some(middle.saturating_sub(middle.rem_euclid(STEP)))
    }
}

/// The gains where `activity` rose in any attempt: chosen without the
/// times.
pub fn telling(attempts: &[Timed]) -> Vec<Gain> {
    let mut gains: Vec<Gain> = attempts
        .iter()
        .filter(|attempt| attempt.activity > 0)
        .map(|attempt| attempt.gain)
        .collect();
    gains.sort();
    gains.dedup();
    gains
}

fn shifts(bound: i64) -> impl Iterator<Item = i64> {
    let steps = bound / STEP;
    (steps.saturating_neg()..=steps).map(|step| step.saturating_mul(STEP))
}

/// The fit on `activity`: at the telling gains, the attempts whose
/// `activity` disagrees with their place (above zero in silence, zero in a
/// burst), each shift within the host's bound.
pub fn fit_activity(clocks: &Clocks, bursts: &[Burst], attempts: &[Timed]) -> Fit {
    let telling = telling(attempts);
    let read: Vec<&Timed> = attempts
        .iter()
        .filter(|attempt| telling.contains(&attempt.gain))
        .collect();
    let scores = shifts(clocks.bound())
        .map(|shift| {
            let disagree = read
                .iter()
                .filter(|attempt| {
                    let on = Scale::on(bursts, Scale::sender(clocks, attempt.end, shift));
                    (attempt.activity > 0) != on
                })
                .count();
            (shift, i64::try_from(disagree).unwrap_or(i64::MAX))
        })
        .collect();
    Fit { scores }
}

/// The fit on `power`: the mean power in silence less that in a burst, in
/// thousandths (lower is better), every attempt, each shift within the
/// host's bound.
pub fn fit_power(clocks: &Clocks, bursts: &[Burst], attempts: &[Timed]) -> Fit {
    let scores = shifts(clocks.bound())
        .filter_map(|shift| {
            let (mut on, mut off) = (Vec::new(), Vec::new());
            for attempt in attempts {
                let power = i64::from(attempt.attempt.power);
                if Scale::on(bursts, Scale::sender(clocks, attempt.end, shift)) {
                    on.push(power);
                } else {
                    off.push(power);
                }
            }
            Some((shift, milli_mean(&off)?.saturating_sub(milli_mean(&on)?)))
        })
        .collect();
    Fit { scores }
}

/// The mean of `values` in thousandths.
pub fn milli_mean(values: &[i64]) -> Option<i64> {
    let sum = values
        .iter()
        .fold(0_i64, |sum, value| sum.saturating_add(*value));
    sum.saturating_mul(1000)
        .checked_div(i64::try_from(values.len()).ok()?)
}

fn median(values: &mut [u64]) -> Option<u64> {
    values.sort_unstable();
    values.get(values.len() / 2).copied()
}

/// A length on the receiver's clock.
pub type ReceiverDuration = DomainDuration<ReceiverClock>;

/// A count of the receiver CPU's cycles.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cycles(u64);

impl Cycles {
    pub const fn new(count: u64) -> Self {
        Self(count)
    }

    /// Their time at [`CYCLES_PER_MICROSECOND`], in whole µs.
    pub fn duration(self) -> ReceiverDuration {
        DomainDuration::from_micros(
            self.0
                .checked_div(u64::from(CYCLES_PER_MICROSECOND))
                .unwrap_or(0),
        )
    }
}

/// A pass by where its attempts fell.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PassPlace {
    /// Every attempt in silence.
    Silence,
    /// Every attempt in a burst.
    Burst,
    /// Its attempts across a turn, or one at its edge.
    Across,
}

/// Where the pass of `places` fell.
pub fn pass_place(places: &[Place]) -> PassPlace {
    if places.iter().all(|place| *place == Place::Off) {
        PassPlace::Silence
    } else if places.iter().all(|place| *place == Place::On) {
        PassPlace::Burst
    } else {
        PassPlace::Across
    }
}

/// A reading of `k` attempts at one gain: where they fell and what they
/// said.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tally {
    /// Readings wholly in a burst, and of them those that saw activity.
    pub burst: usize,
    pub burst_busy: usize,
    /// Readings wholly in silence, and of them those that saw activity.
    pub silence: usize,
    pub silence_busy: usize,
    /// Readings at an edge or across a turn.
    pub edge: usize,
}

impl Tally {
    fn add(&mut self, places: &[Place], busy: bool) {
        let count = |n: &mut usize| *n = n.saturating_add(1);
        match pass_place(places) {
            PassPlace::Burst => {
                count(&mut self.burst);
                if busy {
                    count(&mut self.burst_busy);
                }
            }
            PassPlace::Silence => {
                count(&mut self.silence);
                if busy {
                    count(&mut self.silence_busy);
                }
            }
            PassPlace::Across => count(&mut self.edge),
        }
    }
}

/// The readings of `k` attempts at `gain`: the first `k` of each pass, and
/// every run of `k` in a row of one search (overlapping), with each
/// reading's cost in µs (cycles at the CPU's rate, and its span on the
/// clock).
pub struct Readings {
    pub first: Tally,
    pub runs: Tally,
    pub cycles_time: Option<ReceiverDuration>,
    pub span: Option<ReceiverDuration>,
}

/// The readings of `k` attempts at `gain`.
pub fn readings(scale: &Scale<'_>, attempts: &[Timed], gain: Gain, k: usize) -> Readings {
    let mut by_pass: BTreeMap<usize, Vec<&Timed>> = BTreeMap::new();
    for attempt in attempts.iter().filter(|attempt| attempt.gain == gain) {
        by_pass.entry(attempt.pass).or_default().push(attempt);
    }
    let mut first = Tally::default();
    let mut runs = Tally::default();
    let (mut cycles, mut spans) = (Vec::new(), Vec::new());
    for at in by_pass.values() {
        let judge = |window: &[&Timed]| {
            let places: Vec<Place> = window.iter().map(|attempt| scale.place(attempt)).collect();
            let busy = window.iter().any(|attempt| attempt.activity > 0);
            (places, busy)
        };
        if let Some(window) = at.get(..k) {
            let (places, busy) = judge(window);
            first.add(&places, busy);
            cycles.push(window.iter().fold(0_u64, |sum, attempt| {
                sum.saturating_add(u64::from(attempt.cycles))
            }));
            if let (Some(head), Some(tail)) = (window.first(), window.last()) {
                let start = head
                    .end
                    .saturating_sub(Cycles::new(u64::from(head.cycles)).duration().as_micros());
                spans.push(tail.end.saturating_sub(start));
            }
        }
        for window in at.windows(k) {
            let (places, busy) = judge(window);
            runs.add(&places, busy);
        }
    }
    Readings {
        first,
        runs,
        cycles_time: median(&mut cycles).map(|cycles| Cycles::new(cycles).duration()),
        span: median(&mut spans).map(DomainDuration::from_micros),
    }
}

/// One pass's cost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassCost {
    pub pass: usize,
    pub place: PassPlace,
    pub attempts: usize,
    /// Its attempts in a burst, in silence and at an edge.
    pub on: usize,
    pub off: usize,
    pub edge: usize,
    /// The attempts of exhausted estimates: made and answered nothing.
    pub lost: usize,
    /// The receive part's span on the clock: the first attempt's start to
    /// the last's end.
    pub span: ReceiverDuration,
    /// The lost attempts' time: each one's distance from the attempt
    /// before it in the pass.
    pub lost_time: ReceiverDuration,
}

/// Each pass's cost.
pub fn costs(scale: &Scale<'_>, attempts: &[Timed]) -> Vec<PassCost> {
    let mut by_pass: BTreeMap<usize, Vec<&Timed>> = BTreeMap::new();
    for attempt in attempts {
        by_pass.entry(attempt.pass).or_default().push(attempt);
    }
    by_pass
        .into_iter()
        .map(|(pass, at)| {
            let places: Vec<Place> = at.iter().map(|attempt| scale.place(attempt)).collect();
            let lost = |attempt: &&&Timed| attempt.ended == Some(Ended::Exhausted);
            let mut lost_micros: u64 = 0;
            let mut previous: Option<u64> = None;
            for attempt in &at {
                let took = previous.map_or_else(
                    || {
                        Cycles::new(u64::from(attempt.cycles))
                            .duration()
                            .as_micros()
                    },
                    |previous| attempt.end.saturating_sub(previous),
                );
                if lost(&attempt) {
                    lost_micros = lost_micros.saturating_add(took);
                }
                previous = Some(attempt.end);
            }
            let span_micros =
                match (at.first(), at.last()) {
                    (Some(head), Some(tail)) => tail.end.saturating_sub(head.end.saturating_sub(
                        Cycles::new(u64::from(head.cycles)).duration().as_micros(),
                    )),
                    _ => 0,
                };
            let count = |place: Place| places.iter().filter(|at| **at == place).count();
            PassCost {
                pass,
                place: pass_place(&places),
                attempts: at.len(),
                on: count(Place::On),
                off: count(Place::Off),
                edge: count(Place::Edge),
                lost: at.iter().filter(lost).count(),
                span: DomainDuration::from_micros(span_micros),
                lost_time: DomainDuration::from_micros(lost_micros),
            }
        })
        .collect()
}

/// An attempt's distance from the one before it in its pass, µs, by where
/// it fell: the time one attempt takes on the clock.
pub fn spacing(scale: &Scale<'_>, attempts: &[Timed]) -> BTreeMap<Place, Vec<u64>> {
    let mut by_place: BTreeMap<Place, Vec<u64>> = BTreeMap::new();
    for pair in attempts.windows(2) {
        if let [before, attempt] = pair
            && before.pass == attempt.pass
        {
            by_place
                .entry(scale.place(attempt))
                .or_default()
                .push(attempt.end.saturating_sub(before.end));
        }
    }
    by_place
}

/// The middle value of `values`.
pub fn middle(values: &[u64]) -> Option<u64> {
    let mut values = values.to_vec();
    median(&mut values)
}

/// Each pass's cycles from the passes' answers `json` (`{"Up": {"cycles"}}`),
/// in their order; none for a pass that did not answer `Up`.
///
/// # Errors
///
/// [`Refusal::Json`]: not the answers' JSON.
pub fn pass_cycles(json: &[u8]) -> Result<Vec<Option<u64>>, Refusal> {
    let answers: Vec<serde_json::Value> =
        serde_json::from_slice(json).map_err(|error| Refusal::Json(error.to_string()))?;
    Ok(answers
        .iter()
        .map(|answer| answer.get("Up")?.get("cycles")?.as_u64())
        .collect())
}

fn milli(micros: u64) -> String {
    format!("{}.{:02}", micros / 1000, micros % 1000 / 10)
}

fn signed_milli(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "+" };
    format!("{sign}{}", milli(micros.unsigned_abs()))
}

fn share(part: usize, whole: usize) -> String {
    format!("{part} of {whole}")
}

fn gain_name(gain: Gain) -> String {
    let stage = match gain.stage {
        Stage::Radio => "radio",
        Stage::Baseband => "baseband",
    };
    let bank = match gain.bank {
        Bank::Shared => "shared",
        Bank::Wifi => "Wi-Fi",
    };
    format!("{bank} {stage} {}", gain.index)
}

fn median_power(attempts: &[&Timed]) -> String {
    let mut powers: Vec<i32> = attempts
        .iter()
        .map(|attempt| attempt.attempt.power)
        .collect();
    powers.sort_unstable();
    powers
        .get(powers.len() / 2)
        .map_or_else(|| "—".to_owned(), ToString::to_string)
}

/// The five points of `tasks/673`'s reading by time.
pub fn report(
    clocks: &Clocks,
    bursts: &[Burst],
    attempts: &[Timed],
    passes: &[Option<u64>],
) -> String {
    let activity = fit_activity(clocks, bursts, attempts);
    let power = fit_power(clocks, bursts, attempts);
    let shift = activity.centre().unwrap_or(0);
    let power_shift = power.centre().unwrap_or(0);
    let margin = shift.abs_diff(power_shift).max(1000);
    let scale = Scale {
        clocks: *clocks,
        bursts,
        shift,
        margin: i64::try_from(margin).unwrap_or(i64::MAX),
    };
    let mut out = String::new();
    // 1. The common scale.
    let [first, second] = clocks.readings;
    let (o0, o1) = (first.offset(), second.offset());
    let (a0, a1) = (
        signed_micros(first.receiver.as_micros()),
        signed_micros(second.receiver.as_micros()),
    );
    let [b0, b1] = clocks.bound;
    out.push_str(&format!(
        "1. The common scale\n\n\
         The host's offset of the sender from the receiver: {} ms at the first reading (bound ±{} ms), {} ms at the second (±{} ms), {} s apart: a drift of {} ms, drawn as a line between them. The fit's shifts are tried within ±{} ms of that line, in {} µs steps.\n\n\
         | field | score (lower is better) | best | shifts at the best | at -2 ms | at -1 ms | at -0.5 ms | at +0.5 ms | at +1 ms | at +2 ms |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
        signed_milli(o0),
        milli(b0.unsigned_abs()),
        signed_milli(o1),
        milli(b1.unsigned_abs()),
        a1.saturating_sub(a0) / 1_000_000,
        signed_milli(o1.saturating_sub(o0)),
        milli(clocks.bound().unsigned_abs()),
        STEP,
    ));
    for (name, unit, fit) in [
        (
            "activity",
            "attempts at the telling gains whose activity disagrees with their place",
            &activity,
        ),
        (
            "power",
            "mean power in silence less in a burst, thousandths",
            &power,
        ),
    ] {
        let centre = fit.centre().unwrap_or(0);
        let around = |delta: i64| {
            fit.at(centre.saturating_add(delta))
                .map_or_else(|| "—".to_owned(), |score| score.to_string())
        };
        let (best, first, last) = fit.best().unwrap_or((0, 0, 0));
        out.push_str(&format!(
            "| {name} | {unit} | {best} | {} to {} ms | {} | {} | {} | {} | {} | {} |\n",
            signed_milli(first),
            signed_milli(last),
            around(-2000),
            around(-1000),
            around(-500),
            around(500),
            around(1000),
            around(2000),
        ));
    }
    let telling = telling(attempts);
    out.push_str(&format!(
        "\nThe telling gains (activity above zero in some attempt, chosen without the times): {}.\n\n\
         The scale used: the host's line {} ms (activity's fit). An attempt within {} ms of a turn is at the edge: the two fields' shifts apart, at least 1 ms.\n\n",
        telling.iter().map(|gain| gain_name(*gain)).collect::<Vec<_>>().join(", "),
        signed_milli(shift),
        milli(margin),
    ));
    out.push_str(
        "How the places move with the shift (the margin as above):\n\n\
         | shift | attempts in a burst | in silence | at an edge | passes in silence | in a burst | at or across a turn | passes crossing a turn |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for (name, tried) in [
        ("power's", power_shift),
        ("activity's less 1 ms", shift.saturating_sub(1000)),
        ("activity's", shift),
        ("activity's and 1 ms", shift.saturating_add(1000)),
    ] {
        let moved = Scale {
            shift: tried,
            ..scale
        };
        let costs = costs(&moved, attempts);
        let sum = |field: fn(&PassCost) -> usize| {
            costs
                .iter()
                .fold(0_usize, |sum, cost| sum.saturating_add(field(cost)))
        };
        let passes = |place: PassPlace| costs.iter().filter(|cost| cost.place == place).count();
        let crossing = costs
            .iter()
            .filter(|cost| cost.on > 0 && cost.off > 0)
            .count();
        out.push_str(&format!(
            "| {name} {} ms | {} | {} | {} | {} | {} | {} | {crossing} |\n",
            signed_milli(tried),
            sum(|cost| cost.on),
            sum(|cost| cost.off),
            sum(|cost| cost.edge),
            passes(PassPlace::Silence),
            passes(PassPlace::Burst),
            passes(PassPlace::Across),
        ));
    }
    out.push('\n');
    // 2. Each attempt's place, by gain.
    let mut by_gain: BTreeMap<Gain, BTreeMap<Place, Vec<&Timed>>> = BTreeMap::new();
    for attempt in attempts {
        by_gain
            .entry(attempt.gain)
            .or_default()
            .entry(scale.place(attempt))
            .or_default()
            .push(attempt);
    }
    out.push_str(
        "2. Each attempt on a burst, in silence or at an edge, by gain\n\n\
         | gain | in a burst | activity > 0 | power median | exhausted | in silence | activity > 0 | power median | exhausted | at an edge | activity > 0 |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    let empty = Vec::new();
    let mut totals: BTreeMap<Place, (usize, usize, usize)> = BTreeMap::new();
    for (gain, places) in &by_gain {
        let at = |place: Place| places.get(&place).unwrap_or(&empty);
        let busy = |rows: &Vec<&Timed>| rows.iter().filter(|attempt| attempt.activity > 0).count();
        let lost = |rows: &Vec<&Timed>| {
            rows.iter()
                .filter(|attempt| attempt.ended == Some(Ended::Exhausted))
                .count()
        };
        for place in [Place::On, Place::Off, Place::Edge] {
            let rows = at(place);
            let total = totals.entry(place).or_default();
            *total = (
                total.0.saturating_add(rows.len()),
                total.1.saturating_add(busy(rows)),
                total.2.saturating_add(lost(rows)),
            );
        }
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            gain_name(*gain),
            at(Place::On).len(),
            busy(at(Place::On)),
            median_power(at(Place::On)),
            lost(at(Place::On)),
            at(Place::Off).len(),
            busy(at(Place::Off)),
            median_power(at(Place::Off)),
            lost(at(Place::Off)),
            at(Place::Edge).len(),
            busy(at(Place::Edge)),
        ));
    }
    let total = |place: Place| totals.get(&place).copied().unwrap_or_default();
    let (on, on_busy, on_lost) = total(Place::On);
    let (off, off_busy, off_lost) = total(Place::Off);
    let (edge, edge_busy, _) = total(Place::Edge);
    out.push_str(&format!(
        "| **all** | {on} | {on_busy} | | {on_lost} | {off} | {off_busy} | | {off_lost} | {edge} | {edge_busy} |\n\n\
         \"exhausted\": the attempt's estimate made eight attempts and none was quiet; an attempt whose round no split explains is counted in neither.\n\n",
    ));
    // 3. The reading that would decide.
    out.push_str(&format!(
        "3. A reading of k attempts at a telling gain\n\n\
         A reading says busy when any of its attempts saw activity. \"First\": the pass's first k attempts at the gain, one reading a pass. \"Runs\": every k attempts in a row at the gain in a pass, overlapping, so not independent. A reading is in a burst or in silence when all its attempts are; else at an edge. Its cost: the attempts' cycles at {CYCLES_PER_MICROSECOND} MHz (enable to ready), and its span on the receiver's clock (the first attempt's start to the last's end), medians over the first readings.\n\n\
         | gain | k | first: busy in a burst | first: busy in silence | first: at an edge | runs: busy in a burst | runs: busy in silence | runs: at an edge | cycles, µs | span, µs |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
    ));
    for gain in READ_AT {
        for k in READINGS {
            let read = readings(&scale, attempts, gain, k);
            let micros =
                |value: Option<u64>| value.map_or_else(|| "—".to_owned(), |v| v.to_string());
            out.push_str(&format!(
                "| {} | {k} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                gain_name(gain),
                share(read.first.burst_busy, read.first.burst),
                share(read.first.silence_busy, read.first.silence),
                read.first.edge,
                share(read.runs.burst_busy, read.runs.burst),
                share(read.runs.silence_busy, read.runs.silence),
                read.runs.edge,
                micros(read.cycles_time.map(DomainDuration::as_micros)),
                micros(read.span.map(DomainDuration::as_micros)),
            ));
        }
    }
    // 4. What an attempt and a pass cost.
    let spacing = spacing(&scale, attempts);
    let spaced = |place: Place| {
        spacing.get(&place).map_or_else(
            || "—".to_owned(),
            |values| {
                format!(
                    "{} µs ({} attempts)",
                    middle(values).map_or_else(|| "—".to_owned(), |v| v.to_string()),
                    values.len()
                )
            },
        )
    };
    let mut cycles: Vec<u64> = attempts
        .iter()
        .map(|attempt| u64::from(attempt.cycles))
        .collect();
    let cycles_median =
        median(&mut cycles).map_or(0, |cycles| Cycles::new(cycles).duration().as_micros());
    out.push_str(&format!(
        "\n4. What an attempt and a pass cost\n\n\
         An attempt's time on the clock is its end's distance from the attempt before it in the pass: median {} in a burst, {} in silence, {} at an edge. Its own cycles (enable to ready) are {cycles_median} µs at {CYCLES_PER_MICROSECOND} MHz, the same in both; the rest is the search's own work between attempts. A lost attempt is one of an exhausted estimate.\n\n\
         | pass | where | attempts | in a burst | in silence | at an edge | lost | lost, ms | receive part, ms | pass, ms (its cycles at {CYCLES_PER_MICROSECOND} MHz) |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
        spaced(Place::On),
        spaced(Place::Off),
        spaced(Place::Edge),
    ));
    let costs = costs(&scale, attempts);
    for cost in &costs {
        let whole = passes.get(cost.pass).copied().flatten().map_or_else(
            || "—".to_owned(),
            |cycles| milli(Cycles::new(cycles).duration().as_micros()),
        );
        let place = match cost.place {
            PassPlace::Silence => "silence",
            PassPlace::Burst => "burst",
            PassPlace::Across => "at or across a turn",
        };
        out.push_str(&format!(
            "| {} | {place} | {} | {} | {} | {} | {} | {} | {} | {whole} |\n",
            cost.pass,
            cost.attempts,
            cost.on,
            cost.off,
            cost.edge,
            cost.lost,
            milli(cost.lost_time.as_micros()),
            milli(cost.span.as_micros()),
        ));
    }
    // 5. What the record cannot say.
    let count = |place: PassPlace| costs.iter().filter(|cost| cost.place == place).count();
    out.push_str(&format!(
        "\n5. What the record cannot say\n\n\
         - Passes: {} in silence, {} in a burst, {} at or across a turn. A rate of busy passes is not read from {} passes in or across a burst; the readings' \"runs\" are many but overlap and come from those passes.\n\
         - One source, near and strong: 1 500-octet frames at 6 Mbit/s back to back. A weaker or farther source, or one that is not Wi-Fi, may rise at other gains or not at all.\n\
         - The scale rests on the data: no clock joined the boards. The host's bound (±{} ms) is half the cycle; the fit's sharpness is the scores around its best above.\n\
         - The cycles' rate is the runtime's default clock, not a measurement of the run; an attempt's spacing on the clock is measured.\n\
         - A reading at the gain is taken from the pass's own attempts, made inside its search, not before its receive part.\n",
        count(PassPlace::Silence),
        count(PassPlace::Burst),
        count(PassPlace::Across),
        count(PassPlace::Burst).saturating_add(count(PassPlace::Across)),
        milli(clocks.bound().unsigned_abs()),
    ));
    out
}

#[cfg(test)]
mod tests;
