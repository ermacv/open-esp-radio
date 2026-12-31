//! The access point's own network: its address, and the addresses that it leases.

use oer::network::Eui48;
use oer::network::core::{
    Interface, Ipv4, LeaseTable, LeaseTime, Link, PrefixLength, Probe, Server, Servers, Serving,
    ServingMtu, Terms,
};
use oer::network::wire::address::Ipv4Address;
use oer::time::Duration;
use oer_hil_echo::place::AGE;

/// Its own address, which no other network of the stand has.
pub const ADDRESS: Ipv4Address = Ipv4Address::new([10, 234, 0, 1]);
/// The first that it leases, and how many: one more than the clients, so that one that left and came back under another
/// address of its own finds a place.
const FIRST: Ipv4Address = Ipv4Address::new([10, 234, 0, 2]);
pub const LEASES: usize = 16;

/// The leases, over every run of the network.
pub type Table = LeaseTable<LEASES>;

/// By which terms.
pub const TERMS: Terms<LEASES> = {
    let Ok(address) = Ipv4::new(ADDRESS, PrefixLength::constant::<24>(), None) else {
        panic!("an address without a gateway");
    };
    let Some(lease) = LeaseTime::from_secs(3_600) else {
        panic!("a lease of an hour");
    };
    let terms = Terms::new(Serving {
        address,
        first: FIRST,
        router: Some(ADDRESS),
        servers: Servers::of([ADDRESS]),
        lease,
        offer: Duration::from_secs(30),
        kept: Duration::from_secs(60),
        declined: Duration::from_secs(600),
        // Nobody but this server gives an address there, and a client that sleeps would answer late.
        probe: Probe::Never,
        link: Link::WeAloneServe,
    });
    match terms {
        Ok(terms) => terms,
        Err(_) => panic!("a range of hosts"),
    }
};

/// The access point `own` there, whose server is over `table`.
pub fn serving(own: Eui48, table: &'static mut Table) -> Interface<Server<'static>> {
    Interface::serving(own, ServingMtu::ETHERNET, AGE, table.server())
}
