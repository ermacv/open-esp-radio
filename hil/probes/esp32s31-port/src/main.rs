#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]

//! The ESP32-S31's Wi-Fi port on the stand, with the data engine over it: frames each way
//! between an access point and its stations, how each chain settled, and a second start. See the README.

#[cfg(target_arch = "riscv32")]
mod ask;
#[cfg(target_arch = "riscv32")]
mod console;
#[cfg(target_arch = "riscv32")]
mod ends;
#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod lines;
#[cfg(target_arch = "riscv32")]
mod memory;
#[cfg(target_arch = "riscv32")]
mod nap;
#[cfg(target_arch = "riscv32")]
mod network;
#[cfg(target_arch = "riscv32")]
mod owner;
#[cfg(target_arch = "riscv32")]
mod radio;
#[cfg(target_arch = "riscv32")]
mod role;
#[cfg(target_arch = "riscv32")]
mod run;
#[cfg(target_arch = "riscv32")]
#[expect(
    unsafe_code,
    reason = "the probe writes a word that is the port's, and looks at memory that nobody holds"
)]
mod watch;
#[cfg(target_arch = "riscv32")]
mod work;

/// The channel of both boards: the stand's.
#[cfg(target_arch = "riscv32")]
mod channel {
    use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

    pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(13, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("channel 13 at 20 MHz is a 2.4-GHz channel"),
    };
}

/// The clock of the data level's timer.
#[cfg(target_arch = "riscv32")]
pub(crate) type LevelClock = oer_soc_espressif_esp32s31_composition::start::SystemClock;

/// The targets the probe transmits at, before the regulatory ceiling: the product's.
#[cfg(target_arch = "riscv32")]
pub(crate) fn transmit_targets()
-> oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile {
    oer_soc_espressif_esp32s31_drivers_radio_phy::PhyTxTargetPowerProfile::PRODUCTION
}

#[cfg(not(target_arch = "riscv32"))]
fn main() {}
