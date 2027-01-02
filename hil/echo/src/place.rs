//! The network's storage, and its making: all of it lies in one static.
//!
//! An image says its [`Plan`](oer::network::runtime::Plan) and has the numbers that follow from it
//! ([`Sizes`](oer::network::runtime::Sizes)) as constant parameters of [`Places`]; [`network`] compares the two as it is built.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::core::{
    Age, BlockStorage, Brand, ConnectionStorage, CoreBrand, Group, Interface, NetworkClaim,
    NoNames, PlaceOfBlocks, Secret, Servers, Serves,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{
    Birth, Born, Diagnostics, LongestTurn, MemoryPolicy, Naming, Opening, Resolver,
    ResolverStorage, RoomOf, SeatStorage, Server, Service, Socket, SocketLanes, StopLane,
    WithNames, WithTcp, born,
};
use oer_hil_plan::{CONNECTIONS, TERMS};
/// What the plan of an image's own is made of.
pub use oer_hil_plan::{ONE_WAITS, SOCKET, listen};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;

/// Whether the echo hears groups of hosts, and where its memberships lie.
#[cfg(any(feature = "groups", feature = "mdns"))]
mod groups {
    use oer::network::core::{CoreBrand, MembershipStorage, Memberships};

    pub type Groups = Memberships<'static>;
    pub type Storage = core::mem::MaybeUninit<MembershipStorage<4>>;

    pub fn opens<B, N>(
        brand: CoreBrand<B, N>,
        storage: &'static mut Storage,
    ) -> CoreBrand<B, N, Groups> {
        brand.with_groups(storage.write(MembershipStorage::new()).places())
    }
}
/// It hears none.
#[cfg(not(any(feature = "groups", feature = "mdns")))]
mod groups {
    use oer::network::core::{CoreBrand, NoGroups};

    pub type Groups = NoGroups;
    pub type Storage = ();

    pub fn opens<B, N>(brand: CoreBrand<B, N>, (): &'static mut Storage) -> CoreBrand<B, N> {
        brand
    }
}

/// Whether the host is found by its name, and what that takes: a socket, its lanes, and a program.
#[cfg(feature = "mdns")]
mod found {
    use core::mem::MaybeUninit;

    use bytemuck::Zeroable;
    use oer::network::core::{Brand, Group, PlaceOfBlocks, Serves, TimeToLive};
    use oer::network::ethernet::{FramePort, FrameSource};
    use oer::network::mdns::{
        Found, GROUP, Handle, HostName, Over, PORT, Program, Service as Shown, ServiceKind,
        Storage as Host, Texts,
    };
    use oer::network::runtime::{Diagnostics, Socket, SocketLanes};

    use super::{Asks, Net, others};

    /// The echo's, and that of multicast DNS.
    pub const SOCKETS: usize = 2;

    /// What a host is told of it by is in the image alone, so the build has it.
    const HOST: HostName<'_> = match HostName::new("oer-echo") {
        Some(name) => name,
        None => panic!("a host's name"),
    };
    /// An echo over UDP.
    pub const KIND: ServiceKind<'_> = match ServiceKind::new("_oer-echo", Over::Udp) {
        Some(kind) => kind,
        None => panic!("a kind of service"),
    };
    const ECHO: Shown<'_> = {
        let Some(texts) = Texts::new(&["rfc=862"]) else {
            panic!("a short text");
        };
        match Shown::new("An echo", KIND, oer_hil_plan::ECHO, texts) {
            Some(service) => service,
            None => panic!("a service"),
        }
    };

    #[derive(Zeroable)]
    #[zeroable(bound = "")]
    pub struct Storage<B: 'static, const SIZE: usize, const DATAGRAMS: usize, const CREDITS: usize> {
        lanes: MaybeUninit<SocketLanes<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>>,
        host: Host<'static, 1>,
        others: others::Storage,
    }

    /// A host to be found: its socket, its program and its handle. `None` in the place of the socket: the network refused
    /// it, and the host is found by nobody, which the laboratory's case says.
    pub struct ToBeFound<
        B: 'static,
        const SIZE: usize,
        const DATAGRAMS: usize,
        const CREDITS: usize,
    > {
        pub socket: Option<Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>>,
        pub program: Program<'static, 1, others::Finds>,
        pub handle: Handle<'static, 1>,
        /// Who looks for others, if anybody does.
        pub finder: others::Finder,
    }

    pub fn opens<
        B: Brand,
        P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
        D: Diagnostics,
        S: Serves,
        const SIZE: usize,
        const CREDITS: usize,
        const DATAGRAMS: usize,
        const NEIGHBORS: usize,
        R: Asks<B>,
    >(
        service: &mut Net<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS, R>,
        storage: &'static mut Storage<B, SIZE, DATAGRAMS, CREDITS>,
        seed: u64,
    ) -> ToBeFound<B, SIZE, DATAGRAMS, CREDITS> {
        let lanes = SocketLanes::place(&mut storage.lanes);
        let socket = service
            .bind(PORT, oer_hil_plan::SOCKET.dscp, Group::shared(), lanes)
            .ok()
            .filter(|socket| {
                service.join_group(socket, GROUP).is_ok()
                    && service.to_groups_within(socket, TimeToLive::MOST).is_ok()
                    && service.to_hosts_within(socket, TimeToLive::MOST).is_ok()
            });
        // One service, so no two are alike.
        let found = Found::one(HOST, ECHO);
        let (program, handle, finder) =
            others::opens(&mut storage.host, &mut storage.others, found, seed);
        ToBeFound {
            socket,
            program,
            handle,
            finder,
        }
    }
}
/// It is not.
#[cfg(not(feature = "mdns"))]
mod found {
    use core::marker::PhantomData;

    use bytemuck::Zeroable;

    pub const SOCKETS: usize = 1;

    #[derive(Zeroable)]
    #[zeroable(bound = "")]
    pub struct Storage<B, const SIZE: usize, const DATAGRAMS: usize, const CREDITS: usize>(
        PhantomData<B>,
    );

    pub struct ToBeFound<B, const SIZE: usize, const DATAGRAMS: usize, const CREDITS: usize>(
        PhantomData<B>,
    );

    pub fn opens<N, B, const SIZE: usize, const DATAGRAMS: usize, const CREDITS: usize>(
        _: &mut N,
        Storage(nobody): &'static mut Storage<B, SIZE, DATAGRAMS, CREDITS>,
        _: u64,
    ) -> ToBeFound<B, SIZE, DATAGRAMS, CREDITS> {
        ToBeFound(*nobody)
    }
}
#[cfg(feature = "mdns")]
pub use found::KIND;
pub use found::ToBeFound;

/// Whether a program of the image's looks for others.
#[cfg(feature = "finder")]
mod others {
    use oer::network::mdns::{self, FinderStorage, Found, Handle, Program};

    /// As many services as a list of the case's has, and a few that may be there.
    const FOUND: usize = 8;

    pub type Storage = FinderStorage<'static, FOUND>;
    pub type Finds = mdns::Finds<'static, FOUND>;
    pub type Finder = mdns::Finder<'static, FOUND>;

    pub fn opens(
        host: &'static mut mdns::Storage<'static, 1>,
        storage: &'static mut Storage,
        found: Found<'static, 1>,
        seed: u64,
    ) -> (Program<'static, 1, Finds>, Handle<'static, 1>, Finder) {
        let (finds, finder) = storage.open(seed);
        let (program, handle) = host.open_with(found, seed, finds);
        (program, handle, finder)
    }
}
/// None does.
#[cfg(all(feature = "mdns", not(feature = "finder")))]
mod others {
    use oer::network::mdns::{self, Found, Handle, NoFinder, Program};

    pub type Storage = ();
    pub type Finds = NoFinder;
    pub type Finder = ();

    pub fn opens(
        host: &'static mut mdns::Storage<'static, 1>,
        (): &'static mut Storage,
        found: Found<'static, 1>,
        seed: u64,
    ) -> (Program<'static, 1>, Handle<'static, 1>, Finder) {
        let (program, handle) = host.open(found, seed);
        (program, handle, ())
    }
}

/// What waits longer than this is for nobody.
pub const AGE: Age = match Age::new(Duration::from_secs(5)) {
    Some(age) => age,
    None => panic!("it is some time"),
};
/// The network's service, over port `P`, whose diagnostics are `D` and whose DHCP server is `S`; `R` is whether it looks names
/// up.
pub type Net<
    B,
    P,
    D,
    S,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    R,
> = Service<
    'static,
    B,
    SIZE,
    { found::SOCKETS },
    CREDITS,
    DATAGRAMS,
    NEIGHBORS,
    P,
    WithTcp,
    D,
    (),
    S,
    R,
    groups::Groups,
>;
/// Whether a network's program asks for names, and what that takes: [`NoNames`], nothing, or [`WithNames`], one asker.
pub trait Asks<B: 'static>: Naming<'static, B> + 'static {
    type Memory: Zeroable + 'static;
    type Asker;
    /// The right to the core with its questions, the service's half, and who asks. `secret` hides what it draws.
    fn opens(
        brand: CoreBrand<B>,
        memory: &'static mut Self::Memory,
        secret: Secret,
    ) -> (CoreBrand<B, Self::Table>, Self::Half, Self::Asker);
}

impl<B: 'static> Asks<B> for NoNames {
    type Memory = ();
    type Asker = ();

    fn opens(
        brand: CoreBrand<B>,
        (): &'static mut (),
        _: Secret,
    ) -> (CoreBrand<B, Self::Table>, Self::Half, Self::Asker) {
        (brand, (), ())
    }
}

impl<B: 'static> Asks<B> for WithNames {
    type Memory = ResolverStorage<'static, B, 1>;
    type Asker = Resolver<'static>;

    fn opens(
        brand: CoreBrand<B>,
        memory: &'static mut Self::Memory,
        secret: Secret,
    ) -> (CoreBrand<B, Self::Table>, Self::Half, Self::Asker) {
        // Its address is leased, and its servers with it.
        let (brand, half, [asker]) = memory.open(brand, secret, Servers::NONE);
        (brand, half, asker)
    }
}

/// The server of the echo over TCP.
pub type Tcp<B, const SIZE: usize> = Server<'static, 'static, B, SIZE>;

/// All that the network has. Places alone, so the boot's zeroes are the whole of
/// it, and nothing is moved in.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource + 'static,
    D: 'static,
    S: 'static,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    const POOL: usize,
    const GIVEN: usize,
    const WINDOW: usize,
    const SEGMENTS: usize,
    R: Asks<B> = NoNames,
> {
    blocks: BlockStorage<'static, SIZE, POOL>,
    table: ConnectionStorage<'static, 'static, B, SIZE, CONNECTIONS, GIVEN, WINDOW, SEGMENTS, 2, 1>,
    seats: MaybeUninit<SeatStorage<'static, 'static, B, SIZE, 1>>,
    lanes: MaybeUninit<SocketLanes<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>>,
    stop: MaybeUninit<StopLane>,
    found: found::Storage<B, SIZE, DATAGRAMS, CREDITS>,
    groups: groups::Storage,
    names: R::Memory,
    service: RoomOf<Net<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS, R>>,
}

/// What the network's users have of it.
pub struct Ends<B: 'static, const SIZE: usize, const CREDITS: usize, const DATAGRAMS: usize> {
    pub udp: Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>,
    pub tcp: Tcp<B, SIZE>,
}

/// The network, made.
pub struct Made<
    B: 'static,
    P: FramePort + FrameSource + 'static,
    D: 'static,
    S: 'static,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    R: Asks<B> = NoNames,
> {
    /// For its task, once.
    pub service: Occupied<'static, Net<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS, R>>,
    pub ends: Ends<B, SIZE, CREDITS, DATAGRAMS>,
    /// Who asks for names, if anybody does.
    pub names: R::Asker,
    /// The host to be found by its name, with the feature `mdns`.
    pub found: ToBeFound<B, SIZE, DATAGRAMS, CREDITS>,
}

/// Make the network of `right` in `places`, by the plan `W`: its service, for its task, and its
/// users' ends. Its port is lent to its run. It is `interface` there, and its first sequence numbers
/// begin from `seed`.
/// Every number of it is compared as this builds, so nothing of it is refused.
pub fn network<
    W: Birth<1>,
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    D: Diagnostics,
    S: Serves,
    const SIZE: usize,
    const CREDITS: usize,
    const DATAGRAMS: usize,
    const NEIGHBORS: usize,
    const POOL: usize,
    const GIVEN: usize,
    const WINDOW: usize,
    const SEGMENTS: usize,
    R: Asks<B>,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<
        B,
        P,
        D,
        S,
        SIZE,
        CREDITS,
        DATAGRAMS,
        NEIGHBORS,
        POOL,
        GIVEN,
        WINDOW,
        SEGMENTS,
        R,
    >,
    interface: Interface<S>,
    seed: u64,
    diagnostics: D,
) -> Made<B, P, D, S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS, R> {
    let table = &mut places.table;
    let secret = Secret::new([seed, !seed]);
    let Born {
        brand,
        pool,
        tcp,
        seats,
    }: Born<'_, '_, _, W, SIZE, 1> = born(right, &mut places.blocks, table, TERMS, secret.clone());
    let (brand, half, asker) = R::opens(brand, &mut places.names, secret);
    let brand = groups::opens(brand, &mut places.groups);
    // Nobody stops this network: its image runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let (seats, [server]) = seats.open(SeatStorage::place(&mut places.seats));
    let lanes = SocketLanes::place(&mut places.lanes);
    let (mut service, udp) = Service::place_with::<W, 1>(
        &mut places.service,
        Opening {
            brand,
            pool,
            interface,
            tcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop,
            producer: (),
            diagnostics,
            seats,
            names: half,
        },
        Group::shared(),
        lanes,
    );
    let ends = Ends { udp, tcp: server };
    let found = found::opens(&mut *service, &mut places.found, seed);
    Made {
        service,
        ends,
        names: asker,
        found,
    }
}
