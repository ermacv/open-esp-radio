//! An owner beside its port, as a composition has the two: each use of the port lends it. Its room is on the test's
//! heap.

extern crate std;

use std::boxed::Box;
use std::vec::Vec;

use core::ops::{Deref, DerefMut};

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};

use crate::block::PlaceOfBlocks;
use crate::dhcp::server::{NoServer, Serves};
use crate::diagnostics::Count;
use crate::dns::{Looks, NoNames};
use crate::groups::{Hears, NoGroups};
use crate::tcp::table::{NoTcp, Streams};
use crate::{
    Block, CoreBrand, CoreRoom, Declined, Demand, Ends, Flow, Grant, Intake, Interface, NetEvent,
    Outcome, Payload, Pool, Remote, SendRefused, SocketEnd, SocketId, StaleSocket, Transmitted,
    Unsent, Whose, WorkId,
};

/// What a frame left: the declared work that ended with it, and what goes next.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Went<B, T> {
    pub(crate) ended: Option<(WorkId, T)>,
    pub(crate) goes_next: Option<Grant<B>>,
}

/// What became of a datagram that was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommandState {
    Finished(Outcome),
    Running(WorkId),
    /// Its end was read, or it was an ended run's.
    Gone,
}

/// The socket whose close was asked.
#[derive(Debug)]
pub(crate) struct Closing<B>(Ends<B>);

/// What the core told of the datagrams that were sent, each with the credit that it was sent with.
#[derive(Debug)]
struct Book<B, const CREDITS: usize> {
    /// The next credit, so that one datagram's is another's than the last's.
    next: usize,
    runs: Vec<(WorkId, Index<CREDITS>)>,
    ended: Vec<(WorkId, Outcome)>,
    /// The last socket of each flow.
    sockets: Vec<(Flow, Ends<B>)>,
    /// The closes that were told as ends were asked for.
    closes: usize,
}

impl<B, const CREDITS: usize> Book<B, CREDITS> {
    /// `work` ended: once, and with its own credit.
    fn ends(&mut self, work: WorkId, credit: Index<CREDITS>, outcome: Outcome) {
        let at = self.runs.iter().position(|runs| *runs == (work, credit));
        self.runs.swap_remove(at.expect("it ran, with this credit"));
        self.ended.push((work, outcome));
    }
}

#[derive(Debug)]
pub(crate) struct NetworkOwner<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P,
    T = (),
    S = NoServer,
    X = NoTcp,
    N = NoNames,
    G = NoGroups,
> {
    net: crate::NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>,
    port: P,
    book: Book<B, CREDITS>,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P,
    T: Copy,
    S: Serves,
    N: Looks,
    G: Hears,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, S, NoTcp, N, G>
{
    pub(crate) fn new(
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        port: P,
    ) -> Self {
        Self::with_tcp(brand, interface, pool, port, NoTcp)
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, S, X, N, G>
{
    pub(crate) fn with_tcp(
        brand: CoreBrand<B, N, G>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        port: P,
        tcp: X,
    ) -> Self {
        let room: &'m mut CoreRoom<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T> =
            Box::leak(Box::default());
        Self {
            net: crate::NetworkOwner::with_tcp(room, brand, interface, pool, tcp),
            port,
            book: Book {
                next: 0,
                runs: Vec::new(),
                ended: Vec::new(),
                sockets: Vec::new(),
                closes: 0,
            },
        }
    }

    /// Send, with a credit of the book's.
    pub(crate) fn send(
        &mut self,
        now: Instant,
        socket: &SocketId<B>,
        remote: Remote,
        block: Block<'m, B, SIZE>,
    ) -> Result<WorkId, SendRefused<'m, B, SIZE>> {
        let credit = Index::residue(self.book.next);
        let work = self.net.send(now, socket, remote, block, credit)?;
        self.book.next += 1;
        self.book.runs.push((work, credit));
        // A socket is opened anew once its ends were told.
        self.book.sockets.retain(|(flow, _)| *flow != socket.flow());
        self.book.sockets.push((socket.flow(), socket.ends()));
        Ok(work)
    }

    /// The end of `work`, which the core told or tells now.
    pub(crate) fn take_result(&mut self, work: WorkId) -> CommandState {
        for at in 0..self.book.sockets.len() {
            let (_, ends) = self.book.sockets[at];
            while let Some(end) = self.net.next_end(&ends, &()) {
                match end {
                    SocketEnd::Work {
                        work,
                        whose: Whose::Credit(credit),
                        outcome,
                    } => self.book.ends(work, credit, outcome),
                    SocketEnd::Work { .. } => {}
                    SocketEnd::Closed => self.book.closes += 1,
                }
            }
        }
        let at = self.book.ended.iter().position(|(ended, _)| *ended == work);
        match at {
            Some(at) => CommandState::Finished(self.book.ended.swap_remove(at).1),
            None if self.book.runs.iter().any(|(runs, _)| *runs == work) => {
                CommandState::Running(work)
            }
            None => CommandState::Gone,
        }
    }

    /// The next ready work.
    pub(crate) fn poll_demand(&self, now: Instant) -> Option<Demand<B>> {
        self.walks_alike(now);
        self.net.poll_demand(now)
    }

    /// What is told of who has work is what a walk of all of them finds, order and all: asked at every step of every test.
    fn walks_alike(&self, now: Instant) {
        assert!(self.net.walks_alike(now), "the two walks part");
    }

    /// Close `socket`.
    pub(crate) fn close(&mut self, socket: SocketId<B>) -> Result<Closing<B>, StaleSocket> {
        let ends = socket.ends();
        self.net.close(socket)?;
        Ok(Closing(ends))
    }

    /// Hear the ends of the socket that was closed, to its close's, which is the last.
    pub(crate) fn closed(&mut self, Closing(ends): Closing<B>) {
        loop {
            match self.net.next_end(&ends, &()) {
                Some(SocketEnd::Work {
                    work,
                    whose: Whose::Credit(credit),
                    outcome,
                }) => {
                    self.book.ends(work, credit, outcome);
                }
                Some(SocketEnd::Work { .. }) => {}
                Some(SocketEnd::Closed) => break,
                None if self.book.closes != 0 => {
                    self.book.closes -= 1;
                    break;
                }
                None => panic!("the close is told"),
            }
        }
        assert!(
            self.net.next_end(&ends, &()).is_none(),
            "nothing behind the close"
        );
    }

    /// A frame went: what ended with it.
    fn went(
        &mut self,
        Transmitted { ended, dscp: _ }: Transmitted<T, CREDITS>,
        goes_next: Option<Grant<B>>,
    ) -> Went<B, T> {
        let ended = ended.and_then(|went| match went.whose {
            Whose::Credit(credit) => {
                self.book.ends(went.work, credit, Outcome::Accepted);
                None
            }
            Whose::Produced(tag) => Some((went.work, tag)),
        });
        Went { ended, goes_next }
    }

    pub(crate) const fn port(&self) -> &P {
        &self.port
    }

    pub(crate) const fn port_mut(&mut self) -> &mut P {
        &mut self.port
    }

    /// End, and begin anew: a second run on the same place.
    pub(crate) fn again(&mut self) {
        self.net.ends();
        self.net.begins();
        self.book.runs.clear();
        self.book.ended.clear();
        self.book.sockets.clear();
        self.book.closes = 0;
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, S, X, N, G>
{
    pub(crate) fn raise<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Option<Grant<B>> {
        self.walks_alike(now);
        self.net
            .raise(&mut self.port, now, (crate::Tells::All, goes), count)
    }

    pub(crate) fn publish<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        mut expected: Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Went<B, T>, Unsent> {
        let sent = self.publish_next(now, &mut expected, produce, goes, count)?;
        Ok(self.went(sent, expected))
    }

    /// The same, `next` left as the owner leaves it.
    pub(crate) fn publish_next<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        next: &mut Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<T, CREDITS>, Unsent> {
        self.walks_alike(now);
        let (port, goes) = (&mut self.port, (goes, |_| 0));
        self.net.publish(port, now, next, produce, goes, count)
    }

    pub(crate) fn transmit<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        grant: Grant<B>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Went<B, T>, Unsent> {
        self.walks_alike(now);
        let (port, mut next) = (&mut self.port, Some(grant));
        let sent = self
            .net
            .transmit(port, now, &mut next, produce, goes, count)?;
        Ok(self.went(sent, next))
    }

    pub(crate) fn tick(&mut self, now: Instant, events: &mut impl EventSink<NetEvent>) {
        self.walks_alike(now);
        self.net.tick(&self.port, now, events);
        self.walks_alike(now);
    }

    pub(crate) fn observe_link(&mut self, now: Instant)
    where
        P: FrameSource,
    {
        self.net.observe_link(&self.port, now);
    }

    pub(crate) fn take_frame<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        events: &mut impl EventSink<NetEvent>,
        count: &C,
    ) -> Intake<'m, B, P::Held>
    where
        P: FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    {
        self.net.take_frame(&mut self.port, now, events, count)
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P,
    T,
    S,
    X,
    N,
    G,
> Deref for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, S, X, N, G>
{
    type Target =
        crate::NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>;

    fn deref(&self) -> &Self::Target {
        &self.net
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P,
    T,
    S,
    X,
    N,
    G,
> DerefMut for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, S, X, N, G>
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.net
    }
}
