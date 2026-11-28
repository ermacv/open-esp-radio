//! Wi-Fi as a client of the shared radio domain.
//!
//! The concurrent split hands Wi-Fi its MAC partition (its interrupt banks
//! belong to the radio interrupt handler, which the root hands them to);
//! the modem clocks and every shared register stay with the radio domain.
//! These owners follow ESP-IDF's bring-up: Wi-Fi's power-up (its power gate,
//! its low-power clock, its block's reset), then
//! `modem_clock_module_enable(PERIPH_WIFI_MODULE)`, then the Wi-Fi
//! initialized status. Each stage proves only its own step; MAC, PHY and RF
//! readiness are later stages.
//!
//! A clocked client borrows its capabilities with the radio domain: the
//! cold MAC HAL borrows the shared registers, while channel operations consume
//! owned PHY custody. The MAC reset pulses through the domain, and the runtime MAC
//! HAL needs no radio domain because the Wi-Fi hot path touches Wi-Fi registers
//! only. After cold MAC setup [`WifiClocked::into_running`] hands out the
//! task-side [`RadioAccess`]; [`WifiClocked::from_running`] takes a stopped
//! runtime epoch back.

use crate::radio::ieee80211::channel::RadioChannelHal;

use crate::radio::ieee80211::registers::{WifiRadioRegisters, WifiRxDmaRegisters};

use crate::{
    radio::domain::{CoexAbsent, RadioDomain, WifiClient},
    radio::ieee80211::{
        mac::{WifiMacColdHal, WifiMacHal},
        station_wake::StationWakeState,
    },
    radio::modem::shared_clock::WifiLowPowerFound,
    system::owner::RadioAccess,
    system::root::WifiPartition,
};

/// The Wi-Fi MAC register set. The MAC's interrupt banks belong to the radio
/// interrupt handler, and the receive walker's registers to the receive
/// ring's parts ([`WifiCold::from_partition`]).
struct WifiClientRegisters {
    mac: WifiRadioRegisters,
}

/// Unpowered Wi-Fi client holding its partition.
///
/// Construction performs no MMIO and proves neither power nor clocks.
#[must_use = "the Wi-Fi client retains its radio partition"]
pub struct WifiCold {
    registers: WifiClientRegisters,
}

/// Wi-Fi client powered up; its module clocks are off. It keeps what its
/// power-up found of its low-power clock, for its power-down.
#[must_use = "the powered Wi-Fi client is powered down to become cold again"]
pub struct WifiPowered {
    registers: WifiClientRegisters,
    low_power: WifiLowPowerFound,
}

/// Whether Wi-Fi is marked initialized for the modem clocks, as
/// `modem_clock_configure_wifi_status` records `esp_wifi_init` and
/// `esp_wifi_deinit`: the modem clock accounting's own name.
pub use oer_chips_family_radio_modem_clock::WifiInitialization;

/// Wi-Fi client with its module clocks enabled.
#[must_use = "the clocked Wi-Fi client must disable its clocks"]
pub struct WifiClocked {
    registers: WifiClientRegisters,
    initialized: WifiInitialization,
    station_wake: StationWakeState,
    clocks: WifiClocksOn,
}

/// The proof that the client was clocked and its MAC block not reset since:
/// what the block's first reset takes (`RadioDomain::reset_wifi_mac_block`).
/// One a clocking: `WifiPowered::enable_clocks` gives it. Every later reset is
/// one after a stop (`reset_stopped_wifi_mac_block`), so a reset under a
/// running MAC cannot be written.
///
/// ```compile_fail,E0451
/// use oer_chips_esp32s31_hal::radio::ieee80211::client::MacFirstReset;
/// let _made = MacFirstReset { _private: () };
/// ```
#[must_use = "the block's first reset takes it"]
pub struct MacFirstReset {
    pub(crate) _private: (),
}

/// Proof that the Wi-Fi module clocks are enabled.
///
/// A [`WifiClocked`] client holds it, and hands it out beside its running
/// epoch in [`WifiClocked::into_running`]; the clocks can be disabled only
/// after [`WifiClocked::from_running`] took it back. A running role
/// therefore proves its clocks to the shared PHY while its registers belong
/// to its datapath.
///
/// ```compile_fail,E0277
/// use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocksOn;
/// fn requires_clone<T: Clone>() {}
/// requires_clone::<WifiClocksOn>();
/// ```
///
/// It carries what Wi-Fi's power-up found of its low-power clock, for the
/// power-down after the clocks' release.
#[must_use = "the proof returns to its clocked Wi-Fi client"]
pub struct WifiClocksOn {
    low_power: WifiLowPowerFound,
}

impl WifiCold {
    /// Take the partition of a concurrent split: the client, and the receive
    /// walker's registers by value, which the receive ring's parts hold
    /// (`RxRingParts`). This performs no MMIO.
    pub fn from_partition(partition: WifiPartition) -> (Self, WifiRxDmaRegisters) {
        let (mac, rx_dma) = partition.into_parts();
        (
            Self {
                registers: WifiClientRegisters {
                    mac: WifiRadioRegisters::new(mac),
                },
            },
            rx_dma,
        )
    }

    /// Return the partition, with the walker's registers. This performs no
    /// MMIO.
    pub fn into_partition(self, rx_dma: WifiRxDmaRegisters) -> WifiPartition {
        let WifiClientRegisters { mac } = self.registers;
        WifiPartition::from_parts(mac.into_partition(), rx_dma)
    }

    /// Power Wi-Fi up, after the PHY's registration: its power gate opens
    /// first, its low-power clock is selected after reading what it was,
    /// and its baseband and MAC are reset, as at every power-up. Nothing
    /// else: every field the radio's modules share is the modem clock
    /// accounting's. This cannot refuse.
    pub fn power_up(self, radio: &mut RadioDomain) -> WifiPowered {
        let low_power = radio.power_up_wifi(&self.registers.mac);
        WifiPowered {
            registers: self.registers,
            low_power,
        }
    }
}

impl WifiPowered {
    /// Power Wi-Fi down, outside coexistence (`coex`): its low-power clock
    /// goes back to what its power-up found, and its power gate closes
    /// last. This cannot refuse.
    pub fn power_down(self, radio: &mut RadioDomain, _coex: &CoexAbsent<WifiClient>) -> WifiCold {
        radio.power_down_wifi(&self.registers.mac, self.low_power);
        WifiCold {
            registers: self.registers,
        }
    }

    /// Enable the Wi-Fi module clocks through the modem clock accounting:
    /// `modem_clock_module_enable(PERIPH_WIFI_MODULE)`. Only dependencies no
    /// other module holds are switched on. This consumes the one powered
    /// Wi-Fi owner, so the hold it makes is Wi-Fi's one.
    pub fn enable_clocks(self, radio: &mut RadioDomain) -> (WifiClocked, MacFirstReset) {
        radio.enable_wifi_clocks(&self.registers.mac);
        (
            WifiClocked {
                registers: self.registers,
                initialized: WifiInitialization::Uninitialized,
                station_wake: StationWakeState::default(),
                clocks: WifiClocksOn {
                    low_power: self.low_power,
                },
            },
            MacFirstReset { _private: () },
        )
    }
}

impl WifiClocked {
    /// Mark Wi-Fi initialized (`esp_wifi_init` success) or no longer
    /// initialized (`esp_wifi_deinit`), as `modem_clock_configure_wifi_status`
    /// does.
    pub fn set_initialized(&mut self, radio: &mut RadioDomain, initialized: WifiInitialization) {
        radio.set_wifi_initialized(&self.registers.mac, initialized);
        self.initialized = initialized;
    }

    /// A clocked owner over a host-test partition, without MMIO and without
    /// claiming any clock state.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "riscv32")))]
    #[doc(hidden)]
    pub fn for_host_test(cold: WifiCold) -> Self {
        Self {
            registers: cold.registers,
            initialized: WifiInitialization::Uninitialized,
            station_wake: StationWakeState::default(),
            clocks: WifiClocksOn {
                low_power: WifiLowPowerFound::for_host_test(),
            },
        }
    }

    /// The proof that this client's clocks are enabled.
    pub const fn clocks_on(&self) -> &WifiClocksOn {
        &self.clocks
    }

    /// Whether Wi-Fi is marked initialized.
    pub const fn initialized(&self) -> WifiInitialization {
        self.initialized
    }

    /// Borrow the cold MAC HAL over the Wi-Fi partition, with the walker's
    /// registers lent for the preparation's two `RX_CONTROL` edges, for the
    /// cold preparation that follows the block's reset (`initialize_wifi_mac`
    /// takes that reset's proof).
    pub fn cold_mac_hal<'a>(
        &'a mut self,
        rx_dma: &'a mut WifiRxDmaRegisters,
    ) -> WifiMacColdHal<'a> {
        WifiMacColdHal::from_partition(&mut self.registers.mac, rx_dma)
    }

    /// Borrow the runtime MAC HAL over the MAC alone.
    pub fn wifi_mac_hal(&mut self) -> WifiMacHal<'_> {
        WifiMacHal::from_mac(&mut self.registers.mac)
    }

    /// Lend one channel operation its registers: this client's MAC, the
    /// platform and the shared PHY borrowed from the radio domain.
    pub fn channel_hal<'hal, P>(
        &'hal mut self,
        platform: &'hal mut P,
        radio: &'hal mut crate::radio::domain::RadioDomain,
    ) -> RadioChannelHal<'hal, P> {
        let (phy, restore) = radio.phy_parts_mut();
        RadioChannelHal::from_leased(platform, &mut self.registers.mac, phy, restore)
    }

    /// Split the clocked client into the task-side runtime owner and the
    /// proof that the clocks stay on. The taking makes this split before the
    /// MAC's reset, to lend the proof to it, and joins the two again
    /// ([`Self::from_running`]) for the cold preparation. The MAC's
    /// interrupts stay masked until the radio interrupt handler activates
    /// them. This performs no MMIO.
    pub fn into_running(self) -> (RadioAccess, WifiClocksOn) {
        let WifiClientRegisters { mac } = self.registers;
        (
            RadioAccess::from_clocked(mac, self.station_wake, self.initialized),
            self.clocks,
        )
    }

    /// Take back a stopped runtime epoch.
    ///
    /// The caller must have completed its protocol stop: no DMA owner may
    /// remain outside this value, and the radio interrupt handler has closed
    /// the MAC's interrupt epoch. This performs no MMIO; the Wi-Fi clocks
    /// stay enabled.
    pub fn from_running(runtime: RadioAccess, clocks: WifiClocksOn) -> Self {
        let (mac, station_wake, initialized) = runtime.into_clocked_parts();
        Self {
            registers: WifiClientRegisters { mac },
            initialized,
            station_wake,
            clocks,
        }
    }

    /// Release the Wi-Fi module clocks of this stopped client: Wi-Fi is
    /// marked no longer initialized (`esp_wifi_deinit`), then
    /// `modem_clock_module_disable(PERIPH_WIFI_MODULE)` switches off only
    /// the dependencies no other module holds. The caller has recovered the
    /// task owner into this value; its hold is the release's.
    pub fn release_clocks(mut self, radio: &mut RadioDomain) -> WifiPowered {
        self.set_initialized(radio, WifiInitialization::Uninitialized);
        radio.release_wifi_clocks(&self.registers.mac);
        let WifiClocksOn { low_power } = self.clocks;
        WifiPowered {
            registers: self.registers,
            low_power,
        }
    }
}

#[cfg(test)]
mod tests;
