#![expect(
    clippy::cast_possible_truncation,
    reason = "the pump, the entry and the images"
)]
#![cfg_attr(
    test,
    expect(
        clippy::let_underscore_must_use,
        reason = "test code: a cast or a dropped result in a test loses no product's value"
    )
)]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::mem_forget,
        clippy::panic_in_result_fn,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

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
mod device;
mod diagnostics;
mod local;
mod observation;
mod returns;
mod service;
mod socket;
mod streams;
mod watch;

pub use device::DevicePort;
pub use diagnostics::{
    Counters, Counting, Counts, CountsReader, Diagnosis, Diagnostics, Reading, ReadingClock,
    STAGES, Stage, Ticks,
};
pub use local::{
    Interest, LocalEnd, LocalRefused, Next, Offer, Produce, Producer, Producers, Work,
};
pub use observation::{
    Blocks, Credits, LocalEvent, PublishEnd, RequestKind, ServiceEvent, TurnEnd,
};
pub use returns::{NotHome, ReturnEnd, ReturnLane, Returner};
pub use service::{
    BindRefused, EndCause, Ended, MemoryPolicy, Opening, Service, StopLane, serve_late_loans,
};
pub use socket::{
    LateSocket, LateSocketState, LendingLanes, LendingSocket, Lent, Observer, RESERVE_AHEAD,
    Received, Refusal, Refused, Sent, Socket, SocketClosed, SocketLanes,
};
pub use streams::{
    Acknowledged, Client, Connection, Kept, LateSeats, Listen, Listens, NoListener, NoSeats,
    NotListening, NotOpened, NotSent, Over, Plan, Reader, Room, Said, Seat, SeatStorage, Seating,
    Seats, SeatsLeft, Server, ServiceGone, Share, Text, Unsendable, Waiting, Writer, down_lane,
    up_lane,
};
pub use watch::{ConfigurationWatch, Watch};

#[cfg(test)]
mod tests;
