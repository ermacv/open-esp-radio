//! The network behind a radio, by the numbers of its [plan](oer_hil_plan::radio).

use oer::network::core::{Brand, Group, Interface, NetworkClaim, NoServer, PlaceOfBlocks, Serves};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{Sizes, Socket};
/// The blocks that the port has to copy into.
pub use oer_hil_plan::radio::COPIES;
use oer_hil_plan::radio::{CREDITS, DATAGRAMS, NEIGHBORS, PLACES, SIZE, Shares};

use crate::place;

/// Of each network of a radio of both roles: its port counts the other's links among those that it may have.
pub const NEIGHBORS_OF_BOTH: usize = NEIGHBORS + 1;

/// All that the network has, over port `P`; `S` is its DHCP server, if it has one, and `N` how many neighbours it knows.
pub type Places<B, P, S = NoServer, const N: usize = NEIGHBORS> = place::Places<
    B,
    P,
    (),
    S,
    SIZE,
    CREDITS,
    DATAGRAMS,
    N,
    { Shares::POOL },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
>;
/// The network, made.
pub type Made<B, P, S = NoServer, const N: usize = NEIGHBORS> =
    place::Made<B, P, (), S, SIZE, CREDITS, DATAGRAMS, N>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
pub type Tcp<B> = place::Tcp<B, SIZE>;

/// Make the network of `right` in `places` ([`place::network`]), which is `interface` behind the radio and whose port copies into blocks
/// of its.
pub fn network<
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    S: Serves,
    const N: usize,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, S, N>,
    interface: Interface<S>,
    seed: u64,
) -> Made<B, P, S, N> {
    let mut made = place::network::<Shares, B, P, (), S, SIZE, CREDITS, DATAGRAMS, _, _, _, _, _>(
        right,
        places,
        interface,
        seed,
        (),
    );
    made.service.copy_into(Group::shared(), PLACES);
    made
}
