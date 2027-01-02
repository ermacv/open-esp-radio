#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL images of a Wi-Fi station are made of. A start alone names the chip: that of one hart is here, for
//! the images on one, and what every start gives the radio.

pub mod commands;
#[cfg(feature = "names")]
pub mod names;
#[cfg(all(target_arch = "riscv32", feature = "one-hart"))]
pub mod one_hart {
    //! What the images on one hart begin with.
    pub mod start;
}
pub mod random;
pub mod services;
pub mod settings;
pub mod stands;
