#![no_std]
#![forbid(unsafe_code)]
//! The service of the profile's own check: the image spends known
//! shares of hart 0's time in two functions, one of them at an interrupt's
//! level, and waits for the rest, and all of hart 1's time in two others. What
//! a profile of it has to say is known before it runs.

use core::time::Duration;

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// One turn: the first function, then the second, then the wait.
pub const TURN: Duration = Duration::from_millis(50);
/// Of a turn in `thread_spins`, on the task's own level.
pub const THREAD: Duration = Duration::from_millis(30);
/// Of a turn in `handler_spins`, called by an interrupt's handler.
pub const HANDLER: Duration = Duration::from_millis(10);
/// Of a turn of hart 1, which turns for good, in `long_spins`; the rest is `short_spins`'.
pub const LONG: Duration = Duration::from_millis(35);

oer_protocols_host_link_wire::messages! {
    endpoint Spin = "profile-shares/spin" => Spun;
    topic Spun = "profile-shares/spun";
}

/// Spend `turns` turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Spin {
    pub turns: u16,
}

/// They are over.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Spun {
    /// The hart's cycles of the whole.
    pub cycles: u64,
    /// The hart's cycles of one microsecond.
    pub cycles_a_micro: u32,
    /// The rounds of `thread_spins`' loop in all turns: what interrupts took of
    /// its time is missing from them.
    pub rounds: u32,
}

oer_protocols_host_link_device::service! {
    /// The one request: a command, during which the profile is taken.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Spin(Spin) => command spin,
    }
}
