//! The network behind the radio, all of it in one static: an address by DHCP, and the answers to ARP and to a ping, which
//! the core gives by itself. An application with something to say opens a socket here.

use core::mem::MaybeUninit;

use bytemuck::Zeroable;
use oer::network::Eui48;
use oer::network::core::{
    Age, BlockStorage, Brand, CopyPlaces, Interface, Mtu, NetworkClaim, NoTcp, PlaceOfBlocks, claim,
};
use oer::network::ethernet::{FramePort, FrameSource};
use oer::network::runtime::{LongestTurn, MemoryPolicy, Opening, RoomOf, Service, StopLane};
use oer::time::Duration;
use oer_portable_memory_placement::Occupied;

/// What waits longer than this is for nobody.
const AGE: Age = match Age::new(Duration::from_secs(5)) {
    Some(age) => age,
    None => panic!("it is some time"),
};
/// A block holds a frame's packet.
const SIZE: usize = 1500;
const PLACES: CopyPlaces<SIZE> = match CopyPlaces::new(Mtu::ETHERNET) {
    Some(right) => right,
    None => panic!("a block holds a packet"),
};
/// The blocks that the port copies into: all that there are, for nobody here sends.
pub const COPIES: usize = 4;
const NEIGHBORS: usize = 4;

/// One place of a socket, which nobody has.
pub type Net<B, P> = Service<'static, B, SIZE, 1, 1, 1, NEIGHBORS, P>;

/// Places alone, so the boot's zeroes are the whole of it.
#[derive(Zeroable)]
#[zeroable(bound = "")]
pub struct Places<
    B: Brand + 'static,
    P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>> + 'static,
> {
    blocks: BlockStorage<'static, SIZE, COPIES>,
    stop: MaybeUninit<StopLane>,
    service: RoomOf<Net<B, P>>,
}

/// Make the network of `right`, which is `own` there; its transaction numbers begin from `seed`.
pub fn network<B: Brand, P: FramePort + FrameSource<CopyPlace: PlaceOfBlocks<'static, B, SIZE>>>(
    right: NetworkClaim<B>,
    places: &'static mut Places<B, P>,
    (own, seed): (Eui48, u64),
) -> Occupied<'static, Net<B, P>> {
    let (pool, brand) = claim(right, &mut places.blocks);
    let (pool, [copies]) = pool.groups([COPIES]);
    // Nobody stops this network: its program runs it for good.
    let (_stop, stop) = places.stop.write(StopLane::empty()).split();
    let mut service = Service::place(
        &mut places.service,
        Opening {
            brand,
            pool: pool.plain(),
            interface: Interface::dhcp(own, Mtu::ETHERNET, AGE, seed),
            groups: &mut [],
            tcp: NoTcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop,
            producer: (),
            diagnostics: (),
            seats: (),
            names: (),
        },
    );
    service.copy_into(copies, PLACES);
    service
}
