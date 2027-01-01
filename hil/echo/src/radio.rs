//! The network behind a radio, by the numbers of its [plan](oer_hil_plan::radio).

use oer::network::core::{Brand, Group, Interface, NetworkClaim, NoServer, PlaceOfBlocks, Serves};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{Sizes, Socket};
/// The blocks that the port has to copy into.
pub use oer_hil_plan::radio::COPIES;
use oer_hil_plan::radio::{CREDITS, DATAGRAMS, NEIGHBORS, PLACES, SIZE, Shares};

use crate::place;

/// All that the network has, over port `P`; `S` is its DHCP server, if it has one.
pub type Places<B, P, S = NoServer> = place::Places<
    B,
    P,
    (),
    S,
    SIZE,
    CREDITS,
    DATAGRAMS,
    NEIGHBORS,
    { Shares::POOL },
    { Shares::GIVEN },
    { Shares::WINDOW },
    { Shares::SEGMENTS },
>;
/// The network, made.
pub type Made<B, P, S = NoServer> = place::Made<B, P, (), S, SIZE, CREDITS, DATAGRAMS, NEIGHBORS>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
pub type Tcp<B> = place::Tcp<B, SIZE>;

/// Make the network of `right` in `places` ([`place::network`]), which is `interface` behind the radio and whose port copies into blocks
/// of its.
pub fn network<
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    S: Serves,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, S>,
    interface: Interface<S>,
    seed: u64,
) -> Made<B, P, S> {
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
