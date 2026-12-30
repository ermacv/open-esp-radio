#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL images of a Wi-Fi station are made of. A start alone names the chip: that of one hart is here, for
//! the images on one, and what every start gives the radio.

#[cfg(target_arch = "riscv32")]
#[allow(clippy::all, clippy::pedantic, clippy::restriction)]
pub mod claims;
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
