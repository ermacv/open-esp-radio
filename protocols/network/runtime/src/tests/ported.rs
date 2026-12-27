//! A service beside its port, as a composition has the two: each run is lent the port.

use core::ops::{Deref, DerefMut};

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource, NoPlace};
use oer_protocols_network_core::{
    Connects, CoreBrand, Interface, NetEvent, NoServer, NoTcp, PlaceOfBlocks, Pool, Serves, Streams,
};

use crate::boundary::Receiver;
use crate::{
    Diagnostics, Kept, LocalEnd, MemoryPolicy, Plan, Produce, Producer, Producers, Seat,
    SeatStorage, Seating, Seats, ServiceEvent,
};

/// An owner and the port that its service will be lent.
pub struct NetworkOwner<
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
    net: oer_protocols_network_core::NetworkOwner<
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        T,
        S,
        X,
    >,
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
    pub fn new(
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
    pub fn with_tcp(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE, BLOCKS>,
        port: P,
        tcp: X,
    ) -> Self {
        let net = oer_protocols_network_core::NetworkOwner::with_tcp(brand, interface, pool, tcp);
        Self { net, port }
    }
}

/// A service and its port.
pub struct Service<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS> = (),
    D = (),
    S = NoServer,
    X = NoTcp,
    K = (),
> {
    net: crate::Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >,
    pub port: P,
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    S: Serves,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        (),
        (),
        S,
    >
{
    pub fn new(
        owner: NetworkOwner<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, BLOCKS, P, (), S>,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
    ) -> Self {
        let NetworkOwner { net, port } = owner;
        Self {
            net: crate::Service::new(net, memory, stop),
            port,
        }
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    Q: Produce,
    S: Serves,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        Producer<'a, B, Q, CREDITS>,
        (),
        S,
    >
{
    pub fn with_producer(
        owner: NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            Q::Tag,
            S,
        >,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        producer: Q,
        end: &'a LocalEnd,
    ) -> Self {
        let NetworkOwner { net, port } = owner;
        Self {
            net: crate::Service::with_producer(net, memory, stop, producer, end),
            port,
        }
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    S: Serves,
    X: Connects<'m, B, SIZE>,
    const UP: usize,
    const DOWN: usize,
    const READ: usize,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        (),
        (),
        S,
        X,
        Seats<'a, 'm, B, SIZE, UP, DOWN, READ>,
    >
{
    pub fn with_streams<W: Plan<SEATS>, const SEATS: usize>(
        owner: NetworkOwner<
            'm,
            B,
            SIZE,
            SOCKETS,
            CREDITS,
            RECEIVED,
            NEIGHBORS,
            BLOCKS,
            P,
            (),
            S,
            X,
        >,
        memory: MemoryPolicy,
        stop: Receiver<'a, (), 1>,
        kept: Kept<B, W, SEATS>,
        seats: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS, UP, DOWN, READ>,
    ) -> (Self, [Seat<'a, 'm, B, SIZE, UP, DOWN, READ>; SEATS]) {
        let NetworkOwner { net, port } = owner;
        let (net, seats) = crate::Service::with_streams(net, memory, stop, kept, seats);
        (Self { net, port }, seats)
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS>,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    K: Seating<'m, B, SIZE, X>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        (),
        S,
        X,
        K,
    >
{
    pub fn with_diagnostics<D: Diagnostics>(
        self,
        diagnostics: D,
    ) -> Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    > {
        let Self { net, port } = self;
        Service {
            net: net.with_diagnostics(diagnostics),
            port,
        }
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    L: Producers<B, CREDITS>,
    D: Diagnostics,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    K: Seating<'m, B, SIZE, X>,
>
    Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >
{
    pub async fn run<C: Timer>(
        &mut self,
        clock: &C,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
    ) {
        self.net.run(&mut self.port, clock, events).await;
    }

    /// The network ended.
    pub fn ended(mut self) -> Self
    where
        P: FrameSource<CopyPlace = NoPlace>,
    {
        self.net.end();
        self
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS>,
    D,
    S,
    X,
    K,
> Deref
    for Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >
{
    type Target = crate::Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >;

    fn deref(&self) -> &Self::Target {
        &self.net
    }
}

impl<
    'a,
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    const BLOCKS: usize,
    const DEPTH: usize,
    const LANE: usize,
    P: FramePort + FrameSource,
    L: Producers<B, CREDITS>,
    D,
    S,
    X,
    K,
> DerefMut
    for Service<
        'a,
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        BLOCKS,
        DEPTH,
        LANE,
        P,
        L,
        D,
        S,
        X,
        K,
    >
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.net
    }
}
