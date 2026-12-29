//! A socket's command places: each work's one record, and the chains that
//! index the records by state.
//!
//! A place is the only record of its work: its data source (a block, or a
//! producer's declared length), its generation (the serial) and its state.
//! Every place but the close's is on exactly one chain while it is free,
//! running or ended and not yet told, and on none once its end was told and
//! its result waits for its holder: the chain follows the state, and only a
//! transition here moves it. So a place is never on two chains, an end is
//! told once, and a walk over running or ended work reads only that work.
//! A chain holds place numbers; who reads one checks the generation against
//! its own right, a [`CommandId`](crate::CommandId).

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
pub(crate) struct Sending<'m, B, const SIZE: usize> {
    pub(crate) remote: Remote,
    pub(crate) block: Block<'m, B, SIZE>,
    pub(crate) waits: Waits,
    /// The neighbor it goes through; broadcast has none. Its station address
    /// is read when the frame is built, so a change reaches a waiting datagram.
    pub(crate) hop: Option<Ipv4Address>,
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
pub(crate) enum Run<'m, B, const SIZE: usize, T> {
    Sending(Sending<'m, B, SIZE>),
    Declared(Declared<T>),
    /// A command's result.
    Finished(Outcome),
    /// A declared work's result, with its tag.
    Ended {
        outcome: Outcome,
        tag: T,
    },
}

impl<B, const SIZE: usize, T> Run<'_, B, SIZE, T> {
    /// The neighbor running work goes through, which it protects.
    pub(crate) const fn hop(&self) -> Option<Ipv4Address> {
        match self {
            Self::Sending(Sending { hop, .. }) | Self::Declared(Declared { hop, .. }) => *hop,
            Self::Finished(_) | Self::Ended { .. } => None,
        }
    }

    /// How long running work may wait.
    pub(crate) const fn waits(&self) -> Option<&Waits> {
        match self {
            Self::Sending(Sending { waits, .. }) | Self::Declared(Declared { waits, .. }) => {
                Some(waits)
            }
            Self::Finished(_) | Self::Ended { .. } => None,
        }
    }

    /// Its result, once it ended.
    pub(crate) const fn outcome(&self) -> Option<Outcome> {
        match self {
            Self::Finished(outcome) | Self::Ended { outcome, .. } => Some(*outcome),
            Self::Sending(_) | Self::Declared(_) => None,
        }
    }

    /// A declared work's producer tag, while it runs or waits as a result.
    pub(crate) const fn tag(&self) -> Option<&T> {
        match self {
            Self::Declared(Declared { tag, .. }) | Self::Ended { tag, .. } => Some(tag),
            Self::Sending(_) | Self::Finished(_) => None,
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

/// A place among a socket's, which only the places give.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlaceNumber<const CREDITS: usize> {
    /// A command's.
    Command(Index<CREDITS>),
    /// The close's, beside them.
    Close,
}

impl<const CREDITS: usize> PlaceNumber<CREDITS> {
    /// It, for a value that names no socket's credits.
    pub(crate) const fn erased(self) -> PlaceAt {
        match self {
            Self::Command(index) => PlaceAt::Command(index.erased()),
            Self::Close => PlaceAt::Close,
        }
    }
}

/// A [`PlaceNumber`] that is given out: the serial beside it is its command's, and the place
/// holds that serial or another command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlaceAt {
    Command(RowIndex),
    Close,
}

impl PlaceAt {
    /// Among a socket's places.
    pub(crate) fn within<const CREDITS: usize>(self) -> PlaceNumber<CREDITS> {
        match self {
            Self::Command(at) => PlaceNumber::Command(at.within()),
            Self::Close => PlaceNumber::Close,
        }
    }
}

/// A chain's two ends, and how many places are on it.
#[derive(Clone, Copy, Debug)]
enum Line<const CREDITS: usize> {
    Empty,
    Of {
        head: PlaceNumber<CREDITS>,
        tail: PlaceNumber<CREDITS>,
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

    const fn head(self) -> Option<PlaceNumber<CREDITS>> {
        match self {
            Self::Empty => None,
            Self::Of { head, .. } => Some(head),
        }
    }

    const fn tail(self) -> Option<PlaceNumber<CREDITS>> {
        match self {
            Self::Empty => None,
            Self::Of { tail, .. } => Some(tail),
        }
    }

    /// With `number` behind its tail.
    const fn push(self, number: PlaceNumber<CREDITS>) -> Self {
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
    const fn without(
        self,
        previous: Option<PlaceNumber<CREDITS>>,
        next: Option<PlaceNumber<CREDITS>>,
    ) -> Self {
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
        previous: Option<PlaceNumber<CREDITS>>,
        next: Option<PlaceNumber<CREDITS>>,
    },
}

/// What a command leaves in its place when it ends.
enum Leaves<'m, B, const SIZE: usize, T> {
    /// Nobody observes it: the place frees.
    Nothing,
    /// Its result, for whoever observes it.
    Result(PlaceState<'m, B, SIZE, T>),
}

/// A command's result as a take finds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Taken {
    /// The command runs: nothing is taken.
    Running,
    /// The command ended so; its place frees.
    Ended(Outcome),
}

/// What a place holds: nothing, or one command with its number, whether
/// someone holds the right to its result, and its work or result.
/// Nothing is a zero octet ([`Link`]).
#[derive(Debug)]
#[repr(u8)]
pub(crate) enum PlaceState<'m, B, const SIZE: usize, T> {
    Free,
    Occupied(Occupied<'m, B, SIZE, T>),
}

/// One command in its place.
#[derive(Debug)]
pub(crate) struct Occupied<'m, B, const SIZE: usize, T> {
    pub(crate) serial: Serial,
    /// Someone holds the right to the result.
    pub(crate) observed: bool,
    pub(crate) run: Run<'m, B, SIZE, T>,
}

/// One command's place: what it runs and, after, its result.
#[derive(Debug)]
pub(crate) struct Place<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    state: PlaceState<'m, B, SIZE, T>,
    link: Link<CREDITS>,
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T> Place<'m, B, SIZE, CREDITS, T> {
    const fn new() -> Self {
        Self {
            state: PlaceState::Free,
            link: Link::Off,
        }
    }

    /// The command it holds.
    const fn occupied(&self) -> Option<&Occupied<'m, B, SIZE, T>> {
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
    const fn next(&self) -> Option<PlaceNumber<CREDITS>> {
        match self.link {
            Link::Off => None,
            Link::On { next, .. } => next,
        }
    }

    /// Its command's work or result, while it holds one.
    pub(crate) const fn run(&self) -> Option<&Run<'m, B, SIZE, T>> {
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

    /// A declared work's producer tag.
    pub(crate) fn tag(&self) -> Option<&T> {
        self.run().and_then(Run::tag)
    }
}

/// A place [`Places::vacant`] found free: the right to start one command in
/// it, before anything else starts there.
#[derive(Debug)]
pub(crate) struct Vacant<const CREDITS: usize>(PlaceNumber<CREDITS>);

impl<const CREDITS: usize> Vacant<CREDITS> {
    pub(crate) const fn number(&self) -> PlaceNumber<CREDITS> {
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

/// A socket's places: `CREDITS` for commands and one for its close.
#[derive(Debug)]
pub(crate) struct Places<'m, B, const SIZE: usize, const CREDITS: usize, T> {
    places: [Place<'m, B, SIZE, CREDITS, T>; CREDITS],
    close: Place<'m, B, SIZE, CREDITS, T>,
    fresh: Fresh<CREDITS>,
    free: Line<CREDITS>,
    running: Line<CREDITS>,
    ended: Line<CREDITS>,
}

impl<'m, B, const SIZE: usize, const CREDITS: usize, T: Copy> Places<'m, B, SIZE, CREDITS, T> {
    pub(crate) const fn new() -> Self {
        Self {
            places: [const { Place::new() }; CREDITS],
            close: Place::new(),
            fresh: Fresh::From(Index::FIRST),
            free: Line::Empty,
            running: Line::Empty,
            ended: Line::Empty,
        }
    }

    /// As new ones: whatever result nobody read is let go.
    pub(crate) fn begins(&mut self) {
        for place in &mut self.places {
            *place = Place::new();
        }
        self.close = Place::new();
        self.fresh = Fresh::From(Index::FIRST);
        self.free = Line::Empty;
        self.running = Line::Empty;
        self.ended = Line::Empty;
    }

    /// A place by its number.
    pub(crate) fn get(&self, number: PlaceNumber<CREDITS>) -> &Place<'m, B, SIZE, CREDITS, T> {
        match number {
            PlaceNumber::Command(index) => index.entry(&self.places),
            PlaceNumber::Close => &self.close,
        }
    }

    /// A place that was given out, while it holds `serial`'s command.
    pub(crate) fn of(
        &self,
        at: PlaceAt,
        serial: Serial,
    ) -> Option<(PlaceNumber<CREDITS>, &Place<'m, B, SIZE, CREDITS, T>)> {
        let number = at.within();
        let place = self.get(number);
        place.holds(serial).then_some((number, place))
    }

    fn get_mut(&mut self, number: PlaceNumber<CREDITS>) -> &mut Place<'m, B, SIZE, CREDITS, T> {
        match number {
            PlaceNumber::Command(index) => index.slot(&mut self.places),
            PlaceNumber::Close => &mut self.close,
        }
    }

    const fn ends(&mut self, chain: Chain) -> &mut Line<CREDITS> {
        match chain {
            Chain::Free => &mut self.free,
            Chain::Running => &mut self.running,
            Chain::Ended => &mut self.ended,
        }
    }

    /// Put `number` at `chain`'s tail. It is on no chain.
    fn push(&mut self, chain: Chain, number: PlaceNumber<CREDITS>) {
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
    fn take_first(&mut self, chain: Chain) -> Option<PlaceNumber<CREDITS>> {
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
    fn unlink(&mut self, number: PlaceNumber<CREDITS>) {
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
    fn link_of(&mut self, number: Option<PlaceNumber<CREDITS>>) -> Option<&mut Link<CREDITS>> {
        Some(&mut self.get_mut(number?).link)
    }

    /// Write a place's state and hand the old one back: its chain follows
    /// it, as with [`Self::put`], which writes one in place when nothing of
    /// the old is needed. An ended command goes on the ended chain only from
    /// a running one, so its end is told once.
    fn set(
        &mut self,
        number: PlaceNumber<CREDITS>,
        state: PlaceState<'m, B, SIZE, T>,
    ) -> PlaceState<'m, B, SIZE, T> {
        let to = Self::chain_for(number, &state);
        let old = core::mem::replace(&mut self.get_mut(number).state, state);
        self.relink(number, to);
        old
    }

    /// [`Self::set`] where the place's state before holds no block (it is
    /// free, declared or a result): the new state is written in place and
    /// nothing of the old is moved out. A sending command's end, whose block
    /// goes back to the pool, takes [`Self::set`].
    fn put(&mut self, number: PlaceNumber<CREDITS>, state: PlaceState<'m, B, SIZE, T>) {
        let to = Self::chain_for(number, &state);
        self.get_mut(number).state = state;
        self.relink(number, to);
    }

    /// Free `number`, whose state holds no block, as [`Self::free`] does.
    fn free_unsent(&mut self, number: PlaceNumber<CREDITS>) {
        self.put(number, PlaceState::Free);
    }

    /// The chain place `number` goes on in `state`; `None` for none.
    fn chain_for(
        number: PlaceNumber<CREDITS>,
        state: &PlaceState<'m, B, SIZE, T>,
    ) -> Option<Chain> {
        // A result is written only where a command ran, and on the close:
        // its end is told from the ended chain.
        match (state, number) {
            (PlaceState::Free, PlaceNumber::Close) => None,
            (PlaceState::Free, PlaceNumber::Command(_)) => Some(Chain::Free),
            (PlaceState::Occupied(occupied), _) => match occupied.run {
                Run::Sending(_) | Run::Declared(_) => Some(Chain::Running),
                Run::Finished(_) | Run::Ended { .. } => Some(Chain::Ended),
            },
        }
    }

    /// Put `number` on `to`, off the chain it was on.
    fn relink(&mut self, number: PlaceNumber<CREDITS>, to: Option<Chain>) {
        let on = self.get(number).chain();
        if on != to {
            self.unlink(number);
            if let Some(chain) = to {
                self.push(chain, number);
            }
        }
    }

    /// A free place, which [`Self::start`] takes.
    pub(crate) fn vacant(&self) -> Option<Vacant<CREDITS>> {
        self.free
            .head()
            .or(match self.fresh {
                Fresh::From(index) => Some(PlaceNumber::Command(index)),
                Fresh::Used => None,
            })
            .map(Vacant)
    }

    /// Run `run` as `serial`'s command in `vacant`.
    pub(crate) fn start(
        &mut self,
        vacant: Vacant<CREDITS>,
        serial: Serial,
        run: Run<'m, B, SIZE, T>,
    ) {
        let Vacant(number) = vacant;
        // With no freed place, the vacant one is the first never used.
        if self.free.head().is_none() {
            self.fresh = match self.fresh {
                Fresh::From(index) => index.next().map_or(Fresh::Used, Fresh::From),
                Fresh::Used => Fresh::Used,
            };
        }
        // The place was free: nothing of it is moved out.
        self.put(
            number,
            PlaceState::Occupied(Occupied {
                serial,
                observed: true,
                run,
            }),
        );
    }

    /// End the command in `number` as `outcome`, if it runs, its block to
    /// `pool`.
    pub(crate) fn end<const BLOCKS: usize>(
        &mut self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    ) -> Protection {
        let protection = Protection::by(self.get(number).hop());
        self.end_running(number, outcome, pool);
        protection
    }

    /// As [`Self::end`], for who does not ask of the protection.
    fn end_running<const BLOCKS: usize>(
        &mut self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    ) {
        if self.get(number).running()
            && let Some(PlaceState::Occupied(Occupied {
                run: Run::Sending(sending),
                ..
            })) = self.finish(number, outcome)
        {
            pool.give(sending.block);
        }
    }

    /// Running work in `number` may wait for `patience` since it was accepted.
    pub(crate) fn be_patient(&mut self, number: PlaceNumber<CREDITS>, patience: Duration) {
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
    pub(crate) fn end_declared(
        &mut self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
    ) -> Protection {
        let Some(Run::Declared(declared)) = self.get(number).run() else {
            return Protection::NoneHeld;
        };
        let protection = Protection::by(declared.hop);
        self.finish_unsent(number, outcome);
        protection
    }

    /// End declared `number`, which its port took, as `outcome` given to its
    /// producer at once: the place frees now, with no end to tell, and its
    /// tag comes back. Any
    /// other running command ends as [`Self::end`] ends it, and no tag
    /// comes back.
    pub(crate) fn end_given<const BLOCKS: usize>(
        &mut self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    ) -> (Protection, Option<T>) {
        // A declared work is observed from its declaration to its end: it has
        // no command whose observer could leave.
        let given = match self.get(number).run() {
            Some(Run::Declared(declared)) => Some(declared.tag),
            _ => None,
        };
        let Some(tag) = given else {
            return (self.end(number, outcome, pool), None);
        };
        let protection = Protection::by(self.get(number).hop());
        self.free_unsent(number);
        (protection, Some(tag))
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

    /// End the command. A place nobody observes frees here; otherwise the
    /// result waits in it, and its end goes on the ended chain.
    fn finish(
        &mut self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
    ) -> Option<PlaceState<'m, B, SIZE, T>> {
        match self.result(number, outcome)? {
            Leaves::Result(result) => Some(self.set(number, result)),
            Leaves::Nothing => Some(self.free(number)),
        }
    }

    /// What `number`'s command leaves when it ends `outcome`; `None` names
    /// no command.
    fn result(
        &self,
        number: PlaceNumber<CREDITS>,
        outcome: Outcome,
    ) -> Option<Leaves<'m, B, SIZE, T>> {
        let occupied = self.get(number).occupied()?;
        if !occupied.observed {
            return Some(Leaves::Nothing);
        }
        // A declared work's result keeps its tag, for its producer.
        let run = match &occupied.run {
            Run::Declared(declared) => Run::Ended {
                outcome,
                tag: declared.tag,
            },
            _ => Run::Finished(outcome),
        };
        Some(Leaves::Result(PlaceState::Occupied(Occupied {
            serial: occupied.serial,
            observed: true,
            run,
        })))
    }

    /// [`Self::finish`] of a command whose state holds no block: a declared
    /// work's result keeps its tag, and nothing is moved out.
    fn finish_unsent(&mut self, number: PlaceNumber<CREDITS>, outcome: Outcome) {
        match self.result(number, outcome) {
            Some(Leaves::Result(result)) => self.put(number, result),
            Some(Leaves::Nothing) => self.free_unsent(number),
            None => {}
        }
    }

    fn free(&mut self, number: PlaceNumber<CREDITS>) -> PlaceState<'m, B, SIZE, T> {
        self.set(number, PlaceState::Free)
    }

    /// Every running command whose neighbor is `address` ends `outcome`.
    pub(crate) fn end_through<const BLOCKS: usize>(
        &mut self,
        address: Option<Ipv4Address>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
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
    pub(crate) fn end_all<const BLOCKS: usize>(
        &mut self,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE, BLOCKS>,
    ) {
        self.end_through(None, outcome, pool);
    }

    /// The close finished at once, as `serial`'s command: its end is told as
    /// a command's.
    pub(crate) fn close(&mut self, serial: Serial) {
        self.put(
            PlaceNumber::Close,
            PlaceState::Occupied(Occupied {
                serial,
                observed: true,
                run: Run::Finished(Outcome::SocketClosed),
            }),
        );
    }

    /// The result of `serial`'s command in `number`, once it ended: the
    /// place frees. `None` names no such command.
    pub(crate) fn take(&mut self, at: PlaceAt, serial: Serial) -> Option<Taken> {
        let (number, place) = self.of(at, serial)?;
        let Some(outcome) = place.run().and_then(Run::outcome) else {
            return Some(Taken::Running);
        };
        self.free_unsent(number);
        Some(Taken::Ended(outcome))
    }

    /// Nobody will read `serial`'s result: a finished command's place frees
    /// now, a running one at its end.
    pub(crate) fn unobserve(&mut self, at: PlaceAt, serial: Serial) {
        let number = at.within();
        let PlaceState::Occupied(occupied) = &mut self.get_mut(number).state else {
            return;
        };
        if occupied.serial != serial {
            return;
        }
        occupied.observed = false;
        if occupied.run.outcome().is_some() {
            self.free_unsent(number);
        }
    }

    /// The next end not yet told, oldest first, as its place and its
    /// generation: each end is told once, and its result stays in its place.
    pub(crate) fn tell(&mut self) -> Option<(PlaceNumber<CREDITS>, Serial)> {
        while let Some(number) = self.take_first(Chain::Ended) {
            // A place without a command has no end to tell.
            if let Some(serial) = self.get(number).serial() {
                return Some((number, serial));
            }
        }
        None
    }

    /// The next end not yet told of a declared work, oldest first, with its
    /// generation, outcome and tag: its place frees, so its result is given
    /// once. An end of other work on the way is told and stays for its
    /// holder.
    pub(crate) fn tell_declared(&mut self) -> Option<(PlaceNumber<CREDITS>, Serial, Outcome, T)> {
        for _ in 0..=CREDITS {
            let (number, serial) = self.tell()?;
            if let Some(&Run::Ended { outcome, tag }) = self.get(number).run() {
                self.free_unsent(number);
                return Some((number, serial, outcome, tag));
            }
        }
        None
    }

    /// How many commands run.
    pub(crate) const fn count_running(&self) -> usize {
        self.running.count()
    }

    /// The oldest running command's place: the running chain's head.
    pub(crate) const fn first_running(&self) -> Option<PlaceNumber<CREDITS>> {
        self.running.head()
    }

    /// The running command after `number`'s on the running chain, with
    /// `number`'s place.
    pub(crate) fn running_at(
        &self,
        number: PlaceNumber<CREDITS>,
    ) -> (
        &Place<'m, B, SIZE, CREDITS, T>,
        Option<PlaceNumber<CREDITS>>,
    ) {
        let place = self.get(number);
        (place, place.next())
    }

    /// The running commands, oldest first.
    pub(crate) fn running(
        &self,
    ) -> impl Iterator<Item = (PlaceNumber<CREDITS>, &Place<'m, B, SIZE, CREDITS, T>)> + Clone + '_
    {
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

    /// Whether every place is free and nothing waits to be read.
    pub(crate) fn idle(&self) -> bool {
        matches!(self.close.state, PlaceState::Free)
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

    fn declared<'m, B>(tag: u8) -> Run<'m, B, 64, u8> {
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

    /// A free place holds no number; a started one its command's; an ended
    /// and observed one keeps it with its result until the result is taken,
    /// and the place is free again.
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
        // The result waits with its number; its end is told once.
        assert_eq!(places.tell(), Some((number, serial)));
        assert_eq!(places.tell(), None);
        assert_eq!(places.get(number).serial(), Some(serial));
        // Another number names no command here.
        assert_eq!(places.take(number.erased(), serials.next()), None);
        assert_eq!(
            places.take(number.erased(), serial),
            Some(Taken::Ended(Outcome::Accepted))
        );
        assert_eq!(places.get(number).serial(), None);
        assert!(places.idle());
    }

    /// The numbers on the ended chain, from its head.
    fn on_ended<const CREDITS: usize>(
        places: &Places<'static, (), 64, CREDITS, u8>,
    ) -> impl Iterator<Item = PlaceNumber<CREDITS>> {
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
        let started = [0; CREDITS].map(|tag| {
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
            assert_eq!(places.tell(), Some(ended[told]));
        }
        assert_eq!(on_ended(&places).next(), None);
        assert!(matches!(places.ended, Line::Empty));
        assert_eq!(places.tell(), None);
        // The chain serves again.
        let (number, serial) = started[0];
        assert_eq!(
            places.take(number.erased(), serial),
            Some(Taken::Ended(Outcome::Accepted))
        );
        let vacant = places.vacant().unwrap();
        let (number, serial) = (vacant.number(), serials.next());
        places.start(vacant, serial, declared(1));
        places.end_declared(number, Outcome::Accepted);
        assert_eq!(places.tell(), Some((number, serial)));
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
        assert_eq!(places.tell(), Some((number, serial)));
        assert_eq!(places.tell(), None);
    }

    /// A command nobody observes frees its place at its end, with no result
    /// and no number left; one unobserved after its end frees at once.
    #[test]
    fn an_unobserved_command_leaves_no_number() {
        let mut places = TestPlaces::new();
        let mut serials = Serials::new();
        let vacant = places.vacant().unwrap();
        let number = vacant.number();
        let serial = serials.next();
        places.start(vacant, serial, declared(1));
        places.unobserve(number.erased(), serial);
        assert_eq!(places.get(number).serial(), Some(serial));
        places.end_declared(number, Outcome::Accepted);
        assert_eq!(places.get(number).serial(), None);
        assert_eq!(places.tell(), None);

        let vacant = places.vacant().unwrap();
        let number = vacant.number();
        let serial = serials.next();
        places.start(vacant, serial, declared(2));
        places.end_declared(number, Outcome::Accepted);
        places.unobserve(number.erased(), serial);
        assert_eq!(places.get(number).serial(), None);
        assert!(places.idle());
    }

    /// The close holds its command's number with its result until taken.
    #[test]
    fn the_close_holds_its_number_until_its_result_is_taken() {
        let mut places = TestPlaces::new();
        let serial = Serials::new().next();
        places.close(serial);
        let close = PlaceNumber::Close;
        assert_eq!(places.get(close).serial(), Some(serial));
        assert!(!places.idle());
        assert_eq!(
            places.take(close.erased(), serial),
            Some(Taken::Ended(Outcome::SocketClosed))
        );
        assert_eq!(places.get(close).serial(), None);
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
            assert_eq!(
                places.take(number.erased(), serial),
                Some(Taken::Ended(Outcome::Accepted))
            );
        });
    }
}
