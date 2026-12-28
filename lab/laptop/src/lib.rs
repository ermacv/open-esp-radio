//! The Wi-Fi radio of the laboratory's laptop (README.md): this host's own, which a lease holds whole.
//!
//! A radio that the service holds has a mark, a directory beside its other files. Without the mark nothing here is ours,
//! and nothing is given back.
#![forbid(unsafe_code)]

pub mod join;
pub mod radio;
pub mod serve;
pub mod shell;

pub type Result<T> = std::result::Result<T, String>;
