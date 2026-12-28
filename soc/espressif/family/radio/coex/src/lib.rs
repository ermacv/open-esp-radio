#![no_std]
#![forbid(unsafe_code)]

//! The coexistence event priority table every supported Espressif chip
//! shares, recovered from esp-coex-lib: the
//! priority domain ([`CoexPti`]), the vendor's table ([`PRIORITIES`]) and an event's
//! entry at the build ([`priority`]).
//! It owns no register and keeps no state.

#[cfg(test)]
extern crate std;

mod pti;

pub use pti::{COEX_EVENT_COUNT, CoexPti, PRIORITIES, priority};
