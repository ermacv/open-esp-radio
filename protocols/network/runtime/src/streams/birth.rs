//! What a network has open from its birth: numbers of the composition, all of which the build
//! compares, so that nothing of it can be refused.

use core::marker::PhantomData;
use core::num::NonZeroU16;

use oer_portable_values_bounded::{Entries, Filled};
use oer_protocols_network_core::{
    BlockStorage, Brand, ConnectionStorage, Connections, CoreBrand, FirstListener, ListenOptions,
    ListenerId, NetworkClaim, NewPool, Pool, Secret, Serves, TcpTerms, claim_listening,
};
use oer_protocols_network_wire::ip::Dscp;

use super::plan::{Kept, Plan};
use super::seat::Server;
use super::seats::{Listen, SeatStorage, Seats};

/// The socket that a network is born with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Datagrams {
    pub port: u16,
    /// What each datagram of its carries.
    pub dscp: Dscp,
}

/// A [`Plan`] whose network is born with a listener, which every seat serves, and a socket.
///
/// A port that is none does not build:
///
/// ```compile_fail,E0080
/// # use oer_protocols_network_runtime::*;
/// # use oer_protocols_network_core::*;
/// # use oer_protocols_network_wire::ip::Dscp;
/// # use oer_portable_time_values::Duration;
/// struct One;
/// impl Plan<1> for One {
///     const SEATS: [Share; 1] = [Share::new(1, 1, 1).unwrap()];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 1;
/// }
/// impl Birth<1> for One {
///     const LISTEN: Listen = Listen {
///         port: 0,
///         waiting: 1,
///         options: ConnectionOptions {
///             dscp: Dscp::new(0).unwrap(),
///             coalesce: Coalesce::Never,
///             user_timeout: Duration::from_secs(60),
///             closed_window: ClosedWindow::Forever,
///             keep_alive: KeepAlive::Never,
///         },
///     };
///     const SOCKET: Datagrams = Datagrams { port: 7, dscp: Dscp::new(0).unwrap() };
/// }
/// fn f(
///     right: NetworkClaim<ImageNetwork<()>>,
///     blocks: &'static mut BlockStorage<'static, 64, 5>,
///     table: &'static mut ConnectionStorage<'static, 'static, ImageNetwork<()>, 64, 2, 1, 1, 1, 1, 1, 1>,
///     (terms, secret): (TcpTerms, Secret),
/// ) {
///     let _born: Born<'_, '_, _, One, 64, 5, 1> = born(right, blocks, table, terms, secret);
/// }
/// # let _: fn(_, _, _, _) = f;
/// ```
///
/// A port does:
///
/// ```
/// # use oer_protocols_network_runtime::*;
/// # use oer_protocols_network_core::*;
/// # use oer_protocols_network_wire::ip::Dscp;
/// # use oer_portable_time_values::Duration;
/// struct One;
/// impl Plan<1> for One {
///     const SEATS: [Share; 1] = [Share::new(1, 1, 1).unwrap()];
///     const WAITING: Waiting = Waiting::new(1, 1).unwrap();
///     const DATAGRAMS: usize = 1;
/// }
/// impl Birth<1> for One {
///     const LISTEN: Listen = Listen {
///         port: 7,
///         waiting: 1,
///         options: ConnectionOptions {
///             dscp: Dscp::new(0).unwrap(),
///             coalesce: Coalesce::Never,
///             user_timeout: Duration::from_secs(60),
///             closed_window: ClosedWindow::Forever,
///             keep_alive: KeepAlive::Never,
///         },
///     };
///     const SOCKET: Datagrams = Datagrams { port: 7, dscp: Dscp::new(0).unwrap() };
/// }
/// fn f(
///     right: NetworkClaim<ImageNetwork<()>>,
///     blocks: &'static mut BlockStorage<'static, 64, 5>,
///     table: &'static mut ConnectionStorage<'static, 'static, ImageNetwork<()>, 64, 2, 1, 1, 1, 1, 1, 1>,
///     (terms, secret): (TcpTerms, Secret),
/// ) {
///     let _born: Born<'_, '_, _, One, 64, 5, 1> = born(right, blocks, table, terms, secret);
/// }
/// # let _: fn(_, _, _, _) = f;
/// ```
pub trait Birth<const SEATS: usize>: Plan<SEATS> {
    /// The port that is listened on, for every seat.
    const LISTEN: Listen;
    /// The socket, which copies what it receives.
    const SOCKET: Datagrams;
}

/// Why a core of so many `places` cannot be made with a socket on `port`, where the interface's
/// DHCP server has the `taken` one: a check of the build.
const fn misfit(places: usize, taken: Option<u16>, port: u16) -> Option<&'static str> {
    if places == 0 {
        return Some("a network that is born with a socket has a place for it");
    }
    if let Some(taken) = taken
        && taken == port
    {
        return Some("the interface's DHCP server has its port");
    }
    None
}

/// The socket of `W` for a service with a server of type `S` and `SOCKETS` places, or it does not
/// build.
pub(crate) const fn socket<W: Birth<SEATS>, S: Serves, const SEATS: usize, const SOCKETS: usize>()
-> Datagrams {
    const {
        if let Some(why) = misfit(SOCKETS, S::PORT, W::SOCKET.port) {
            panic!("{}", why);
        }
        W::SOCKET
    }
}

/// What a network that is born with the listener of `W` is made of.
pub struct Born<'t, 'm, B, W, const SIZE: usize, const POOL: usize, const SEATS: usize> {
    pub brand: CoreBrand<B>,
    pub pool: Pool<'m, B, SIZE, POOL>,
    pub tcp: &'t mut Connections<'t, 'm, B, SIZE>,
    pub seats: BornSeats<B, W, SEATS>,
}

/// The blocks that are kept for the seats of `W`, and the listener that they serve.
#[must_use = "the seats are made by it"]
pub struct BornSeats<B, W, const SEATS: usize> {
    kept: Kept<B, W, SEATS>,
    listener: ListenerId<B>,
    plan: PhantomData<W>,
}

/// Claim a network whose table listens as `W` says ([`claim_listening`]) and whose pool keeps its
/// blocks ([`Kept::of`]). What `W` says is compared with the storages when this compiles.
pub fn born<
    't,
    'm,
    B: Brand,
    W: Birth<SEATS>,
    const SIZE: usize,
    const POOL: usize,
    const SEATS: usize,
    const PLACES: usize,
    const BLOCKS: usize,
    const CELLS: usize,
    const SEGMENTS: usize,
    const WAITS: usize,
    const ANSWERS: usize,
    const LISTENERS: usize,
>(
    right: NetworkClaim<B>,
    blocks: &'m mut BlockStorage<'m, SIZE, POOL>,
    storage: &'t mut ConnectionStorage<
        't,
        'm,
        B,
        SIZE,
        PLACES,
        BLOCKS,
        CELLS,
        SEGMENTS,
        WAITS,
        ANSWERS,
        LISTENERS,
    >,
    terms: TcpTerms,
    secret: Secret,
) -> Born<'t, 'm, B, W, SIZE, POOL, SEATS>
where
    Entries<PLACES>: Filled<PLACES>,
{
    let first = const {
        if SEATS == 0 {
            panic!("a listener has a seat for who comes");
        }
        if W::LISTEN.waiting as usize > W::WAITING.connections() {
            panic!("no more wait at a listener than the plan has memory and places for");
        }
        match NonZeroU16::new(W::LISTEN.port) {
            Some(port) => FirstListener {
                port,
                options: ListenOptions {
                    waiting: W::LISTEN.waiting,
                    window: W::WAITING.window(),
                    connection: W::LISTEN.options,
                },
            },
            None => panic!("port 0 is nobody's"),
        }
    };
    let ((pool, brand), (tcp, holds), listener) =
        claim_listening(right, blocks, storage, terms, secret, first);
    let pool: NewPool<'m, B, SIZE, POOL> = pool;
    let (kept, pool) = Kept::of(pool, holds);
    Born {
        brand,
        pool,
        tcp,
        seats: BornSeats {
            kept,
            listener,
            plan: PhantomData,
        },
    }
}

impl<B, W: Birth<SEATS>, const SEATS: usize> BornSeats<B, W, SEATS> {
    /// [`Seats::open`], each seat a server of the listener.
    pub fn open<'a, 'm, const SIZE: usize>(
        self,
        storage: &'a mut SeatStorage<'a, 'm, B, SIZE, SEATS>,
    ) -> (Seats<'a, 'm, B, SIZE>, [Server<'a, 'm, B, SIZE>; SEATS]) {
        let Self { kept, listener, .. } = self;
        Seats::serving(kept, storage, listener, W::LISTEN.waiting)
    }
}

#[cfg(test)]
mod tests {
    use oer_protocols_network_core::{NoServer, Server, Serves};
    use oer_protocols_network_wire::dhcp::SERVER_PORT;

    use super::misfit;

    /// A socket needs a place, and a port that no server of the interface's has.
    #[test]
    fn a_birth_that_a_core_could_refuse_is_no_birth() {
        let (served, alone) = (<Server<'_> as Serves>::PORT, NoServer::PORT);
        assert!(misfit(0, alone, 7).is_some());
        assert!(misfit(1, served, SERVER_PORT).is_some());
        assert_eq!(misfit(1, alone, SERVER_PORT), None);
        assert_eq!(misfit(1, served, 7), None);
    }
}
