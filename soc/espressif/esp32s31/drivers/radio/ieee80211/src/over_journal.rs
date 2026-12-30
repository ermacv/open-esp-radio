//! The port's radio over a journal of register accesses, for the tests of this crate: `testing/radio` lends the same
//! to those above it, and is built over another copy of this one.

use oer_ip_espressif_wifi_mac_block::{AtReset, Mac, Open, receive::Limits};
use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_hal::radio::{
    clocks::{RadioClocks, WifiBusHeld},
    partitions::{RadioHardware, RadioPartitions, RadioParts},
    phy::{PhyChannelWidth, PhyModule, PhyPartition},
    places::RadioPlaces,
};
use oer_soc_espressif_esp32s31_testing_radio::{parts, reference};

use crate::{
    client::{LendsRadio, OpenMac, ResetMac, WifiOff},
    places::MacPlaces,
    registers::{MacInterruptEventRegisters, RadioAccess, WifiRxDmaRegisters},
};

/// The DMA memory of the image that a journal's run stands for.
pub(crate) const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The PHY's module, given to `run`: of a radio that is split over `log`, its modem clocks free.
pub(crate) fn with_phy_module<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(PhyModule<'_, HookedPlaces<'l, H>>) -> R,
) -> R {
    let RadioPartitions {
        mut clocks,
        mut phy,
        mut analog,
        ..
    } = RadioHardware::compose(parts(log), 0..0).split(reference(log));
    run(PhyModule::over(&mut clocks, &mut phy, &mut analog))
}

/// The radio's clocks with nothing held and the PHY's words, for a test of Wi-Fi's level without a PHY.
pub(crate) struct ClocksAndPhy<P: RadioPlaces> {
    pub(crate) clocks: RadioClocks<P>,
    pub(crate) phy: PhyPartition<P>,
}

impl<P: MacPlaces> LendsRadio for ClocksAndPhy<P> {
    type Placement = P;
    fn clocks(&mut self) -> &mut RadioClocks<P> {
        &mut self.clocks
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.phy.write_back_in_the_mac(width, wifi);
    }
}

/// Both over `log`.
pub(crate) fn clocks_and_phy<H: Hook>(log: &H) -> ClocksAndPhy<HookedPlaces<'_, H>> {
    let RadioParts {
        radio_clocks,
        radio_phy,
        coexistence,
        shared_radio,
        ..
    } = parts(log);
    ClocksAndPhy {
        clocks: RadioClocks::new(radio_clocks, reference(log)),
        phy: PhyPartition::new(radio_phy, coexistence, shared_radio),
    }
}

/// The Wi-Fi MAC's registers over `log`, the MAC taken as open.
fn mac<H: Hook>(log: &H) -> OpenMac<HookedPlaces<'_, H>> {
    let partitions = RadioHardware::compose(parts(log), DMA_MEMORY).split(reference(log));
    let (off, _walker) = RadioAccess::new(partitions.wifi);
    off.modelled(|_off| Open::of_modelled(Mac::hooked(log)))
}

/// Lend `run` the Wi-Fi MAC's registers over `log`.
pub(crate) fn with_mac<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(&mut OpenMac<HookedPlaces<'l, H>>) -> R,
) -> R {
    run(&mut mac(log))
}

/// What a run of the MAC holds and its stop needs, all over one journal or what stands before it: the
/// radio's clocks and the PHY's words, the MAC's registers taken as clocked and the
/// receive walker's registers.
pub(crate) struct MacParts<'l, H: Hook> {
    /// What resets the MAC's block and writes the PHY's words back in it.
    pub(crate) radio: ClocksAndPhy<HookedPlaces<'l, H>>,
    /// The MAC's registers.
    pub(crate) access: OpenMac<HookedPlaces<'l, H>>,
    /// The walker's registers.
    pub(crate) walker: WifiRxDmaRegisters<HookedPlaces<'l, H>>,
    /// The first interrupt bank's words that the handler has.
    pub(crate) events: MacInterruptEventRegisters<HookedPlaces<'l, H>>,
}

/// Give `run` a run's [`MacParts`] over `log`.
pub(crate) fn with_mac_parts<'l, H: Hook, R>(
    log: &'l H,
    run: impl FnOnce(MacParts<'l, H>) -> R,
) -> R {
    run(MacParts {
        radio: clocks_and_phy(log),
        access: mac(log),
        walker: WifiRxDmaRegisters::<HookedPlaces<'l, H>>::hooked(log, Limits::round(DMA_MEMORY)),
        events: MacInterruptEventRegisters::<HookedPlaces<'l, H>>::hooked(log),
    })
}

/// `access` taken as the MAC of a run, whose timers may run too: nothing is written for it.
pub(crate) fn running<P: MacPlaces>(access: OpenMac<P>) -> OpenMac<P> {
    access.modelled_run()
}

/// `access` taken as a MAC at its reset, which no block went through: nothing is written for it.
pub(crate) fn at_reset<P: MacPlaces>(access: OpenMac<P>) -> ResetMac<P> {
    access.modelled(|mac| AtReset::of_modelled(mac.into_modelled()))
}

/// Wi-Fi off, its MAC's registers over `log`.
pub(crate) fn wifi_off<H: Hook>(log: &H) -> WifiOff<HookedPlaces<'_, H>> {
    let partitions = RadioHardware::compose(parts(log), DMA_MEMORY).split(reference(log));
    let (wifi, _walker) = WifiOff::from_partition(partitions.wifi);
    wifi
}
