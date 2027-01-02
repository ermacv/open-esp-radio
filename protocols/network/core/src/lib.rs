#![no_std]
#![forbid(unsafe_code)]

//! A sans-IO network core with one owner (see the crate's README).
//!
//! A core's values carry its brand, so another network's handle does not
//! compile here. A brand lives as long as its scope
//! ([`with_local_network`]).
//!
//! ```compile_fail,E0521
//! # use oer_protocols_network_core::{BlockStorage, Core, Interface, claim, with_local_network};
//! # use oer_protocols_network_wire::ip::Dscp;
//! # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>, interface: Interface) {
//! with_local_network(|first| {
//!     with_local_network(|second| {
//!         let (_, brand) = claim(first, a);
//!         let mut first: Core<'_, _, 64, 1, 1, 1, 1> =
//!             Core::new(Box::leak(Box::default()), brand, interface);
//!         let (_, brand) = claim(second, b);
//!         let mut second: Core<'_, _, 64, 1, 1, 1, 1> =
//!             Core::new(Box::leak(Box::default()), brand, interface);
//!         let socket = second.open(1, Dscp::default()).unwrap();
//!         first.receive(&socket).unwrap();
//!     });
//! });
//! # }
//! ```
//!
//! Nor does another network's block:
//!
//! ```compile_fail,E0521
//! # use oer_protocols_network_core::{BlockStorage, claim, with_local_network};
//! # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>) {
//! with_local_network(|first| {
//!     with_local_network(|second| {
//!         let (first, _) = claim(first, a);
//!         let (second, _) = claim(second, b);
//!         let block = second.plain().take().unwrap();
//!         first.plain().give(block);
//!     });
//! });
//! # }
//! ```
//!
//! Nor its group:
//!
//! ```compile_fail,E0521
//! # use oer_protocols_network_core::{BlockStorage, claim, with_local_network};
//! # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>) {
//! with_local_network(|first| {
//!     with_local_network(|second| {
//!         let (first, _) = claim(first, a);
//!         let (second, _) = claim(second, b);
//!         let (_, [group]) = second.groups([1]);
//!         first.plain().take_as(group);
//!     });
//! });
//! # }
//! ```
//!
//! Nor does a block of a longer scope stand for one of a shorter:
//!
//! ```compile_fail
//! # use oer_protocols_network_core::{Block, LocalNetwork};
//! fn shorter<'m, 'long: 'short, 'short>(
//!     block: Block<'m, LocalNetwork<'long>, 64>,
//! ) -> Block<'m, LocalNetwork<'short>, 64> {
//!     block
//! }
//! ```
//!
//! The same calls, each within its brand, compile in two scopes at once:
//!
//! ```
//! # use oer_protocols_network_core::{BlockStorage, Core, Interface, claim, with_local_network};
//! # use oer_protocols_network_wire::ip::Dscp;
//! # fn f<'m>(a: &'m mut BlockStorage<'m, 64, 1>, b: &'m mut BlockStorage<'m, 64, 1>, interface: Interface) {
//! with_local_network(|first| {
//!     with_local_network(|second| {
//!         let (pool, brand) = claim(first, a);
//!         let (pool, [group]) = pool.groups([1]);
//!         let mut pool = pool.plain();
//!         let mut core: Core<'_, _, 64, 1, 1, 1, 1> =
//!             Core::new(Box::leak(Box::default()), brand, interface);
//!         let (other, brand) = claim(second, b);
//!         let mut other = other.plain();
//!         let mut other_core: Core<'_, _, 64, 1, 1, 1, 1> =
//!             Core::new(Box::leak(Box::default()), brand, interface);
//!         let socket = core.open(1, Dscp::default()).unwrap();
//!         core.receive(&socket).unwrap();
//!         let socket = other_core.open(1, Dscp::default()).unwrap();
//!         other_core.receive(&socket).unwrap();
//!         let block = pool.take_as(group).unwrap();
//!         pool.give(block);
//!         let block = other.take().unwrap();
//!         other.give(block);
//!         pool.loans().pool(1, 0).unwrap();
//!         let lender = pool.loans().grant(1).unwrap();
//!         let loan = pool.loans().lend(lender).unwrap();
//!         pool.loans().give_back(loan);
//!     });
//! });
//! # }
//! ```

mod block;
mod brand;
mod dhcp;
mod diagnostics;
mod dns;
mod echo;
mod groups;
mod interface;
mod loans;
mod machine;
mod neighbor;
mod owner;
mod payload;
mod places;
mod random;
mod serial;
mod tcp;

pub use block::{Away, CopyPlaces, PlaceOfBlocks};
pub use block::{
    Block, BlockLane, BlockRefused, BlockStorage, BlockTooShort, Claimed, CoreBrand, GROUPS, Group,
    NewPool, Pool, claim,
};
pub use brand::{Brand, ImageNetwork, LocalNetwork, NetworkClaim, with_local_network};
pub use dhcp::server::{
    LeasePlace, LeaseTable, LeaseTime, Link, NoServer, Probe, Server, ServerEvent, Serves, Serving,
    Terms, TermsRefused,
};
pub use dhcp::{DNS_SERVERS, DhcpDrop, DhcpState, Lease, LeaseFault, Servers};
pub use diagnostics::Count;
pub use dns::{
    ADDRESSES, Addresses, Asker, Looked, Looks, NameStorage, Names, NoAddresses, NoNames,
};
pub use echo::{ECHO_RATE, ECHOES, IcmpDrop};
pub use groups::{Hears, MembershipPlaces, MembershipStorage, Memberships, NoGroups, QueryDrop};
pub use interface::{Age, Interface, Ipv4, Ipv4Refused, Mtu, PrefixLength, ServingMtu};
pub use loans::{LENDERS, Lender, Loan, Loans, LoansRefused, NotLent};
pub use machine::{
    AddressState, Arrival, Class, Configuration, Core, CoreRoom, Datagram, DatagramSize, Declined,
    Demand, Ends, Evicted, Eviction, FillFailed, FirstSocket, Flow, Grant, JoinRefused, LendTo,
    LinkNews, NetEvent, OpenRefused, Outcome, Queued, Ready, Remote, SendRefusal, SendRefused,
    SentTo, SocketEnd, SocketId, StaleSocket, TagState, TimeToLive, Undelivered, Went,
    WhyUndelivered, WorkId,
};
pub use neighbor::NeighborWrites;
pub use owner::{Intake, LentDatagram, NetworkOwner, Tells, Told, Transmitted, Unsent};
pub use payload::{Payload, PayloadFull};
pub use places::Whose;
pub use tcp::{
    Accepted, Asking, ClosedWindow, Coalesce, ConnectRefused, ConnectionId, ConnectionOptions,
    ConnectionStorage, Connections, Connects, Delivery, Dropped, End, Ending, FirstListener, Holds,
    KeepAlive, ListenOptions, ListenRefused, ListenerId, NoConnections, NoTcp, NotEnded, Opened,
    Progress, Read, ReceivedText, Secret, Stored, StreamLength, Streams, TcpTerms, TcpTermsRefused,
    WindowBlocks, WriteRefusal, WriteRefused, claim_listening, claim_with_tcp,
};

#[cfg(test)]
mod tests;
