//! An owner beside its port, as a composition has the two: each use of the port lends it.

use core::ops::{Deref, DerefMut};

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};

use crate::block::PlaceOfBlocks;
use crate::dhcp::server::{NoServer, Serves};
use crate::diagnostics::Count;
use crate::tcp::table::{NoTcp, Streams};
use crate::{
    CoreBrand, Declined, Demand, Grant, Intake, Interface, NetEvent, Payload, Pool, Transmitted,
    Unsent, WorkId,
};

/// What a frame left: the declared work that ended with it, and what goes next.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Went<B, T> {
    pub(crate) ended: Option<(WorkId, T)>,
    pub(crate) goes_next: Option<Grant<B>>,
}

impl<B, T> Went<B, T> {
    fn of(Transmitted { ended, dscp: _ }: Transmitted<T>, goes_next: Option<Grant<B>>) -> Self {
        Self { ended, goes_next }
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
    const BLOCKS: usize,
    P,
    T = (),
    S = NoServer,
    X = NoTcp,
> {
    net: crate::NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, T, S, X>,
    port: P,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    P,
    T: Copy,
    S: Serves,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S>
{
    pub(crate) fn new(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE, BLOCKS>,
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
    const BLOCKS: usize,
    P,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
    pub(crate) fn with_tcp(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE, BLOCKS>,
        port: P,
        tcp: X,
    ) -> Self {
        Self {
            net: crate::NetworkOwner::with_tcp(brand, interface, pool, tcp),
            port,
        }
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
    const BLOCKS: usize,
    P: FramePort,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
> NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
    pub(crate) fn raise<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Option<Grant<B>> {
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
        Ok(Went::of(sent, expected))
    }

    /// The same, `next` left as the owner leaves it.
    pub(crate) fn publish_next<C: Count + ?Sized>(
        &mut self,
        now: Instant,
        next: &mut Option<Grant<B>>,
        produce: impl FnOnce(WorkId, T, &mut Payload<'_>) -> Result<(), Declined>,
        goes: impl Fn(&Demand<B>) -> bool,
        count: &C,
    ) -> Result<Transmitted<T>, Unsent> {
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
        let (port, mut next) = (&mut self.port, Some(grant));
        let sent = self
            .net
            .transmit(port, now, &mut next, produce, goes, count)?;
        Ok(Went::of(sent, next))
    }

    pub(crate) fn tick(&mut self, now: Instant, events: &mut impl EventSink<NetEvent>) {
        self.net.tick(&self.port, now, events);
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
    const BLOCKS: usize,
    P,
    T,
    S,
    X,
> Deref for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
    type Target =
        crate::NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, T, S, X>;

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
    const BLOCKS: usize,
    P,
    T,
    S,
    X,
> DerefMut
    for NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, T, S, X>
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.net
    }
}
