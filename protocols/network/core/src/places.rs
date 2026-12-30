//! A socket's command places: each work's one record, and the chains that
//! index the records by state.
//!
//! A place is the only record of its work: its data source (a block, or a
//! producer's declared length), its generation (the serial) and its state.
//! Every place that was used is on exactly one chain, as it is free,
//! running or ended and not yet told: the chain follows the state, and only a
//! transition here moves it. So a place is never on two chains, an end is
//! told once, and a walk over running or ended work reads only that work.
//! An end that is told frees its place, and what the work was named by goes
//! with it ([`Whose`]): nobody holds a right to a place that is free.
//! A chain holds place numbers; who reads one checks the generation, that of
//! a [`WorkId`](crate::WorkId).

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, RowIndex};
use oer_protocols_network_wire::address::Ipv4Address;

use crate::block::{Block, Pool};
use crate::machine::{DatagramSize, Outcome, Remote, TagState};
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

#[derive(Debug)]
pub(crate) enum Run<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    Sending(Sending<'m, B, SIZE, CREDITS>),
    Declared(Declared<T>),
    /// Its end, not told yet.
    Ended {
        outcome: Outcome,
        whose: Whose<T, CREDITS>,
    },
}

impl<B, const SIZE: usize, const CREDITS: usize, T: Copy> Run<'_, B, SIZE, CREDITS, T> {
    /// What named it.
    pub(crate) const fn whose(&self) -> Whose<T, CREDITS> {
        match self {
            Self::Sending(sending) => Whose::Credit(sending.credit),
            Self::Declared(declared) => Whose::Produced(declared.tag),
            Self::Ended { whose, .. } => *whose,
        }
    }

    /// The neighbor running work goes through, which it protects.
    pub(crate) const fn hop(&self) -> Option<Ipv4Address> {
        match self {
            Self::Sending(Sending { hop, .. }) | Self::Declared(Declared { hop, .. }) => *hop,
            Self::Ended { .. } => None,
        }
    }

    /// How long running work may wait.
    pub(crate) const fn waits(&self) -> Option<&Waits> {
        match self {
            Self::Sending(Sending { waits, .. }) | Self::Declared(Declared { waits, .. }) => {
                Some(waits)
            }
            Self::Ended { .. } => None,
        }
    }

    pub(crate) const fn running(&self) -> bool {
        matches!(self, Self::Sending(_) | Self::Declared(_))
    }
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

    const fn tail(self) -> Option<Index<CREDITS>> {
        match self {
            Self::Empty => None,
            Self::Of { tail, .. } => Some(tail),
        }
    }

    /// With `number` behind its tail.
    const fn push(self, number: Index<CREDITS>) -> Self {
        match self {
            Self::Empty => Self::Of {
                head: number,
                tail: number,
                count: 1,
            },
            Self::Of { head, count, .. } => Self::Of {
                head,
                tail: number,
                count: count.saturating_add(1),
            },
        }
    }

    /// Without a place whose neighbors were `previous` and `next`.
    const fn without(self, previous: Option<Index<CREDITS>>, next: Option<Index<CREDITS>>) -> Self {
        match (self, previous, next) {
            (Self::Empty, _, _) | (_, None, None) => Self::Empty,
            (Self::Of { tail, count, .. }, None, Some(head)) => Self::Of {
                head,
                tail,
                count: count.saturating_sub(1),
            },
            (Self::Of { head, count, .. }, Some(tail), None) => Self::Of {
                head,
                tail,
                count: count.saturating_sub(1),
            },
            (Self::Of { head, tail, count }, Some(_), Some(_)) => Self::Of {
                head,
                tail,
                count: count.saturating_sub(1),
            },
        }
    }
}

/// Where a place stands among the chains. `Off` is a zero octet, as `Free` is of a [`PlaceState`]: an empty
/// table is one stretch of zeroes then, and is written where the core stays. One that is not is built on the
/// stack and moved, whatever its length.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
enum Link<const CREDITS: usize> {
    Off,
    /// On `chain`, between these; none at its end.
    On {
        chain: Chain,
        previous: Option<Index<CREDITS>>,
        next: Option<Index<CREDITS>>,
    },
}

/// What a place holds: nothing, or one command with its number, and its work or its end.
/// Nothing is a zero octet ([`Link`]).
#[derive(Debug)]
#[repr(u8)]
pub(crate) enum PlaceState<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    Free,
    Occupied(Occupied<'m, B, SIZE, CREDITS, T>),
}

/// One command in its place.
#[derive(Debug)]
pub(crate) struct Occupied<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    pub(crate) serial: Serial,
    pub(crate) run: Run<'m, B, SIZE, CREDITS, T>,
}

/// One command's place: what it runs and, after, its end until it is told.
#[derive(Debug)]
pub(crate) struct Place<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    state: PlaceState<'m, B, SIZE, CREDITS, T>,
    link: Link<CREDITS>,
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T: Copy> Place<'m, B, SIZE, CREDITS, T> {
    const fn new() -> Self {
        Self {
            state: PlaceState::Free,
            link: Link::Off,
        }
    }

    /// The command it holds.
    const fn occupied(&self) -> Option<&Occupied<'m, B, SIZE, CREDITS, T>> {
        match &self.state {
            PlaceState::Free => None,
            PlaceState::Occupied(occupied) => Some(occupied),
        }
    }

    /// Its command's number, while it holds one.
    pub(crate) const fn serial(&self) -> Option<Serial> {
        match self.occupied() {
            Some(occupied) => Some(occupied.serial),
            None => None,
        }
    }

    /// Whether it holds `serial`'s command.
    fn holds(&self, serial: Serial) -> bool {
        self.serial() == Some(serial)
    }

    /// The chain it is on.
    const fn chain(&self) -> Option<Chain> {
        match self.link {
            Link::Off => None,
            Link::On { chain, .. } => Some(chain),
        }
    }

    /// The place behind it on its chain.
    const fn next(&self) -> Option<Index<CREDITS>> {
        match self.link {
            Link::Off => None,
            Link::On { next, .. } => next,
        }
    }

    /// Its command's work or its end, while it holds one.
    pub(crate) const fn run(&self) -> Option<&Run<'m, B, SIZE, CREDITS, T>> {
        match self.occupied() {
            Some(occupied) => Some(&occupied.run),
            None => None,
        }
    }

    /// Whether its command runs.
    fn running(&self) -> bool {
        self.run().is_some_and(Run::running)
    }

    /// The neighbor its running command goes through.
    fn hop(&self) -> Option<Ipv4Address> {
        self.run().and_then(Run::hop)
    }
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
            places: [const { Place::new() }; CREDITS],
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
            *place = Place::new();
        }
        self.close = Close::Nothing;
        self.fresh = Fresh::From(Index::FIRST);
        self.free = Line::Empty;
        self.running = Line::Empty;
        self.ended = Line::Empty;
    }

    /// A place by its number.
    pub(crate) fn get(&self, number: Index<CREDITS>) -> &Place<'m, B, SIZE, CREDITS, T> {
        number.entry(&self.places)
    }

    /// A place that was given out, while it holds `serial`'s command.
    pub(crate) fn of(
        &self,
        at: RowIndex,
        serial: Serial,
    ) -> Option<(Index<CREDITS>, &Place<'m, B, SIZE, CREDITS, T>)> {
        let number = at.within();
        let place = self.get(number);
        place.holds(serial).then_some((number, place))
    }

    fn get_mut(&mut self, number: Index<CREDITS>) -> &mut Place<'m, B, SIZE, CREDITS, T> {
        number.slot(&mut self.places)
    }

    const fn ends(&mut self, chain: Chain) -> &mut Line<CREDITS> {
        match chain {
            Chain::Free => &mut self.free,
            Chain::Running => &mut self.running,
            Chain::Ended => &mut self.ended,
        }
    }

    /// Put `number` at `chain`'s tail. It is on no chain.
    fn push(&mut self, chain: Chain, number: Index<CREDITS>) {
        let line = *self.ends(chain);
        self.get_mut(number).link = Link::On {
            chain,
            previous: line.tail(),
            next: None,
        };
        if let Some(Link::On { next, .. }) = self.link_of(line.tail()) {
            *next = Some(number);
        }
        *self.ends(chain) = line.push(number);
    }

    /// Take the first place off `chain`. The chain's head moves at every call,
    /// to the place behind it or to nothing, whatever the place says of its
    /// link: a loop that takes until nothing is left ends.
    fn take_first(&mut self, chain: Chain) -> Option<Index<CREDITS>> {
        let Line::Of { head, tail, count } = *self.ends(chain) else {
            return None;
        };
        let next =
            self.link_of(Some(head))
                .and_then(|link| match core::mem::replace(link, Link::Off) {
                    Link::On { next, .. } => next,
                    Link::Off => None,
                });
        *self.ends(chain) = match next {
            Some(head) => Line::Of {
                head,
                tail,
                count: count.saturating_sub(1),
            },
            None => Line::Empty,
        };
        if let Some(Link::On { previous, .. }) = self.link_of(next) {
            *previous = None;
        }
        Some(head)
    }

    /// Take `number` off the chain it is on, if any, wherever it stands
    /// there.
    fn unlink(&mut self, number: Index<CREDITS>) {
        let place = self.get_mut(number);
        let Link::On {
            chain,
            previous,
            next,
        } = place.link
        else {
            return;
        };
        place.link = Link::Off;
        if let Some(Link::On { next: after, .. }) = self.link_of(previous) {
            *after = next;
        }
        if let Some(Link::On {
            previous: before, ..
        }) = self.link_of(next)
        {
            *before = previous;
        }
        let line = self.ends(chain);
        *line = line.without(previous, next);
    }

    /// The link of the place `number`, if there is one.
    fn link_of(&mut self, number: Option<Index<CREDITS>>) -> Option<&mut Link<CREDITS>> {
        Some(&mut self.get_mut(number?).link)
    }

    /// Nothing is in `number` any more: its place frees.
    fn free(&mut self, number: Index<CREDITS>) {
        self.get_mut(number).state = PlaceState::Free;
        self.relink(number, Chain::Free);
    }

    /// `run` is the command of `serial` in `number` from here on, written where it stays, and goes on the running
    /// chain.
    #[inline(always)]
    fn occupy(
        &mut self,
        number: Index<CREDITS>,
        serial: Serial,
        run: Run<'m, B, SIZE, CREDITS, T>,
    ) {
        self.get_mut(number).state = PlaceState::Occupied(Occupied { serial, run });
        self.relink(number, Chain::Running);
    }

    /// Put `number` on `to`, off the chain it was on.
    fn relink(&mut self, number: Index<CREDITS>, to: Chain) {
        if self.get(number).chain() != Some(to) {
            self.unlink(number);
            self.push(to, number);
        }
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

    /// Run `run` as `serial`'s command in `vacant`.
    pub(crate) fn start(
        &mut self,
        vacant: Vacant<CREDITS>,
        serial: Serial,
        run: Run<'m, B, SIZE, CREDITS, T>,
    ) {
        let Vacant(number) = vacant;
        // With no freed place, the vacant one is the first never used.
        if self.free.head().is_none() {
            self.fresh = match self.fresh {
                Fresh::From(index) => index.next().map_or(Fresh::Used, Fresh::From),
                Fresh::Used => Fresh::Used,
            };
        }
        self.occupy(number, serial, run);
    }

    /// End the command in `number` as `outcome`, if it runs, its block to
    /// `pool`.
    pub(crate) fn end(
        &mut self,
        number: Index<CREDITS>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Protection {
        let protection = Protection::by(self.get(number).hop());
        self.end_running(number, outcome, pool);
        protection
    }

    /// As [`Self::end`], for who does not ask of the protection.
    fn end_running(
        &mut self,
        number: Index<CREDITS>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) {
        if self.get(number).running() {
            // A sending command's block goes home as its place lets it go.
            self.finish(number, outcome);
            pool.take_home();
        }
    }

    /// Running work in `number` may wait for `patience` since it was accepted.
    pub(crate) fn be_patient(&mut self, number: Index<CREDITS>, patience: Duration) {
        if let Place {
            state:
                PlaceState::Occupied(Occupied {
                    run: Run::Sending(Sending { waits, .. }) | Run::Declared(Declared { waits, .. }),
                    ..
                }),
            ..
        } = self.get_mut(number)
        {
            waits.patience = patience;
        }
    }

    /// End declared work in `number` as `outcome`: it holds no block.
    pub(crate) fn end_declared(&mut self, number: Index<CREDITS>, outcome: Outcome) -> Protection {
        let Some(Run::Declared(declared)) = self.get(number).run() else {
            return Protection::NoneHeld;
        };
        let protection = Protection::by(declared.hop);
        self.finish(number, outcome);
        protection
    }

    /// The port took what `number` runs: it ends here, its place frees with no end to tell, its block goes to
    /// `pool`, and what named it comes back. `None`: nothing ran there.
    pub(crate) fn accepted(
        &mut self,
        number: Index<CREDITS>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> (Protection, Option<Whose<T, CREDITS>>) {
        let Some(run) = self.get(number).run().filter(|run| run.running()) else {
            return (Protection::NoneHeld, None);
        };
        let (protection, whose) = (Protection::by(run.hop()), run.whose());
        let stored = matches!(run, Run::Sending(_));
        self.free(number);
        if stored {
            // Its block went home as its place let it go.
            pool.take_home();
        }
        (protection, Some(whose))
    }

    /// End `Declined` every declared command whose tag `state` says is stale:
    /// how many ended.
    pub(crate) fn withdraw_declared(
        &mut self,
        mut state: impl FnMut(&T) -> TagState,
    ) -> (usize, Protection) {
        let (mut ended, mut protection) = (0_usize, Protection::NoneHeld);
        let mut at = self.running.head();
        for _ in 0..=CREDITS {
            let Some(number) = at else {
                break;
            };
            let place = self.get(number);
            at = place.next();
            let stale = match place.run() {
                Some(Run::Declared(declared)) => state(&declared.tag) == TagState::Stale,
                _ => false,
            };
            if stale {
                ended = ended.saturating_add(1);
                if self.end_declared(number, Outcome::Declined) == Protection::Ended {
                    protection = Protection::Ended;
                }
            }
        }
        (ended, protection)
    }

    /// End the command: its end waits in its place, on the ended chain, to be told. What the command had is let go
    /// where it lies, its block among it.
    fn finish(&mut self, number: Index<CREDITS>, outcome: Outcome) {
        let PlaceState::Occupied(occupied) = &mut self.get_mut(number).state else {
            return;
        };
        let whose = occupied.run.whose();
        occupied.run = Run::Ended { outcome, whose };
        self.relink(number, Chain::Ended);
    }

    /// Every running command whose neighbor is `address` ends `outcome`.
    pub(crate) fn end_through(
        &mut self,
        address: Option<Ipv4Address>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) {
        let mut at = self.running.head();
        for _ in 0..=CREDITS {
            let Some(number) = at else {
                break;
            };
            let place = self.get(number);
            at = place.next();
            if address.is_none_or(|address| place.hop() == Some(address)) {
                self.end_running(number, outcome, pool);
            }
        }
    }

    /// Whether a running command protects a neighbor.
    pub(crate) fn protects(&self) -> bool {
        self.running().any(|(_, place)| place.hop().is_some())
    }

    /// Every running command ends `outcome`.
    pub(crate) fn end_all(&mut self, outcome: Outcome, pool: &mut Pool<'m, B, SIZE>) {
        self.end_through(None, outcome, pool);
    }

    /// The socket closed: that is told behind each end of its works.
    pub(crate) const fn close(&mut self) {
        self.close = Close::Untold;
    }

    /// The next end not yet told, oldest first, and the close's last: each is told once, and its place frees.
    pub(crate) fn tell(&mut self) -> Option<ToldEnd<T, CREDITS>> {
        while let Some(number) = self.take_first(Chain::Ended) {
            let ended = match self.get(number).occupied() {
                Some(Occupied {
                    serial,
                    run: Run::Ended { outcome, whose },
                }) => Some(ToldEnd::Work(number, *serial, *whose, *outcome)),
                _ => None,
            };
            // A place without an end has none to tell.
            if ended.is_some() {
                self.free(number);
                return ended;
            }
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

    /// The oldest running command's place: the running chain's head.
    pub(crate) const fn first_running(&self) -> Option<Index<CREDITS>> {
        self.running.head()
    }

    /// The running command after `number`'s on the running chain, with
    /// `number`'s place.
    pub(crate) fn running_at(
        &self,
        number: Index<CREDITS>,
    ) -> (&Place<'m, B, SIZE, CREDITS, T>, Option<Index<CREDITS>>) {
        let place = self.get(number);
        (place, place.next())
    }

    /// Whether a running command goes through `address`.
    pub(crate) fn needs(&self, address: Ipv4Address) -> bool {
        self.running()
            .any(|(_, place)| place.run().and_then(Run::hop) == Some(address))
    }

    /// The running commands, oldest first.
    pub(crate) fn running(
        &self,
    ) -> impl Iterator<Item = (Index<CREDITS>, &Place<'m, B, SIZE, CREDITS, T>)> + Clone + '_ {
        let mut at = self.running.head();
        // A chain is at most every place long.
        (0..=CREDITS).map_while(move |_| {
            let number = at?;
            let place = self.get(number);
            at = place.next();
            Some((number, place))
        })
    }

    /// Whether a command runs: the running chain has a head. Every place a
    /// walk of [`Self::running`] visits is on that chain.
    pub(crate) const fn runs(&self) -> bool {
        self.running.head().is_some()
    }

    /// Whether every place is free and no end waits to be told.
    pub(crate) fn idle(&self) -> bool {
        self.close == Close::Nothing
            && self
                .places
                .iter()
                .all(|place| matches!(place.state, PlaceState::Free))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::Serials;

    type TestPlaces = Places<'static, (), 64, 2, u8>;

    fn declared<'m, B, const CREDITS: usize>(tag: u8) -> Run<'m, B, 64, CREDITS, u8> {
        Run::Declared(Declared {
            remote: Remote {
                address: Ipv4Address::new([192, 0, 2, 1]),
                port: 9,
            },
            length: DatagramSize::LEAST,
            waits: Waits {
                since: Instant::from_micros(0),
                patience: Duration::from_secs(1),
            },
            hop: None,
            tag,
        })
    }

    /// The end of the work `tag` in a place, as it is told.
    fn end<const CREDITS: usize>(
        (number, serial): (Index<CREDITS>, Serial),
        tag: u8,
        outcome: Outcome,
    ) -> Option<ToldEnd<u8, CREDITS>> {
        Some(ToldEnd::Work(number, serial, Whose::Produced(tag), outcome))
    }

    /// A free place holds no number; a started one its command's; an ended
    /// one keeps it with its end until that is told, and the place is free again.
    #[test]
    fn a_place_holds_a_number_only_while_it_holds_a_command() {
        let mut places = TestPlaces::new();
        let mut serials = Serials::new();
        let vacant = places.vacant().unwrap();
        let number = vacant.number();
        assert_eq!(places.get(number).serial(), None);
        let serial = serials.next();
        places.start(vacant, serial, declared(7));
        assert_eq!(places.get(number).serial(), Some(serial));
        assert!(places.get(number).running());
        assert_eq!(
            places.end_declared(number, Outcome::Accepted),
            Protection::NoneHeld
        );
        // The end waits with its number, and is told once.
        assert_eq!(places.get(number).serial(), Some(serial));
        assert_eq!(places.tell(), end((number, serial), 7, Outcome::Accepted));
        assert_eq!(places.tell(), None);
        assert_eq!(places.get(number).serial(), None);
        assert!(places.idle());
    }

    /// The numbers on the ended chain, from its head.
    fn on_ended<const CREDITS: usize>(
        places: &Places<'static, (), 64, CREDITS, u8>,
    ) -> impl Iterator<Item = Index<CREDITS>> {
        let mut at = places.ended.head();
        (0..=CREDITS).map_while(move |_| {
            let number = at?;
            at = places.get(number).next();
            Some(number)
        })
    }

    /// A socket of more places than an octet counts is counted to its last command.
    #[test]
    fn a_long_chain_is_counted_to_its_last() {
        const CREDITS: usize = 300;
        let mut places = Places::<'static, (), 64, CREDITS, u8>::new();
        let mut serials = Serials::new();
        for started in 1..=CREDITS {
            let vacant = places.vacant().unwrap();
            places.start(vacant, serials.next(), declared(0));
            assert_eq!(places.count_running(), started);
        }
        for left in (0..CREDITS).rev() {
            let number = places.first_running().unwrap();
            places.end_declared(number, Outcome::Accepted);
            assert_eq!(places.count_running(), left);
        }
    }

    /// Each telling shortens the ended chain by its head, and after as many
    /// as there are credits it is empty.
    #[test]
    fn each_telling_shortens_the_chain_until_it_is_empty() {
        const CREDITS: usize = 5;
        let mut places = Places::<'static, (), 64, CREDITS, u8>::new();
        let mut serials = Serials::new();
        let started = [0, 1, 2, 3, 4].map(|tag| {
            let vacant = places.vacant().unwrap();
            let number = vacant.number();
            let serial = serials.next();
            places.start(vacant, serial, declared(tag));
            (number, serial)
        });
        // They end in another order than they began.
        let ended = [3, 0, 4, 1, 2].map(|at: usize| started[at]);
        for (number, _) in ended {
            places.end_declared(number, Outcome::Accepted);
        }
        for told in 0..CREDITS {
            let left = ended[told..].iter().map(|&(number, _)| number);
            assert!(on_ended(&places).eq(left));
            let tag = u8::try_from([3, 0, 4, 1, 2][told]).unwrap();
            assert_eq!(places.tell(), end(ended[told], tag, Outcome::Accepted));
        }
        assert_eq!(on_ended(&places).next(), None);
        assert!(matches!(places.ended, Line::Empty));
        assert_eq!(places.tell(), None);
        // The chain serves again.
        let vacant = places.vacant().unwrap();
        let (number, serial) = (vacant.number(), serials.next());
        places.start(vacant, serial, declared(1));
        places.end_declared(number, Outcome::Accepted);
        assert_eq!(places.tell(), end((number, serial), 1, Outcome::Accepted));
        assert_eq!(places.tell(), None);
    }

    /// The head moves whatever its place says of its link: one that says it
    /// is on no chain is told once, and not for ever.
    #[test]
    fn a_head_that_says_it_is_on_no_chain_is_taken_too() {
        let mut places = TestPlaces::new();
        let vacant = places.vacant().unwrap();
        let (number, serial) = (vacant.number(), Serials::new().next());
        places.start(vacant, serial, declared(1));
        places.end_declared(number, Outcome::Accepted);
        places.get_mut(number).link = Link::Off;
        assert_eq!(places.tell(), end((number, serial), 1, Outcome::Accepted));
        assert_eq!(places.tell(), None);
    }

    /// What the port took frees its place with no end to tell, and gives back what named it, once.
    #[test]
    fn an_accepted_command_frees_its_place_and_gives_its_name() {
        crate::with_local_network(|right| {
            let mut storage = crate::BlockStorage::<64, 2>::uninit();
            let (pool, _brand) = crate::claim(right, &mut storage);
            let mut pool = pool.plain();
            let mut places = Places::<'_, _, 64, 2, u8>::new();
            let vacant = places.vacant().unwrap();
            let number = vacant.number();
            places.start(vacant, Serials::new().next(), declared(1));
            let given = Some(Whose::Produced(1));
            assert_eq!(
                places.accepted(number, &mut pool),
                (Protection::NoneHeld, given)
            );
            assert!(places.idle());
            assert_eq!(places.tell(), None);
            assert_eq!(
                places.accepted(number, &mut pool),
                (Protection::NoneHeld, None)
            );
        });
    }

    /// The close is told behind the ends of the works, whenever they came, and once.
    #[test]
    fn the_close_is_told_last_and_once() {
        let mut places = TestPlaces::new();
        let vacant = places.vacant().unwrap();
        let (number, serial) = (vacant.number(), Serials::new().next());
        places.start(vacant, serial, declared(5));
        places.close();
        places.end_declared(number, Outcome::Closed);
        assert!(!places.idle());
        assert_eq!(places.tell(), end((number, serial), 5, Outcome::Closed));
        assert!(!places.idle());
        assert_eq!(places.tell(), Some(ToldEnd::Closed));
        assert_eq!(places.tell(), None);
        assert!(places.idle());
    }

    /// A command that ended keeps its outcome: ending it again moves
    /// nothing, as only a running command ends.
    #[test]
    fn an_ended_command_keeps_its_outcome_when_ended_again() {
        crate::with_local_network(|right| {
            let mut storage = crate::BlockStorage::<64, 2>::uninit();
            let (pool, _brand) = crate::claim(right, &mut storage);
            let mut pool = pool.plain();
            let mut places = Places::<'_, _, 64, 2, u8>::new();
            let serial = Serials::new().next();
            let vacant = places.vacant().unwrap();
            let number = vacant.number();
            places.start(vacant, serial, declared(3));
            places.end_declared(number, Outcome::Accepted);
            assert_eq!(
                places.end(number, Outcome::Unreachable, &mut pool),
                Protection::NoneHeld
            );
            assert_eq!(places.tell(), end((number, serial), 3, Outcome::Accepted));
        });
    }
}
