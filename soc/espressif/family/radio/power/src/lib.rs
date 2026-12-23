//! The registration's epoch and Wi-Fi's low-power clock choice, over
//! chip-owned ports.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod clocks;
pub mod epoch;
