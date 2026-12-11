//! The checkout of this repository a tool acts on ([`Checkout`]), and Git
//! ([`git`]), which every repository tool runs through
//! `oer-tools-os-process`.

#![forbid(unsafe_code)]

mod checkout;
pub mod git;

#[cfg(feature = "clap")]
pub use checkout::CheckoutArgs;
pub use checkout::{Checkout, built_root, checkout_of};
