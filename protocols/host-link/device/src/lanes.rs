//! The lanes of a program's log: each a place with one task or one level that writes it, and the
//! link's task that reads them all.
//!
//! A line that its lane does not let through costs one read and is not made. One that finds no
//! room is not made either: it is lost and counted, and the host is told how many are missing and
//! where. So a writer waits for nothing, whether a host is there or not.

use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{Came, LossyQueue, LossyReceiver, LossySender, Sent, Wish};
use oer_portable_time_contracts_clock::{Clock, counted_at};
use oer_portable_time_values::Duration;
use oer_protocols_host_link_line::Line;
use oer_protocols_host_link_wire::{
    Lane as Number, LaneNames, LaneSaid, Level, MAX_LANES, Stamp, Text,
};

/// The last level that a lane lets through; none while it is off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Least(Option<Level>);

impl Least {
    const fn code(self) -> u32 {
        match self.0 {
            Some(level) => level.code() as u32,
            None => 0,
        }
    }

    fn lets(self, level: Level) -> bool {
        self.0.is_some_and(|least| level <= least)
    }
}

impl Wish for Least {
    fn word(self) -> u32 {
        self.code()
    }

    fn of_word(word: u32) -> Self {
        Self(u8::try_from(word).ok().and_then(Level::of))
    }
}

/// How a program's lanes begin. The host may change it while the program runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Logs {
    /// They let lines through from the start, down to this level.
    FromTheStart(Level),
    /// They are off until the host asks: a program that is measured says nothing unasked.
    WhenAsked,
}

/// A line and when it was said.
#[derive(Clone, Copy)]
struct Entry {
    line: Line,
    at: Stamp,
}

/// The place of a lane: `LINES` lines that its writer has said and the link has not. It lies
/// where the composition puts it; for a writer of another hart that is SRAM.
pub struct LanePlace<const LINES: usize>(LossyQueue<Entry, Least, LINES>);

impl<const LINES: usize> LanePlace<LINES> {
    pub const fn new(logs: Logs) -> Self {
        let least = Least(match logs {
            Logs::FromTheStart(level) => Some(level),
            Logs::WhenAsked => None,
        });
        Self(LossyQueue::of_word(least.code()))
    }

    /// Its writer's end, which reads the time from `clock`, and the link's, which has its
    /// `name`.
    pub fn split<C: Clock>(
        &mut self,
        name: Text,
        clock: C,
    ) -> (Lane<'_, C, LINES>, LaneEnd<'_, LINES>) {
        let (sender, receiver) = self.0.split();
        (Lane { sender, clock }, LaneEnd { receiver, name })
    }
}

/// What came of a line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Said {
    Queued,
    /// The lane had no room: the line is lost, and counted.
    Lost,
    /// The lane does not let its level through: it was not made.
    NotAsked,
}

/// The writer's end of a lane: one task's or one level's.
pub struct Lane<'a, C, const LINES: usize> {
    sender: LossySender<'a, Entry, Least, LINES>,
    clock: C,
}

impl<C: Clock, const LINES: usize> Lane<'_, C, LINES> {
    /// Says the line that `make` makes, of the level `level`; it is made only where the lane has
    /// room for it. A loss is the lane's to count, so the answer may be left.
    #[inline]
    pub fn say(&mut self, level: Level, make: impl FnOnce() -> Line) -> Said {
        if !self.sender.wish().lets(level) {
            return Said::NotAsked;
        }
        let Self { sender, clock } = self;
        match sender.send(|| Entry {
            at: stamp(clock),
            line: make(),
        }) {
            Sent::Queued => Said::Queued,
            Sent::Lost => Said::Lost,
        }
    }
}

/// Says a line on a lane: `log!(lane, Info, "ipv4 {}/{}", Ipv4(address), prefix)`. The line is made,
/// and its values are read, only if the lane lets its level through and has room for it; the text stays in the ELF
/// ([`line!`](oer_protocols_host_link_line::line)). It answers what came of it ([`Said`]).
///
/// ```
/// # use oer_portable_time_model::VirtualClock;
/// # use oer_protocols_host_link_device::{lanes::{LanePlace, Logs, Said}, log};
/// # use oer_protocols_host_link_line::text;
/// # use oer_protocols_host_link_wire::Level;
/// # let clock = VirtualClock::<1>::default();
/// let mut place = LanePlace::<16>::new(Logs::FromTheStart(Level::Info));
/// let (mut lane, _link) = place.split(text!("work"), &clock);
/// let channel = 6_u8;
/// assert_eq!(log!(lane, Info, "channel {}", channel), Said::Queued);
/// assert_eq!(log!(lane, Debug, "not made"), Said::NotAsked);
/// ```
#[macro_export]
macro_rules! log {
    ($lane:expr, $level:ident, $($line:tt)*) => {
        $lane.say($crate::oer_protocols_host_link_wire::Level::$level, || {
            $crate::oer_protocols_host_link_line::line!($level, $($line)*)
        })
    };
}

/// The time of `clock` as a line carries it.
pub fn stamp(clock: &impl Clock) -> Stamp {
    Stamp::of_micros(
        counted_at(clock.now())
            .unwrap_or(Duration::ZERO)
            .as_micros(),
    )
}

/// The link's end of a lane.
pub struct LaneEnd<'a, const LINES: usize> {
    receiver: LossyReceiver<'a, Entry, Least, LINES>,
    name: Text,
}

/// The link's ends of a program's `LANES` lanes, in the order in which its Hello names them.
pub struct Lanes<'a, const LANES: usize, const LINES: usize> {
    ends: [LaneEnd<'a, LINES>; LANES],
    /// The lane that is looked at first: the one behind the last that said something.
    turn: usize,
}

impl Lanes<'static, 0, 1> {
    /// Of a program that logs nothing.
    pub const fn none() -> Self {
        Self { ends: [], turn: 0 }
    }
}

/// What the link has to say of a lane.
pub struct Due {
    pub lane: Number,
    /// The lines lost before the line, or behind the last.
    pub lost: u32,
    pub line: Option<(Stamp, Line)>,
}

/// The number of the lane that stands at `at`: the early writer has zero.
fn number(at: usize) -> Number {
    // Below `MAX_LANES`, which `Lanes::new` has checked.
    Number(u8::try_from(at).unwrap_or(u8::MAX).saturating_add(1))
}

impl<'a, const LANES: usize, const LINES: usize> Lanes<'a, LANES, LINES> {
    /// The lanes whose ends are `ends`.
    pub const fn new(ends: [LaneEnd<'a, LINES>; LANES]) -> Self {
        const {
            if LANES > MAX_LANES {
                panic!("a Hello has no room for so many lanes");
            }
        }
        Self { ends, turn: 0 }
    }
}

/// The lanes of a program, as its link and what hands them to it know them: how many there are
/// and how deep one is their type says, and nobody else. [`Lanes`] alone are such.
pub trait LogLanes: ends::Ends {}

impl<const LANES: usize, const LINES: usize> LogLanes for Lanes<'_, LANES, LINES> {}

pub(crate) mod ends {
    use core::task::{Context, Poll};

    use oer_protocols_host_link_wire::{LaneNames, Level};

    use super::Due;

    /// What the link asks of its ends of the lanes.
    pub trait Ends {
        /// What the Hello says of them.
        fn said(&self) -> LaneNames;
        /// Let each lane whose bit is in `lanes`, the first's the lowest, through down to
        /// `least`. The bits of those that there are.
        fn set(&mut self, lanes: u16, least: Option<Level>) -> u16;
        /// Ready once [`Self::next`] gives something.
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<()>;
        /// What is to be said next, of one lane after the other.
        fn next(&mut self) -> Option<Due>;
    }
}

impl<const LANES: usize, const LINES: usize> ends::Ends for Lanes<'_, LANES, LINES> {
    fn said(&self) -> LaneNames {
        LaneNames::of(self.ends.iter().map(|end| LaneSaid {
            name: end.name,
            least: end.receiver.wish().0,
        }))
    }

    fn set(&mut self, lanes: u16, least: Option<Level>) -> u16 {
        let mut set = 0;
        let mut bit = 1_u16;
        for end in &mut self.ends {
            if lanes & bit != 0 {
                end.receiver.set_wish(Least(least));
                set |= bit;
            }
            bit = bit.wrapping_shl(1);
        }
        set
    }

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let mut ready = Poll::Pending;
        // Each is polled: each has a registration of its own.
        for end in &mut self.ends {
            if end.receiver.poll_ready(cx).is_ready() {
                ready = Poll::Ready(());
            }
        }
        ready
    }

    fn next(&mut self) -> Option<Due> {
        let turn = self.turn;
        let (at, came) = [true, false].into_iter().find_map(|behind| {
            self.ends
                .iter_mut()
                .enumerate()
                .filter(|(at, _)| (*at >= turn) == behind)
                .find_map(|(at, end)| end.receiver.take().map(|came| (at, came)))
        })?;
        self.turn = at.saturating_add(1);
        let (lost, line) = match came {
            Came::Value { lost, value } => (lost, Some((value.at, value.line))),
            Came::Lost(lost) => (lost.get(), None),
        };
        Some(Due {
            lane: number(at),
            lost,
            line,
        })
    }
}

#[cfg(test)]
mod tests;
