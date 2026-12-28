//! What the laptop's radio needs of its host: the launcher of its programs and
//! the place of its files ([`linux_net`]), and the pinned builds of its
//! daemons. Beside them the requests of `open-radio-probe`
//! (`lab/fixture-helpers`).
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

pub mod hostapd;
pub mod linux_net;
#[cfg(target_os = "linux")]
pub mod probe;
pub mod udhcpc;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
