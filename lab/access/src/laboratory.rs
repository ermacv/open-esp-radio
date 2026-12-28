//! What a program that needs a laboratory says to one, beside its boards: the claims of the equipment and of the air, and
//! the operations on them. A program that works on one board names nothing of this.

/// An operation of the service's, what comes of it, and how long a tool that ends a session may take.
pub use oer_lab_client::{client::Event, grace::ENDS_A_SESSION, protocol::Operation};
/// What is claimed, and how.
pub use oer_lab_records::claims::{AIR, Claim, Mode, spectrum};
