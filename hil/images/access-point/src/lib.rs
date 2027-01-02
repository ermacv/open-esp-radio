#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL image of a Wi-Fi access point is made of beside its start, which alone names the chip.

pub mod commands;
pub mod network;
pub mod services;
pub mod settings;
pub mod stands;
