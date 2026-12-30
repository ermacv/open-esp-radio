//! A socket's command places: each work's one record, and the chains that
//! index the records by state.
//!
//! A place is the only record of its work: its data source (a block, or a
//! producer's declared length), its generation (the serial) and its state.
//! Every place that was used is on exactly one chain, as it is free,
//! running or ended and not yet told: the chain is the state, and one
//! function writes both (`becomes`). So a place is never on two chains, an end is
//! told once, and a walk over running or ended work reads only that work.
//! An end that is told frees its place, and what the work was named by goes
//! with it ([`Whose`]): nobody holds a right to a place that is free.
//! A chain holds place numbers; who reads one checks the generation, that of
//! a [`WorkId`](crate::WorkId).

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_network_wire::address::Ipv4Address;

use crate::block::{Block, Pool};
use crate::machine::{DatagramSize, Outcome, Remote};
use crate::serial::Serial;

/// What a command's end did to the protection of its neighbor's entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Protection {
    /// It ended with the command: the entry may serve another.
    Ended,
    /// The command held none.
    NoneHeld,
}

impl Protection {
    /// What a command through `hop` held.
    fn by(hop: Option<Ipv4Address>) -> Self {
        match hop {
            Some(_) => Self::Ended,
            None => Self::NoneHeld,
        }
    }
}

/// Whose a work is: what named it as it was accepted, and is given back with its end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Whose<T, const CREDITS: usize> {
    /// A socket's datagram, by the credit of its send.
    Credit(Index<CREDITS>),
    /// A producer's, by its tag.
    Produced(T),
}

/// How long a work has waited, and may.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Waits {
    /// When it was accepted.
    pub(crate) since: Instant,
    /// The interface's [`Age`](crate::Age), and how long its neighbor sleeps besides, once it was
    /// asked.
    pub(crate) patience: Duration,
}

impl Waits {
    /// When its time is over.
    pub(crate) fn until(&self) -> Instant {
        self.since.saturating_add(self.patience)
    }
}

#[derive(Debug)]
pub(crate) struct Sending<'m, B, const SIZE: usize, const CREDITS: usize> {
    pub(crate) remote: Remote,
    pub(crate) block: Block<'m, B, SIZE>,
    pub(crate) waits: Waits,
    /// The neighbor it goes through; broadcast has none. Its station address
    /// is read when the frame is built, so a change reaches a waiting datagram.
    pub(crate) hop: Option<Ipv4Address>,
    /// The credit of its send, until its end is told.
    pub(crate) credit: Index<CREDITS>,
}

/// A producer's work: a place and no block, its data the producer's until
/// it fills the slot.
#[derive(Debug)]
pub(crate) struct Declared<T> {
    pub(crate) remote: Remote,
    pub(crate) length: DatagramSize,
    pub(crate) waits: Waits,
    /// As [`Sending::hop`].
    pub(crate) hop: Option<Ipv4Address>,
    /// Its producer's tag, from its declaration until its result is given:
    /// the producer keeps no record of its own.
    pub(crate) tag: T,
}

/// What a command does until its end.
#[derive(Debug)]
pub(crate) enum Command<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    Sending(Sending<'m, B, SIZE, CREDITS>),
    Declared(Declared<T>),
}

impl<B, const SIZE: usize, const CREDITS: usize, T: Copy> Command<'_, B, SIZE, CREDITS, T> {
    /// What named it.
    pub(crate) const fn whose(&self) -> Whose<T, CREDITS> {
        match self {
            Self::Sending(sending) => Whose::Credit(sending.credit),
            Self::Declared(declared) => Whose::Produced(declared.tag),
        }
    }

    /// Whom it goes to.
    pub(crate) const fn remote(&self) -> Remote {
        match self {
            Self::Sending(Sending { remote, .. }) | Self::Declared(Declared { remote, .. }) => {
                *remote
            }
        }
    }

    /// The neighbor it goes through, which it protects.
    pub(crate) const fn hop(&self) -> Option<Ipv4Address> {
        match self {
            Self::Sending(Sending { hop, .. }) | Self::Declared(Declared { hop, .. }) => *hop,
        }
    }

    /// How long it may wait.
    pub(crate) const fn waits(&self) -> Waits {
        match self {
            Self::Sending(Sending { waits, .. }) | Self::Declared(Declared { waits, .. }) => *waits,
        }
    }

    /// It may wait for `patience` since it was accepted.
    pub(crate) const fn be_patient(&mut self, patience: Duration) {
        match self {
            Self::Sending(Sending { waits, .. }) | Self::Declared(Declared { waits, .. }) => {
                waits.patience = patience;
            }
        }
    }
}

/// A command that runs, with its number.
#[derive(Debug)]
pub(crate) struct Running<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    pub(crate) serial: Serial,
    pub(crate) command: Command<'m, B, SIZE, CREDITS, T>,
}

/// A command's end, not told yet.
#[derive(Clone, Copy, Debug)]
struct Ended<T, const CREDITS: usize> {
    serial: Serial,
    outcome: Outcome,
    whose: Whose<T, CREDITS>,
}

/// The chains a place can be on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Chain {
    /// Free for a next command: places freed before, in the order they freed.
    Free,
    /// Sending or declared, in the order they were accepted.
    Running,
    /// Ended and not yet told, in the order they ended.
    Ended,
}

/// A chain's two ends, and how many places are on it.
#[derive(Clone, Copy, Debug)]
enum Line<const CREDITS: usize> {
    Empty,
    Of {
        head: Index<CREDITS>,
        tail: Index<CREDITS>,
        count: usize,
    },
}

impl<const CREDITS: usize> Line<CREDITS> {
    /// How many places are on it.
    const fn count(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Of { count, .. } => count,
        }
    }

    const fn head(self) -> Option<Index<CREDITS>> {
        match self {
            Self::Empty => None,
            Self::Of { head, .. } => Some(head),
        }
    }

    /// `next` of a place on it, or `None` for its last, whose next is the first.
    fn behind(self, next: Index<CREDITS>) -> Option<Index<CREDITS>> {
        (self.head() != Some(next)).then_some(next)
    }

    /// With `number` behind its tail, and what its links are there.
    const fn push(self, number: Index<CREDITS>) -> (Self, Links<CREDITS>) {
        let (head, tail, count) = match self {
            Self::Empty => (number, number, 0),
            Self::Of { head, tail, count } => (head, tail, count),
        };
        (
            Self::Of {
                head,
                tail: number,
                count: count.saturating_add(1),
            },
            Links {
                previous: tail,
                next: head,
            },
        )
    }

    /// Without `number`, which `links` linked.
    fn without(self, number: Index<CREDITS>, links: Links<CREDITS>) -> Self {
        match self {
            Self::Of { head, tail, count } if count > 1 => Self::Of {
                head: if head == number { links.next } else { head },
                tail: if tail == number { links.previous } else { tail },
                count: count.saturating_sub(1),
            },
            Self::Of { .. } | Self::Empty => Self::Empty,
        }
    }
}

/// The places before and behind one on its chain, which is a ring: behind the last is the first, and one alone is
/// its own neighbor.
#[derive(Clone, Copy, Debug)]
struct Links<const CREDITS: usize> {
    previous: Index<CREDITS>,
    next: Index<CREDITS>,
}

/// One command's place: what it runs and, after, its end until it is told. Its state is the chain it is on.
///
/// `Fresh` is a zero octet: an empty table is one stretch of zeroes then, and is written where the core stays.
/// One that is not is built on the stack and moved, whatever its length.
#[derive(Debug)]
#[repr(u8)]
enum Place<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    /// Never used, and on no chain.
    Fresh,
    Free(Links<CREDITS>),
    Running(Links<CREDITS>, Running<'m, B, SIZE, CREDITS, T>),
    Ended(Links<CREDITS>, Ended<T, CREDITS>),
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T> Place<'m, B, SIZE, CREDITS, T> {
    /// The chain it is on, and where.
    const fn stands(&self) -> Option<(Chain, &Links<CREDITS>)> {
        match self {
            Self::Fresh => None,
            Self::Free(links) => Some((Chain::Free, links)),
            Self::Running(links, _) => Some((Chain::Running, links)),
            Self::Ended(links, _) => Some((Chain::Ended, links)),
        }
    }

    const fn links(&mut self) -> Option<&mut Links<CREDITS>> {
        match self {
            Self::Fresh => None,
            Self::Free(links) | Self::Running(links, _) | Self::Ended(links, _) => Some(links),
        }
    }

    /// What runs in it.
    const fn runs(&self) -> Option<(&Links<CREDITS>, &Running<'m, B, SIZE, CREDITS, T>)> {
        match self {
            Self::Running(links, running) => Some((links, running)),
            Self::Fresh | Self::Free(_) | Self::Ended(..) => None,
        }
    }

    /// The same, to change.
    const fn runs_mut(
        &mut self,
    ) -> Option<(&Links<CREDITS>, &mut Running<'m, B, SIZE, CREDITS, T>)> {
        match self {
            Self::Running(links, running) => Some((links, running)),
            Self::Fresh | Self::Free(_) | Self::Ended(..) => None,
        }
    }

    /// The end that waits in it.
    const fn ended(&self) -> Option<&Ended<T, CREDITS>> {
        match self {
            Self::Ended(_, ended) => Some(ended),
            Self::Fresh | Self::Free(_) | Self::Running(..) => None,
        }
    }
}

/// What a used place holds, with the chain that says so.
trait Stands<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    const CHAIN: Chain;

    /// It in its place, linked by `links`.
    fn at(self, links: Links<CREDITS>) -> Place<'m, B, SIZE, CREDITS, T>;
}

/// Nothing, in a place that was used.
struct Freed;

impl<'m, B, const SIZE: usize, const CREDITS: usize, T> Stands<'m, B, SIZE, CREDITS, T> for Freed {
    const CHAIN: Chain = Chain::Free;

    fn at(self, links: Links<CREDITS>) -> Place<'m, B, SIZE, CREDITS, T> {
        Place::Free(links)
    }
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T> Stands<'m, B, SIZE, CREDITS, T>
    for Running<'m, B, SIZE, CREDITS, T>
{
    const CHAIN: Chain = Chain::Running;

    fn at(self, links: Links<CREDITS>) -> Place<'m, B, SIZE, CREDITS, T> {
        Place::Running(links, self)
    }
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T> Stands<'m, B, SIZE, CREDITS, T>
    for Ended<T, CREDITS>
{
    const CHAIN: Chain = Chain::Ended;

    fn at(self, links: Links<CREDITS>) -> Place<'m, B, SIZE, CREDITS, T> {
        Place::Ended(links, self)
    }
}

/// What stands at `at` of a chain, whose state `state` reads of its `place`; `None` at the chain's end.
fn stands<P, S, const CREDITS: usize>(
    at: Option<Index<CREDITS>>,
    place: impl FnOnce(Index<CREDITS>) -> P,
    state: impl FnOnce(P) -> Option<S>,
) -> Option<(Index<CREDITS>, S)> {
    let number = at?;
    // A place of another state than its chain's would end the walk here too. There is none:
    // `Places::becomes` alone writes a place, and puts it on the chain that its state names.
    Some((number, state(place(number))?))
}

/// What a walk that changes the running work does with one of it ([`Places::each`]).
pub(crate) enum Verdict {
    /// It stays, and the walk goes on.
    Stays,
    Ends(Outcome),
    /// It stays, and nothing behind it is looked at.
    Last,
}

/// What a walk ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Swept {
    /// How many.
    pub(crate) ended: usize,
    /// Whether one of them held a neighbor.
    pub(crate) protection: Protection,
}

/// A place [`Places::vacant`] found free: the right to start one command in
/// it, before anything else starts there.
#[derive(Debug)]
pub(crate) struct Vacant<const CREDITS: usize>(Index<CREDITS>);

impl<const CREDITS: usize> Vacant<CREDITS> {
    pub(crate) const fn number(&self) -> Index<CREDITS> {
        self.0
    }
}

/// The places never used: free, and on no chain.
#[derive(Clone, Copy, Debug)]
enum Fresh<const CREDITS: usize> {
    /// This one and those behind it.
    From(Index<CREDITS>),
    /// None: each was used.
    Used,
}

/// Whether the socket's close ended and was not told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Close {
    /// It did not come, or was told.
    Nothing,
    Untold,
}

/// The next end of a socket's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToldEnd<T, const CREDITS: usize> {
    Work(Index<CREDITS>, Serial, Whose<T, CREDITS>, Outcome),
    /// The socket's close, behind each end of its works.
    Closed,
}

/// A socket's places: `CREDITS` for commands, and its close.
#[derive(Debug)]
pub(crate) struct Places<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    places: [Place<'m, B, SIZE, CREDITS, T>; CREDITS],
    close: Close,
    fresh: Fresh<CREDITS>,
    free: Line<CREDITS>,
    running: Line<CREDITS>,
    ended: Line<CREDITS>,
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T: Copy> Places<'m, B, SIZE, CREDITS, T> {
    pub(crate) const fn new() -> Self {
        Self {
            places: [const { Place::Fresh }; CREDITS],
            close: Close::Nothing,
            fresh: Fresh::From(Index::FIRST),
            free: Line::Empty,
            running: Line::Empty,
            ended: Line::Empty,
        }
    }

    /// As new ones: an end that was not told is let go.
    pub(crate) fn begins(&mut self) {
        for place in &mut self.places {
            *place = Place::Fresh;
        }
        self.close = Close::Nothing;
        self.fresh = Fresh::From(Index::FIRST);
        self.free = Line::Empty;
        self.running = Line::Empty;
        self.ended = Line::Empty;
    }

    /// What runs in a place that was given out, while that is `serial`'s command.
    pub(crate) fn of(
        &self,
        at: RowIndex,
        serial: Serial,
    ) -> Option<(Index<CREDITS>, &Running<'m, B, SIZE, CREDITS, T>)> {
        let number = at.within();
        let (_, running) = number.entry(&self.places).runs()?;
        (running.serial == serial).then_some((number, running))
    }

    const fn ends(&mut self, chain: Chain) -> &mut Line<CREDITS> {
        match chain {
            Chain::Free => &mut self.free,
            Chain::Running => &mut self.running,
            Chain::Ended => &mut self.ended,
        }
    }

    /// `next` stands in `number` from here on: off the chain of what it was, whose command is let go where it lies,
    /// and behind the last on its own. Nothing else writes a used place.
    #[inline(always)]
    fn becomes<S: Stands<'m, B, SIZE, CREDITS, T>>(&mut self, number: Index<CREDITS>, next: S) {
        if let Some((chain, &links)) = number.entry(&self.places).stands() {
            self.link(links.previous, |before| before.next = links.next);
            self.link(links.next, |behind| behind.previous = links.previous);
            let line = self.ends(chain);
            *line = line.without(number, links);
        }
        let line = self.ends(S::CHAIN);
        let links;
        (*line, links) = line.push(number);
        self.link(links.previous, |last| last.next = number);
        self.link(links.next, |first| first.previous = number);
        *number.slot(&mut self.places) = next.at(links);
    }

    /// Change the links of the place `at`.
    fn link(&mut self, at: Index<CREDITS>, change: impl FnOnce(&mut Links<CREDITS>)) {
        // A place that was never used has none. No link names one but its own, as it is linked alone, and that is
        // written behind this: `Self::becomes` alone writes the links, and the place that they lie in.
        if let Some(links) = at.slot(&mut self.places).links() {
            change(links);
        }
    }

    /// End what runs in `number`, whose name is `whose`: its end waits there to be told.
    fn finish(
        &mut self,
        number: Index<CREDITS>,
        (serial, whose): (Serial, Whose<T, CREDITS>),
        outcome: Outcome,
    ) {
        let ended = Ended {
            serial,
            outcome,
            whose,
        };
        self.becomes(number, ended);
    }

    /// A free place, which [`Self::start`] takes.
    pub(crate) fn vacant(&self) -> Option<Vacant<CREDITS>> {
        self.free
            .head()
            .or(match self.fresh {
                Fresh::From(index) => Some(index),
                Fresh::Used => None,
            })
            .map(Vacant)
    }

    /// Run `command` as `serial`'s command in `vacant`.
    pub(crate) fn start(
        &mut self,
        vacant: Vacant<CREDITS>,
        serial: Serial,
        command: Command<'m, B, SIZE, CREDITS, T>,
    ) {
        let Vacant(number) = vacant;
        // With no freed place, the vacant one is the first never used.
        if self.free.head().is_none() {
            self.fresh = match self.fresh {
                Fresh::From(index) => index.next().map_or(Fresh::Used, Fresh::From),
                Fresh::Used => Fresh::Used,
            };
        }
        self.becomes(number, Running { serial, command });
    }

    /// End `serial`'s command in the place `at` as `outcome`, its block to `pool`. `None`: it does not run there.
    pub(crate) fn end(
        &mut self,
        at: RowIndex,
        serial: Serial,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Option<Protection> {
        let (number, Running { command, .. }) = self.of(at, serial)?;
        let (protection, whose) = (Protection::by(command.hop()), command.whose());
        self.finish(number, (serial, whose), outcome);
        // A sending command's block went home as its place let it go.
        pool.take_home();
        Some(protection)
    }

    /// The port took `serial`'s command in the place `at`: it ends here, its place frees with no end to tell, its
    /// block goes to `pool`, and what named it comes back. `None`: it does not run there.
    pub(crate) fn accepted(
        &mut self,
        at: RowIndex,
        serial: Serial,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Option<(Protection, Whose<T, CREDITS>)> {
        let (number, Running { command, .. }) = self.of(at, serial)?;
        let (protection, whose) = (Protection::by(command.hop()), command.whose());
        let stored = matches!(command, Command::Sending(_));
        self.becomes(number, Freed);
        if stored {
            // Its block went home as its place let it go.
            pool.take_home();
        }
        Some((protection, whose))
    }

    /// Show `judge` the running commands, oldest first, and end those it says. The blocks of the ended go home: the
    /// pool takes them as it looks ([`Pool::take_home`]).
    pub(crate) fn each(
        &mut self,
        mut judge: impl FnMut(&mut Command<'m, B, SIZE, CREDITS, T>) -> Verdict,
    ) -> Swept {
        let mut swept = Swept {
            ended: 0,
            protection: Protection::NoneHeld,
        };
        let mut at = self.running.head();
        // A chain is at most every place long.
        for _ in 0..CREDITS {
            let here = stands(at, |at| at.slot(&mut self.places), Place::runs_mut);
            let Some((number, (links, running))) = here else {
                break;
            };
            at = self.running.behind(links.next);
            match judge(&mut running.command) {
                Verdict::Stays => {}
                Verdict::Last => break,
                Verdict::Ends(outcome) => {
                    let named = (running.serial, running.command.whose());
                    swept.ended = swept.ended.saturating_add(1);
                    if running.command.hop().is_some() {
                        swept.protection = Protection::Ended;
                    }
                    self.finish(number, named, outcome);
                }
            }
        }
        swept
    }

    /// Every running command whose neighbor is `address` ends `outcome`.
    pub(crate) fn end_through(
        &mut self,
        address: Ipv4Address,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) {
        let swept = self.each(|command| match command.hop() {
            Some(hop) if hop == address => Verdict::Ends(outcome),
            _ => Verdict::Stays,
        });
        if swept.ended != 0 {
            pool.take_home();
        }
    }

    /// Whether a running command protects a neighbor.
    pub(crate) fn protects(&self) -> bool {
        self.running()
            .any(|(_, running)| running.command.hop().is_some())
    }

    /// Every running command ends `outcome`.
    pub(crate) fn end_all(&mut self, outcome: Outcome, pool: &mut Pool<'m, B, SIZE>) {
        if self.each(|_| Verdict::Ends(outcome)).ended != 0 {
            pool.take_home();
        }
    }

    /// The socket closed: that is told behind each end of its works.
    pub(crate) const fn close(&mut self) {
        self.close = Close::Untold;
    }

    /// The next end not yet told, oldest first, and the close's last: each is told once, and its place frees.
    pub(crate) fn tell(&mut self) -> Option<ToldEnd<T, CREDITS>> {
        let first = stands(self.ended.head(), |at| at.entry(&self.places), Place::ended);
        if let Some((number, &ended)) = first {
            let Ended {
                serial,
                outcome,
                whose,
            } = ended;
            self.becomes(number, Freed);
            return Some(ToldEnd::Work(number, serial, whose, outcome));
        }
        match core::mem::replace(&mut self.close, Close::Nothing) {
            Close::Untold => Some(ToldEnd::Closed),
            Close::Nothing => None,
        }
    }

    /// How many commands run.
    pub(crate) const fn count_running(&self) -> usize {
        self.running.count()
    }

    /// The running command at `at` of the running chain, or its first, with its number and what stands behind it;
    /// `None` where the chain is over.
    pub(crate) fn running_at(
        &self,
        at: Option<Index<CREDITS>>,
    ) -> Option<(
        Index<CREDITS>,
        &Running<'m, B, SIZE, CREDITS, T>,
        Option<Index<CREDITS>>,
    )> {
        let at = at.or(self.running.head());
        let (number, (links, running)) = stands(at, |at| at.entry(&self.places), Place::runs)?;
        Some((number, running, self.running.behind(links.next)))
    }

    /// Whether a running command goes through `address`.
    pub(crate) fn needs(&self, address: Ipv4Address) -> bool {
        self.running()
            .any(|(_, running)| running.command.hop() == Some(address))
    }

    /// The running commands, oldest first.
    pub(crate) fn running(
        &self,
    ) -> impl Iterator<Item = (Index<CREDITS>, &Running<'m, B, SIZE, CREDITS, T>)> + Clone + '_
    {
        let mut at = self.running.head();
        // A chain is at most every place long.
        (0..CREDITS).map_while(move |_| {
            let (number, running, next) = self.running_at(Some(at?))?;
            at = next;
            Some((number, running))
        })
    }

    /// Whether a command runs: the running chain has a head. Every place a
    /// walk of [`Self::running`] visits is on that chain.
    pub(crate) const fn runs(&self) -> bool {
        self.running.head().is_some()
    }

    /// Whether every place is free and no end waits to be told.
    pub(crate) fn idle(&self) -> bool {
        self.close == Close::Nothing && self.running.head().is_none() && self.ended.head().is_none()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::collections::{BTreeSet, VecDeque};
    use std::vec::Vec;

    use super::*;
    use crate::block::Group;
    use crate::serial::Serials;

    const PLACES: usize = 3;
    const NEIGHBOR: Ipv4Address = Ipv4Address::new([192, 0, 2, 1]);

    fn declared<'m, B, const CREDITS: usize>(
        tag: u8,
        hop: Option<Ipv4Address>,
    ) -> Command<'m, B, 64, CREDITS, u8> {
        Command::Declared(Declared {
            remote: Remote {
                address: NEIGHBOR,
                port: 9,
            },
            length: DatagramSize::LEAST,
            waits: Waits {
                since: Instant::from_micros(0),
                patience: Duration::from_secs(1),
            },
            hop,
            tag,
        })
    }

    /// What the socket's machine asks of its places.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        Start,
        End(usize),
        Accepted(usize),
        /// Of the two declared ones, those whose bit is set are stale.
        Withdraw(u8),
        Through,
        All,
        Close,
        Tell,
    }

    const STEPS: [Step; 14] = [
        Step::Start,
        Step::End(0),
        Step::End(1),
        Step::End(2),
        Step::Accepted(0),
        Step::Accepted(1),
        Step::Accepted(2),
        Step::Withdraw(1),
        Step::Withdraw(2),
        Step::Withdraw(3),
        Step::Through,
        Step::All,
        Step::Close,
        Step::Tell,
    ];

    /// The number, the serial and, of an ended one, the outcome.
    type Told = (usize, Serial, Outcome);

    /// What the places should be, kept by lists. The command in the last place is a stored one with a block, and
    /// those in the first and the last go through the neighbor.
    #[derive(Debug, Default)]
    struct Expected {
        fresh: usize,
        free: VecDeque<usize>,
        running: Vec<(usize, Serial)>,
        ended: VecDeque<Told>,
        closed: bool,
    }

    impl Expected {
        /// What of it says what may come next.
        fn key(&self) -> (usize, Vec<usize>, Vec<usize>, Vec<usize>, bool) {
            (
                self.fresh,
                self.free.iter().copied().collect(),
                self.running.iter().map(|(number, _)| *number).collect(),
                self.ended.iter().map(|(number, ..)| *number).collect(),
                self.closed,
            )
        }

        fn vacant(&self) -> Option<usize> {
            let fresh = (self.fresh < PLACES).then_some(self.fresh);
            self.free.front().copied().or(fresh)
        }

        /// Those that `goes` names end, the oldest first: how many.
        fn ends(&mut self, outcome: Outcome, goes: impl Fn(usize) -> bool) -> usize {
            let before = self.ended.len();
            self.running.retain(|&(number, serial)| {
                if goes(number) {
                    self.ended.push_back((number, serial, outcome));
                }
                !goes(number)
            });
            self.ended.len() - before
        }
    }

    fn whose(number: usize) -> Whose<u8, PLACES> {
        match number {
            2 => Whose::Credit(Index::new(number).unwrap()),
            _ => Whose::Produced(u8::try_from(number).unwrap()),
        }
    }

    fn held(number: usize) -> Protection {
        match number {
            1 => Protection::NoneHeld,
            _ => Protection::Ended,
        }
    }

    type Three<'m, B> = Places<'m, B, 64, PLACES, u8>;

    /// The numbers of `chain`, along its links in both directions, each place in the chain's state.
    fn along<B>(places: &Three<'_, B>, chain: Chain, line: Line<PLACES>) -> Vec<usize> {
        let mut numbers = Vec::new();
        let mut at = line.head();
        while let Some(number) = at {
            let (stands, links) = number.entry(&places.places).stands().unwrap();
            assert_eq!(stands, chain);
            let (_, behind) = links.next.entry(&places.places).stands().unwrap();
            assert_eq!(behind.previous, number);
            numbers.push(number.get());
            assert!(numbers.len() <= PLACES, "it comes round to its first");
            at = line.behind(links.next);
            let Line::Of { tail, .. } = line else {
                panic!("a line with a head is not empty");
            };
            assert_eq!(at.is_none(), number == tail);
        }
        assert_eq!(line.count(), numbers.len());
        numbers
    }

    fn is_as<B>(places: &Three<'_, B>, expected: &Expected, free: usize) {
        let (fresh, left, runs, ends, closed) = expected.key();
        assert_eq!(along(places, Chain::Free, places.free), left);
        assert_eq!(along(places, Chain::Running, places.running), runs);
        assert_eq!(along(places, Chain::Ended, places.ended), ends);
        let never = |place: &&Place<'_, B, 64, PLACES, u8>| place.stands().is_none();
        assert_eq!(
            places.places.iter().rev().take_while(never).count(),
            PLACES - fresh
        );

        let walked = places
            .running()
            .map(|(number, running)| (number.get(), running.serial));
        assert!(walked.eq(expected.running.iter().copied()));
        assert_eq!(
            places.vacant().map(|it| it.number().get()),
            expected.vacant()
        );
        assert_eq!(places.count_running(), runs.len());
        assert_eq!(places.runs(), !runs.is_empty());
        assert_eq!(places.idle(), runs.is_empty() && ends.is_empty() && !closed);
        let through = runs.iter().any(|number| *number != 1);
        assert_eq!(
            (places.protects(), places.needs(NEIGHBOR)),
            (through, through)
        );
        // The block is out while its command runs, and no longer.
        assert_eq!(free, usize::from(!runs.contains(&2)));
    }

    /// Go `path` from empty places, and compare behind each step.
    fn go(path: &[Step]) -> Expected {
        crate::with_local_network(|right| {
            let mut storage = crate::BlockStorage::<64, 1>::uninit();
            let (pool, _brand) = crate::claim(right, &mut storage);
            let mut pool = pool.plain();
            let mut places = Three::new();
            let mut expected = Expected::default();
            let mut serials = Serials::new();
            // The last command of each place: a name that is over names nothing.
            let mut last = [serials.next(); PLACES];
            is_as(&places, &expected, pool.free());
            for step in path {
                match *step {
                    Step::Start => {
                        let Some(vacant) = places.vacant() else {
                            continue;
                        };
                        let number = vacant.number().get();
                        let serial = serials.next();
                        let command = match number {
                            2 => Command::Sending(Sending {
                                remote: Remote {
                                    address: NEIGHBOR,
                                    port: 9,
                                },
                                block: pool.take_as(Group::shared()).unwrap(),
                                waits: Waits {
                                    since: Instant::from_micros(0),
                                    patience: Duration::from_secs(1),
                                },
                                hop: Some(NEIGHBOR),
                                credit: Index::new(number).unwrap(),
                            }),
                            _ => declared(
                                u8::try_from(number).unwrap(),
                                (number == 0).then_some(NEIGHBOR),
                            ),
                        };
                        places.start(vacant, serial, command);
                        if expected.free.pop_front().is_none() {
                            expected.fresh += 1;
                        }
                        expected.running.push((number, serial));
                        last[number] = serial;
                    }
                    Step::End(number) => {
                        let at = Index::<PLACES>::new(number).unwrap().erased();
                        let ended = places.end(at, last[number], Outcome::Unreachable, &mut pool);
                        let ends = expected.ends(Outcome::Unreachable, |it| it == number);
                        assert_eq!(ended, (ends == 1).then_some(held(number)));
                    }
                    Step::Accepted(number) => {
                        let at = Index::<PLACES>::new(number).unwrap().erased();
                        let went = places.accepted(at, last[number], &mut pool);
                        let runs = expected.running.iter().any(|(it, _)| *it == number);
                        assert_eq!(went, runs.then_some((held(number), whose(number))));
                        if runs {
                            expected.running.retain(|(it, _)| *it != number);
                            expected.free.push_back(number);
                        }
                    }
                    Step::Withdraw(stale) => {
                        let is_stale = |tag: u8| stale & (1 << tag) != 0;
                        let swept = places.each(|command| match command {
                            Command::Declared(declared) if is_stale(declared.tag) => {
                                Verdict::Ends(Outcome::Declined)
                            }
                            _ => Verdict::Stays,
                        });
                        let through = expected.running.iter().any(|(it, _)| *it == 0);
                        let ended = expected.ends(Outcome::Declined, |it| {
                            it != 2 && is_stale(u8::try_from(it).unwrap())
                        });
                        let protection = if through && is_stale(0) {
                            Protection::Ended
                        } else {
                            Protection::NoneHeld
                        };
                        assert_eq!(swept, Swept { ended, protection });
                    }
                    Step::Through => {
                        places.end_through(NEIGHBOR, Outcome::Unreachable, &mut pool);
                        expected.ends(Outcome::Unreachable, |it| it != 1);
                    }
                    Step::All => {
                        places.end_all(Outcome::Closed, &mut pool);
                        expected.ends(Outcome::Closed, |_| true);
                    }
                    Step::Close => {
                        places.close();
                        expected.closed = true;
                    }
                    Step::Tell => {
                        let told = match expected.ended.pop_front() {
                            Some((number, serial, outcome)) => {
                                expected.free.push_back(number);
                                let at = Index::new(number).unwrap();
                                Some(ToldEnd::Work(at, serial, whose(number), outcome))
                            }
                            None => {
                                core::mem::take(&mut expected.closed).then_some(ToldEnd::Closed)
                            }
                        };
                        assert_eq!(places.tell(), told);
                    }
                }
                is_as(&places, &expected, pool.free());
            }
            // As new ones, whatever they were.
            places.begins();
            is_as(
                &places,
                &Expected::default(),
                pool.free() + pool.take_home(),
            );
            expected
        })
    }

    /// **Every order of what may happen to three places.** Each state that any order leads to is reached, and each
    /// step is made from it. Behind every step each used place is on the chain of its state and on no other, every
    /// command that was started has had one end or runs, and a name that is over names nothing.
    #[test]
    fn every_order_keeps_each_place_on_the_chain_of_its_state() {
        let mut reached = BTreeSet::from([Expected::default().key()]);
        let mut paths = VecDeque::from([Vec::new()]);
        while let Some(path) = paths.pop_front() {
            for step in STEPS {
                let mut path = path.clone();
                path.push(step);
                if reached.insert(go(&path).key()) {
                    paths.push_back(path);
                }
            }
        }
        // How many ways the used places lie on three chains in some order, for three of them, two, one and none,
        // each with the close told or not.
        assert_eq!(reached.len(), 2 * (60 + 12 + 3 + 1));
    }

    /// A socket of more places than an octet counts is counted to its last command.
    #[test]
    fn a_long_chain_is_counted_to_its_last() {
        const CREDITS: usize = 300;
        let mut places = Places::<'static, (), 64, CREDITS, u8>::new();
        let mut serials = Serials::new();
        for started in 1..=CREDITS {
            let vacant = places.vacant().unwrap();
            places.start(vacant, serials.next(), declared(0, None));
            assert_eq!(places.count_running(), started);
        }
        for left in (0..CREDITS).rev() {
            let mut first = Verdict::Ends(Outcome::Accepted);
            places.each(|_| core::mem::replace(&mut first, Verdict::Last));
            assert_eq!(places.count_running(), left);
        }
    }
}
