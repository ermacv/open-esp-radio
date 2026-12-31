#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
//! What an application may name: the one package of this repository it depends on.
//!
//! It is names and holds no code of its own. A program begins at a
//! `main` that is given the chip, and its start is a module of its own, the one that
//! names the chip (`oer::esp32s31`). Everything else of it takes what the start hands
//! over by a trait or by a type of [`time`] and [`network`].
//!
//! **A future that was started is not to be leaked.** One that has set hardware up takes it down at its end or where it is
//! dropped. Leaked (`core::mem::forget`, or any other place whose destructor never runs) it does neither: what it
//! set up stays up, its clock and its power with it, until what is around it is taken down. Around a radio's session is
//! nothing but the chip: it stays until the reset.

#[cfg(feature = "access-point")]
pub mod access_point;
#[cfg(feature = "host-link")]
pub mod host_link;
#[cfg(feature = "network")]
pub mod network;
#[cfg(feature = "radio")]
pub mod radio;
#[cfg(feature = "station")]
pub mod station;
pub mod time;

#[cfg(all(target_arch = "riscv32", not(feature = "esp32s31")))]
compile_error!("the image pipeline selects the chip: the `esp32s31` feature");

#[cfg(all(feature = "esp32s31", target_arch = "riscv32"))]
pub mod esp32s31;
