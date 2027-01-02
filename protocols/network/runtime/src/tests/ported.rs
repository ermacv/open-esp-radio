//! A service beside its port, as a composition has the two: each run is lent the port. Its room is on the test's heap.

extern crate std;

use core::ops::{Deref, DerefMut};

use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_network_contracts_ethernet::{FramePort, FrameSource};
use oer_protocols_network_core::{
    Connections, CoreBrand, Interface, MembershipPlace, NetEvent, NoServer, NoTcp, PlaceOfBlocks,
    Pool, Serves,
};
use std::boxed::Box;

use crate::boundary::Receiver;
use crate::{
    Diagnostics, Kept, LocalEnd, LongestTurn, MemoryPolicy, Opening, Plan, Produce, Producer,
    Producers, RoomOf, Seat, SeatStorage, Seats, ServiceEvent, Tcp, WithTcp,
};

/// What a service owns, and the port that it will be lent.
pub struct Parts<'m, B, const SIZE: usize, P, S = NoServer, X = NoTcp> {
    brand: CoreBrand<B>,
    interface: Interface<S>,
    pool: Pool<'m, B, SIZE>,
    port: P,
    tcp: X,
    turn: LongestTurn,
}

impl<'m, B, const SIZE: usize, P, S> Parts<'m, B, SIZE, P, S> {
    pub fn new(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        port: P,
    ) -> Self {
        Self::with_tcp(brand, interface, pool, port, NoTcp)
    }
}

impl<'m, B, const SIZE: usize, P, S, X> Parts<'m, B, SIZE, P, S, X> {
    pub fn with_tcp(
        brand: CoreBrand<B>,
        interface: Interface<S>,
        pool: Pool<'m, B, SIZE>,
        port: P,
        tcp: X,
    ) -> Self {
        Self {
            brand,
            interface,
            pool,
            port,
            tcp,
            turn: LongestTurn::CHAIN,
        }
    }

    /// The same for a service whose turn is as long as `turn`.
    pub fn turning(self, turn: LongestTurn) -> Self {
        Self { turn, ..self }
    }
}

/// A service and its port.
pub struct Service<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource,
    T: Tcp<'m, B, SIZE> = NoTcp,
    D = (),
    L: Producers<B, CREDITS> = (),
    S = NoServer,
> {
    net: Occupied<
        'm,
        crate::Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>,
    >,
    pub port: P,
}

impl<
    'm,
    B: 'm,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource<Held: 'm, CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    T: Tcp<'m, B, SIZE> + 'm,
    D: Diagnostics + 'm,
    L: Producers<B, CREDITS> + 'm,
    S: Serves + 'm,
> Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>
{
    fn opened(
        parts: Parts<'m, B, SIZE, P, S, T::Table>,
        (memory, stop): (MemoryPolicy, Receiver<'m, (), 1>),
        (producer, diagnostics, seats): (L, D, T::Seats),
    ) -> Self {
        let Parts {
            brand,
            interface,
            pool,
            port,
            tcp,
            turn,
        } = parts;
        let room: &'m mut RoomOf<
            crate::Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>,
        > = Box::leak(Box::default());
        let net = crate::Service::place(
            room,
            Opening {
                brand,
                pool,
                interface,
                groups: Box::leak(Box::new([MembershipPlace::FREE])),
                tcp,
                memory,
                turn,
                stop,
                producer,
                diagnostics,
                seats,
                names: (),
            },
        );
        Self { net, port }
    }

    pub async fn run<C: Timer>(
        &mut self,
        clock: &C,
        events: &mut (impl EventSink<NetEvent> + EventSink<ServiceEvent>),
    ) {
        self.net.run(&mut self.port, clock, events).await;
    }

    /// The network ended.
    pub fn ended(mut self) -> Self {
        self.net.end();
        self
    }
}

impl<
    'm,
    B: 'm,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource<Held: 'm, CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    D: Diagnostics + 'm,
    S: Serves + 'm,
> Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, NoTcp, D, (), S>
{
    pub fn diagnosed(
        parts: Parts<'m, B, SIZE, P, S>,
        memory: MemoryPolicy,
        stop: Receiver<'m, (), 1>,
        diagnostics: D,
    ) -> Self {
        Self::opened(parts, (memory, stop), ((), diagnostics, ()))
    }
}

impl<
    'm,
    B: 'm,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource<Held: 'm, CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    S: Serves + 'm,
> Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, NoTcp, (), (), S>
{
    pub fn new(
        parts: Parts<'m, B, SIZE, P, S>,
        memory: MemoryPolicy,
        stop: Receiver<'m, (), 1>,
    ) -> Self {
        Self::diagnosed(parts, memory, stop, ())
    }
}

impl<
    'm,
    B: 'm,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource<Held: 'm, CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    Q: Produce + 'm,
    S: Serves + 'm,
>
    Service<
        'm,
        B,
        SIZE,
        SOCKETS,
        CREDITS,
        RECEIVED,
        NEIGHBORS,
        P,
        NoTcp,
        (),
        Producer<'m, B, Q, CREDITS>,
        S,
    >
{
    pub fn with_producer(
        parts: Parts<'m, B, SIZE, P, S>,
        memory: MemoryPolicy,
        stop: Receiver<'m, (), 1>,
        producer: Q,
        end: &'m LocalEnd,
    ) -> Self {
        Self::opened(
            parts,
            (memory, stop),
            (Producer::new(producer, end), (), ()),
        )
    }
}

impl<
    'm,
    B: 'm,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    P: FramePort + FrameSource<Held: 'm, CopyPlace: PlaceOfBlocks<'m, B, SIZE>>,
    S: Serves + 'm,
> Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, WithTcp, (), (), S>
{
    pub fn with_streams<W: Plan<SEATS>, const SEATS: usize>(
        parts: Parts<'m, B, SIZE, P, S, &'m mut Connections<'m, 'm, B, SIZE>>,
        memory: MemoryPolicy,
        stop: Receiver<'m, (), 1>,
        kept: Kept<B, W, SEATS>,
        seats: &'m mut SeatStorage<'m, 'm, B, SIZE, SEATS>,
    ) -> (Self, [Seat<'m, 'm, B, SIZE>; SEATS]) {
        let (seats, given) = Seats::open(kept, seats);
        (Self::opened(parts, (memory, stop), ((), (), seats)), given)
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
    P: FramePort + FrameSource,
    T: Tcp<'m, B, SIZE>,
    D,
    L: Producers<B, CREDITS>,
    S,
> Deref for Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>
{
    type Target = crate::Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>;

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
    P: FramePort + FrameSource,
    T: Tcp<'m, B, SIZE>,
    D,
    L: Producers<B, CREDITS>,
    S,
> DerefMut for Service<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, P, T, D, L, S>
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.net
    }
}
