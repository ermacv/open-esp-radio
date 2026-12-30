//! The port's Wi-Fi over a hook, for the tests of this package and of those above it: the root's partitions over the same
//! ([`oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked`]), and of them the port's own values, put together by
//! their constructors. This is their one maker.

use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_block::{AtReset, Mac, Open, receive::Limits};
use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, WifiBusHeld, hooked::clocks};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked::parts;

use crate::{
    client::{LendsRadio, OpenMac, ResetMac, WifiOff},
    places::MacPlaces,
    registers::{MacInterruptEventRegisters, RadioAccess, WifiPartition, WifiRxDmaRegisters},
};

/// The DMA memory of the image that a hook's run stands for.
pub const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The write of the words `W` that another owner has in the MAC's block, behind its reset.
pub type WriteBack<W> = fn(&mut W, PhyChannelWidth, &WifiBusHeld);

/// What Wi-Fi's level stands on without a PHY: the radio's clocks with nothing held, and the owner `W` of the other words
/// in the MAC's block, which the test names with its write-back: the PHY's registers are above this package's sight.
pub struct Below<P: MacPlaces, W> {
    pub clocks: RadioClocks<P>,
    pub words: W,
    write_back: WriteBack<W>,
}

impl<P: MacPlaces, W> LendsRadio for Below<P, W> {
    type Placement = P;
    fn clocks(&mut self) -> &mut RadioClocks<P> {
        &mut self.clocks
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        (self.write_back)(&mut self.words, width, wifi);
    }
}

/// [`Below`] over `log`.
pub fn below<H: Hook, W>(
    log: &H,
    words: W,
    write_back: WriteBack<W>,
) -> Below<HookedPlaces<'_, H>, W> {
    Below {
        clocks: clocks(log),
        words,
        write_back,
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
pub fn with_mac<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(&mut OpenMac<HookedPlaces<'l, H>>) -> R,
) -> R {
    run(&mut mac(log))
}

/// What a run of the MAC holds and its stop needs, all over one hook: the MAC's registers taken as clocked and the
/// receive walker's registers.
pub struct MacParts<'l, H: Hook> {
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
pub fn wifi_off<H: Hook>(log: &H) -> WifiOff<HookedPlaces<'_, H>> {
    let (wifi, _walker) = WifiOff::from_partition(partition(log));
    wifi
}
