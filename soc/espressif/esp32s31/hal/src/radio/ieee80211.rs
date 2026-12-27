//! IEEE 802.11 MAC, baseband and channel hardware operations.

pub mod client;

pub mod mac;

/// The Wi-Fi MAC register owners and their operations over the generated parts.
pub mod registers;

/// Role-neutral hardware cold-start before DMA and interrupt publication.
pub mod init;
