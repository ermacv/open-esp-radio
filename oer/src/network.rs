//! The network an image composes: the core, the runtime that serves it, and what
//! a port of theirs is written in.
//!
//! An image has one struct of places a network, in a static the boot zeroes,
//! under the brand of a right of the program's (`ImageNetwork<ProgramRight>`). Its group's setup makes the service
//! there ([`runtime::Service::place`]), gives it to its task
//! (`GroupBoot::network`) and the sockets' ends to the group's future.

pub use oer_protocols_ieee802_wire::{Eui48, ethernet::EthernetHeader};

/// The network core: blocks, brands, interfaces, connections.
pub mod core {
    pub use oer_protocols_network_core::*;
}

/// Its service, sockets and seats.
pub mod runtime {
    pub use oer_protocols_network_runtime::*;
}

/// What a port implements, and how a frame is lent and written.
pub mod ethernet {
    pub use oer_protocols_network_contracts_ethernet::*;
}

/// The frames and packets themselves: addresses, code points, headers.
pub mod wire {
    pub use oer_protocols_network_wire::*;
}
