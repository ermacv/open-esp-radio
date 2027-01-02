//! The network behind a radio, by the numbers of its [plan](oer_hil_plan::radio).

use oer::network::core::{
    Brand, Group, Interface, NetworkClaim, NoNames, NoServer, PlaceOfBlocks, Serves,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{Sizes, Socket};
#[cfg(feature = "groups")]
use oer::network::wire::address::{Ipv4Address, Ipv4Group};
/// The blocks that the port has to copy into.
pub use oer_hil_plan::radio::COPIES;
pub use oer_hil_plan::radio::NEIGHBORS;
use oer_hil_plan::radio::{CREDITS, DATAGRAMS, PLACES, SIZE, Shares};

use crate::place::{self, Asks};

/// Of each network of a radio of both roles: its port counts the other's links among those that it may have.
pub const NEIGHBORS_OF_BOTH: usize = NEIGHBORS + 1;

/// All that the network has, over port `P`; `S` is its DHCP server, if it has one, `N` how many neighbours it knows, and `R`
/// whether it looks names up.
pub type Places<B, P, S = NoServer, const N: usize = NEIGHBORS, R = NoNames> = place::Places<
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
    R,
>;
/// The network, made.
pub type Made<B, P, S = NoServer, const N: usize = NEIGHBORS, R = NoNames> =
    place::Made<B, P, (), S, SIZE, CREDITS, DATAGRAMS, N, R>;
/// The echo's sockets.
pub type Udp<B> = Socket<'static, 'static, B, SIZE, DATAGRAMS, CREDITS>;
pub type Tcp<B> = place::Tcp<B, SIZE>;
/// The host that is to be found by its name.
pub type ToBeFound<B> = place::ToBeFound<B, SIZE, DATAGRAMS, CREDITS>;

/// Make the network of `right` in `places` ([`place::network`]), which is `interface` behind the radio and whose port copies into blocks
/// of its.
pub fn network<
    B: Brand,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>,
    S: Serves,
    const N: usize,
    R: Asks<B>,
>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P, S, N, R>,
    interface: Interface<S>,
    seed: u64,
) -> Made<B, P, S, N, R> {
    let mut made = place::network::<Shares, B, P, (), S, SIZE, CREDITS, DATAGRAMS, _, _, _, _, _, _>(
        right,
        places,
        interface,
        seed,
        (),
    );
    made.service.copy_into(Group::shared(), PLACES);
    #[cfg(feature = "groups")]
    for address in oer_hil_services_link::HEARD_GROUPS {
        let group = Ipv4Group::new(Ipv4Address::new(address));
        // One that was not joined is not heard, and the host's case says which.
        if group.is_none_or(|group| made.service.join_group(&made.ends.udp, group).is_err()) {
            break;
        }
    }
    made
}
