#![cfg_attr(
    test,
    expect(
        clippy::cast_possible_truncation,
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
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::unwrap_in_result,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Stateless IEEE 802.11 frame protection and bounded AES key wrapping.
//! Packet-number allocation, replay frontiers and key negotiation belong to
//! the cores; callers supply key material and packet numbers to these transforms.

#[cfg(test)]
extern crate std;

pub mod bip;
mod ccm;
pub mod ccmp_mpdu;
pub mod key_data;
pub mod management_ccmp;
