//! The ESP32-S31's Wi-Fi over a journal of register accesses: the port's own values, put together by
//! its own constructors of the parts that the PAC gives out over the journal's memories, and lent to
//! a test. The PHY's are its own package's (`drivers/radio/phy`, `hooked`). What a test needs of the blocks alone lies in `testing/models`.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_portable_machine_model::{Answers, JournalLog, JournalPlaces};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, WifiBusHeld, hooked::clocks};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    hooked, places::PhyPlaces, registers::PhyRegisters,
};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked::parts;

use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_block::{AtReset, Mac, Open, receive::Limits};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    client::{LendsRadio, OpenMac, ResetMac, WifiOff},
    places::MacPlaces,
    registers::{MacInterruptEventRegisters, RadioAccess, WifiPartition, WifiRxDmaRegisters},
};

/// The DMA memory of the image that a journal's run stands for.
pub const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The radio's clocks with nothing held and the PHY's words, for a test of Wi-Fi's level without a PHY.
pub struct ClocksAndPhy<P: PhyPlaces> {
    pub clocks: RadioClocks<P>,
    pub phy: PhyRegisters<P>,
}

impl<P: MacPlaces + PhyPlaces> LendsRadio for ClocksAndPhy<P> {
    type Placement = P;
    fn clocks(&mut self) -> &mut RadioClocks<P> {
        &mut self.clocks
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.phy.write_back_in_the_mac(width, wifi);
    }
}

/// Both over `log`.
fn clocks_and_phy<H: Hook>(log: &H) -> ClocksAndPhy<HookedPlaces<'_, H>> {
    ClocksAndPhy {
        clocks: clocks(log),
        phy: hooked::registers(log),
    }
}

/// Wi-Fi's partition over `log`.
fn partition<H: Hook>(log: &H) -> WifiPartition<HookedPlaces<'_, H>> {
    let parts = parts(log);
    WifiPartition {
        mac: parts.wifi_mac,
        rx_dma: parts.wifi_rx_dma,
        interrupts: parts.wifi_interrupts,
        local_time: parts.mac_local_time,
        dma: DMA_MEMORY,
    }
}

/// The Wi-Fi MAC's registers over `log`, the MAC taken as open.
fn mac<H: Hook>(log: &H) -> OpenMac<HookedPlaces<'_, H>> {
    let (off, _walker) = RadioAccess::new(partition(log));
    off.modelled(|_off| Open::of_modelled(Mac::hooked(log)))
}

/// Lend `run` the Wi-Fi MAC's registers over `log`.
pub fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    run: impl FnOnce(&mut OpenMac<JournalPlaces<'l, A, M>>) -> R,
) -> R {
    run(&mut mac(log))
}

/// What a run of the MAC holds and its stop needs, all over one journal or what stands before it: the
/// radio's clocks and the PHY's words, the MAC's registers taken as clocked and the
/// receive walker's registers.
pub struct MacParts<'l, H: Hook> {
    /// What resets the MAC's block and writes the PHY's words back in it.
    pub radio: ClocksAndPhy<HookedPlaces<'l, H>>,
    /// The MAC's registers.
    pub access: OpenMac<HookedPlaces<'l, H>>,
    /// The walker's registers.
    pub walker: WifiRxDmaRegisters<HookedPlaces<'l, H>>,
    /// The first interrupt bank's words that the handler has.
    pub events: MacInterruptEventRegisters<HookedPlaces<'l, H>>,
}

/// Give `run` a run's [`MacParts`] over `log`.
pub fn with_mac_parts<'l, H: Hook, R>(log: &'l H, run: impl FnOnce(MacParts<'l, H>) -> R) -> R {
    run(MacParts {
        radio: clocks_and_phy(log),
        access: mac(log),
        walker: WifiRxDmaRegisters::<HookedPlaces<'l, H>>::hooked(log, Limits::round(DMA_MEMORY)),
        events: MacInterruptEventRegisters::<HookedPlaces<'l, H>>::hooked(log),
    })
}

/// `access` taken as the MAC of a run, whose timers may run too: nothing is written for it.
pub fn running<P: MacPlaces>(access: OpenMac<P>) -> OpenMac<P> {
    access.modelled_run()
}

/// `access` taken as a MAC at its reset, which no block went through: nothing is written for it.
pub fn at_reset<P: MacPlaces>(access: OpenMac<P>) -> ResetMac<P> {
    access.modelled(|mac| AtReset::of_modelled(mac.into_modelled()))
}

/// Wi-Fi off, its MAC's registers over `log`.
pub fn wifi_off<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> WifiOff<JournalPlaces<'_, A, M>> {
    let (wifi, _walker) = WifiOff::from_partition(partition(log));
    wifi
}
