//! What the laptop's radio needs of its host: the launcher of its programs and
//! the place of its files ([`linux_net`]), and the pinned builds of its
//! daemons.
#![forbid(unsafe_code)]

pub mod hostapd;
pub mod linux_net;
pub mod udhcpc;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
