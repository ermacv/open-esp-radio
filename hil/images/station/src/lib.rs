#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL image of a Wi-Fi station is made of. Its start alone names the chip; the rest is here.

pub mod commands;
pub mod echo;
pub mod place;
pub mod services;
pub mod settings;
pub mod speed;
pub mod stands;
