//! A radio of the laboratory's as the client of an access point (README.md), whichever machine has it: the router over
//! SSH, or this host.
#![forbid(unsafe_code)]

pub mod client;
pub mod ping;
pub mod serve;

pub type Result<T> = std::result::Result<T, String>;
