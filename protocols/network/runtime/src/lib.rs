#![no_std]
#![forbid(unsafe_code)]

//! The network core's task and its sockets over messages (see the README).
//!
//! Reading a result consumes its observer, so it cannot read a credit's next
//! command:
//!
//! ```compile_fail,E0382
//! fn twice(observer: oer_protocols_network_runtime::Observer<'_>) {
//!     let _first = observer.take();
//!     let _second = observer.take();
//! }
//! ```

mod boundary;
mod diagnostics;
mod local;
mod names;
mod observation;
mod service;
mod socket;
mod streams;
mod watch;

pub use diagnostics::{
    Counters, Counting, Counts, CountsReader, Diagnosis, Diagnostics, DiagnosticsClock, Reading,
    ReadingClock, STAGES, Stage, Ticks,
};
pub use local::{
    Interest, LocalEnd, LocalRefused, Next, Offer, Produce, Producer, Producers, Work,
};
pub use names::{Naming, Resolver, ResolverStorage, Resolvers, Resolving, WithNames};
pub use observation::{
    Blocks, Credits, LocalEvent, PublishEnd, RequestKind, ServiceEvent, TurnEnd,
};
pub use service::{
    BindRefused, FRAMES_BETWEEN_LOOKS, LongestTurn, MemoryPolicy, Opening, RoomOf, Roomed, Service,
    ServiceRoom, StopLane,
};
pub use socket::{
    LendingLanes, LendingSocket, Lent, Observer, Received, Refusal, Refused, RestingLanes,
    RestingLendingLanes, Sent, Socket, SocketClosed, SocketLanes,
};
pub use streams::{
    Acknowledged, Birth, Born, BornSeats, Client, Connection, Datagrams, Kept, Listen, Listens,
    NoListener, NoSeats, NotListening, NotOpened, NotSent, Over, Plan, Reader, Room, Said, Seat,
    SeatStorage, Seating, Seats, Server, ServiceGone, Share, Sizes, Tcp, Text, Unsendable, Waiting,
    WithTcp, Writer, born,
};
pub use watch::{ConfigurationWatch, Watch};

#[cfg(test)]
mod tests;
