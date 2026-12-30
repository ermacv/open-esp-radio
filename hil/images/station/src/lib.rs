#![cfg_attr(target_arch = "riscv32", no_std)]
#![allow(unsafe_code, reason = "a measure")]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]

//! What the HIL images of a Wi-Fi station are made of. A start alone names the chip: that of one hart is here, for
//! the images on one, and what every start gives the radio.

pub mod commands;
pub mod echo;
#[cfg(all(target_arch = "riscv32", feature = "one-hart"))]
pub mod one_hart {
    //! What the images on one hart begin with.
    pub mod start;
}
pub mod place;
pub mod services;
pub mod settings;
pub mod speed;
pub mod stands;
