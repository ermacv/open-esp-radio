#![cfg_attr(target_arch = "riscv32", no_std)]
#![forbid(unsafe_code)]

//! What the HIL images with a network have in common. An image keeps its numbers, its port, where the network runs and who
//! asks it.
//!
//! | Module | Holds |
//! | --- | --- |
//! | [`place`] | the network's storage and its making, over the numbers of an image |
//! | [`echo`] | the echoes over UDP and over TCP |
//! | [`radio`] (`radio`) | the numbers of a network behind a radio, by the longest chain that the radio sends |
//! | [`users`] (`radio`) | its echoes, which measure the link where they are asked to |
//! | [`speed`] (`radio`) | those measurements |
//! | [`link`] (`radio`) | the [link service](oer_hil_services_link) over the ends that ask them, and the radio's counts |

pub mod echo;
#[cfg(feature = "radio")]
pub mod link;
pub mod place;
#[cfg(feature = "radio")]
pub mod radio;
#[cfg(feature = "radio")]
pub mod speed;
#[cfg(feature = "radio")]
pub mod users;
