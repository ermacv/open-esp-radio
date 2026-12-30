//! TCP for an application: a seat it holds, and the connection the seat has.
//!
//! Blocks and words cross between an application's task and the service, and
//! nothing else ([`lanes`]). A seat is the application's end of its lanes, a
//! [`Client`] or a [`Server`]. A [`Connection`] borrows its seat, and a
//! [`Room`] and a [`Text`] borrow the connection, so nothing of one connection
//! reaches the next:
//!
//! ```compile_fail,E0597
//! # use oer_protocols_network_runtime::{Client, Room};
//! # use oer_protocols_network_core::{ConnectionOptions, Remote};
//! # async fn f<'a, 'm: 'a, B: 'a>(mut client: Client<'a, 'm, B, 64>, to: Remote, how: ConnectionOptions) {
//! let mut kept = None;
//! {
//!     let mut connection = client.connect(to, how).await.unwrap();
//!     let (mut writer, _) = connection.halves();
//!     kept = writer.reserve().await.ok();
//! }
//! drop(kept);
//! # }
//! ```
//!
//! The same with the room dropped first compiles:
//!
//! ```
//! # use oer_protocols_network_runtime::{Client, Room};
//! # use oer_protocols_network_core::{ConnectionOptions, Remote};
//! # async fn f<'a, 'm: 'a, B: 'a>(mut client: Client<'a, 'm, B, 64>, to: Remote, how: ConnectionOptions) {
//! {
//!     let mut connection = client.connect(to, how).await.unwrap();
//!     let (mut writer, _) = connection.halves();
//!     let mut kept = None;
//!     kept = writer.reserve().await.ok();
//!     drop(kept);
//! }
//! # }
//! ```

mod birth;
mod connection;
mod lanes;
mod plan;
mod seat;
mod seats;

pub(crate) use birth::socket;
pub use birth::{Birth, Born, BornSeats, Datagrams, born};
pub use connection::{
    Acknowledged, Connection, NotSent, Over, Reader, Room, Said, Text, Unsendable, Writer,
};
pub use plan::{Kept, NoSeats, Plan, Share, Sizes, Waiting};
pub use seat::{Client, NotOpened, Seat, Server, ServiceGone};
pub use seats::{
    Listen, Listens, NoListener, NotListening, SeatStorage, Seating, Seats, Tcp, WithTcp,
};
pub(crate) use seats::{Words, sealed::Sits};
