#![expect(
    clippy::fn_params_excessive_bools,
    clippy::struct_excessive_bools,
    reason = "the rows no step rewrites"
)]
#![expect(clippy::cast_possible_truncation, reason = "the rows no step rewrites")]
#![expect(clippy::cast_possible_wrap, reason = "the rows no step rewrites")]
#![expect(clippy::cast_sign_loss, reason = "the rows no step rewrites")]
#![expect(clippy::let_underscore_must_use, reason = "the rows no step rewrites")]
#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
// A forgotten owner never releases what it holds, such as a modem clock lease,
// so radio ownership must end in `Drop`.
#![deny(clippy::mem_forget)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        clippy::multiple_unsafe_ops_per_block,
        clippy::panic_in_result_fn,
        clippy::allow_attributes,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable,
    reason = "the rows no step rewrites"
)]

//! ESP32-S31 register transactions and affine radio ownership.
//!
//! [`root`] claims the chip once and splits the PAC's partitions by domain:
//! the bootstrap's owners ([`boot`]), the platform's chip bindings
//! ([`platform`], [`cores`]), the ordinary peripheral blocks
//! ([`peripherals`]) and the protocol-neutral radio root, which composes the
//! radio partitions into exclusive protocol routes. [`domain`] holds the
//! shared radio partitions and PHY state of concurrently running protocols,
//! owned by value by the radio system. [`owner`] holds the running Wi-Fi MAC
//! owner and grants bounded capabilities; [`ieee80211::client`] brings Wi-Fi
//! up as a client of the radio domain.
//! [`phy`], [`ieee80211`], [`bluetooth`] and [`ieee802154`] implement domain
//! operations through those capabilities. [`memory`] holds the DMA memory
//! core. [`types`] exposes value contracts without granting PAC access.
//! Protocol policy and executor waits belong to their respective protocol
//! and runtime crates.

#[cfg(any(test, all(feature = "test-support", not(target_arch = "riscv32"))))]
extern crate std;

#[cfg(any(test, feature = "test-support"))]
extern crate alloc;

#[cfg(any(test, feature = "test-support"))]
pub mod regions;

use core::future::Future;

use crate::radio::ieee80211::registers::{
    MacInterruptEnableRegisters as PacMacInterruptEnableRegisters,
    MacInterruptEventRegisters as PacMacInterruptEventRegisters,
    MacPowerInterruptRegisters as PacMacPowerInterruptRegisters,
};
use crate::radio::phy::RadioPhyRegisters;

pub mod power;
pub mod radio;
pub mod system;
pub mod types;
pub mod wait;

pub(crate) use system::owner::phy_pac_mut;
pub(crate) use system::owner::{phy_blocks, phy_blocks_mut, sealed};

/// The word of a layout image, read by probes and tests alone.
pub use oer_chips_esp32s31_pac::LayoutWord;
/// The memory layouts the radio hardware reads and writes in RAM, from the
/// PAC: the protocol layers above reach them through these types only.
pub use oer_chips_esp32s31_pac::layouts;
pub mod peripherals;
