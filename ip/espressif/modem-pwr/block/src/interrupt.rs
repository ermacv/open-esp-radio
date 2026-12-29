//! The WDEVPWR interrupt bank: its enable, and one sample of its events.
//!
//! The event-status word is acknowledged only through the generated sample and
//! acknowledgement. The MAC's own two banks are its unit's
//! (`oer_ip_espressif_wifi_mac_block::events`).

use crate::registers::{
    self as modem_pwr, InterruptEnable, InterruptEvents, clocks, dictionaries::EventEnable,
};
use oer_portable_machine_mmio::{
    Fence, InterruptSource, On, Placement, RegisterOwner, Shut, SourceNumber, StandsOn,
};
use oer_portable_values_bounded::{Set, bits::U32, members};

/// One sampled power-interrupt image with intentionally opaque bit semantics:
/// the generated sample of `POWER_INTERRUPT_STATUS`.
#[must_use = "an interrupt snapshot must be inspected and acknowledged"]
pub struct MacPowerInterruptSnapshot(modem_pwr::MacPowerInterruptSnapshot);

impl MacPowerInterruptSnapshot {
    pub fn observation(&self) -> MacPowerInterruptObservation {
        let sample = &self.0;
        // Only the station TSF's TBTT is ever enabled.
        let unhandled = sample.tbtt_1()
            || sample.tbtt_2()
            || sample.tbtt_3()
            || sample.bits_8_16_opaque().get() != 0
            || sample.beacon_filter_wake()
            || sample.bit_18_opaque()
            || sample.beacon_miss()
            || sample.bits_20_31_opaque().get() != 0;
        Set::of_present([
            (sample.tsf_timer_0(), MacPowerInterruptCause::TsfTimer0),
            (sample.tsf_timer_1(), MacPowerInterruptCause::TsfTimer1),
            (sample.tsf_timer_2(), MacPowerInterruptCause::TsfTimer2),
            (sample.tsf_timer_3(), MacPowerInterruptCause::TsfTimer3),
            (sample.tbtt_0(), MacPowerInterruptCause::StaTbtt),
            (unhandled, MacPowerInterruptCause::Unhandled),
        ])
    }
}

impl core::fmt::Debug for MacPowerInterruptSnapshot {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("MacPowerInterruptSnapshot")
            .field(&self.observation())
            .finish()
    }
}

members! {
    /// Semantic WDEVPWR causes sampled through generated PAC field
    /// accessors. Their places do not match WDEVPWR register geometry,
    /// which remains behind generated accessors.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacPowerInterruptCause {
        TsfTimer0,
        TsfTimer1,
        TsfTimer2,
        TsfTimer3,
        /// A cause no driver handles.
        Unhandled,
        /// The station TSF reached its target beacon transmission time.
        StaTbtt,
    }
}

/// A set of WDEVPWR causes.
pub type MacPowerInterruptObservation = Set<MacPowerInterruptCause>;

/// Mask every WDEVPWR cause: the whole enable image zero, in one
/// read-modify-write that sets every field.
///
/// SOURCE(esp32s31): `BLOB_LIBPP_HAL_TSF_TIMER` (`mask_mac_power_interrupts`).
fn mask_mac_power_interrupts<P: Placement>(enable: &mut InterruptEnable<P>) {
    enable.modify_enable(|w| {
        w.set_tbtt_3(EventEnable::Disabled)
            .set_tbtt_2(EventEnable::Disabled)
            .set_tbtt_1(EventEnable::Disabled)
            .set_tbtt_0(EventEnable::Disabled)
            .set_tsf_timer_3(EventEnable::Disabled)
            .set_tsf_timer_2(EventEnable::Disabled)
            .set_tsf_timer_1(EventEnable::Disabled)
            .set_tsf_timer_0(EventEnable::Disabled)
            .set_bits_8_16_opaque(U32::constant::<0>())
            .set_beacon_filter_wake(EventEnable::Disabled)
            .clear_bit_18_opaque()
            .set_beacon_miss(EventEnable::Disabled)
            .set_bits_20_31_opaque(U32::constant::<0>());
    });
}

/// The WDEVPWR interrupt bank at rest: its enable word lies behind the clock of Wi-Fi's part of the block and is shut;
/// its raw, status and clear words are what a handler has of a bank, and no handler's words are. A proof of the clock gives the bank ([`Self::opened`]).
///
/// No other owner of these words exists.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct ShutPowerInterrupts<P: Placement> {
    enable: Shut<InterruptEnable<P>, clocks::Wifi>,
    events: InterruptEvents<P>,
}

impl<P: Placement> ShutPowerInterrupts<P> {
    /// Take the bank. This performs no MMIO.
    pub const fn new(
        enable: Shut<InterruptEnable<P>, clocks::Wifi>,
        events: InterruptEvents<P>,
    ) -> Self {
        Self { enable, events }
    }

    /// The bank for as long as the clock that `clocks` shows is on.
    pub fn opened<'c, C>(&'c mut self, clocks: &'c C) -> MacPowerInterruptRegisters<On<'c, P>>
    where
        P: StandsOn<clocks::Wifi, C>,
    {
        MacPowerInterruptRegisters::new(self.enable.opened(clocks), self.events.lent())
    }
}

/// The WDEVPWR interrupt bank: its enable, status and clear words, their clock on.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacPowerInterruptRegisters<P: Placement> {
    enable: InterruptEnable<P>,
    events: InterruptEvents<P>,
}

impl<P: Placement> InterruptSource for MacPowerInterruptRegisters<P>
where
    InterruptEvents<P>: InterruptSource,
{
    const SOURCE: SourceNumber = <InterruptEvents<P> as InterruptSource>::SOURCE;
}

impl<P: Placement> MacPowerInterruptRegisters<P> {
    /// Take the bank. This performs no MMIO.
    pub const fn new(enable: InterruptEnable<P>, events: InterruptEvents<P>) -> Self {
        Self { enable, events }
    }

    /// Mask every WDEVPWR cause without acknowledging one.
    ///
    /// Publishes the all-zero ENABLE image, then orders the write. A
    /// pending local TSF timer0/1/2/3 or station TBTT0 cause stays in RAW while
    /// STATUS and output go low in the tested configurations.
    /// A STATUS sample taken after masking cannot acknowledge hidden pending;
    /// retain a positive sample or use [`Self::clear_standing_power_interrupts`].
    /// SOURCE(esp32s31): HW8_S31_WIFI_TSF_MASK_20261026 (timer0/1);
    /// HW26_S31_LOCAL_TBTT_20261027 (TBTT0);
    /// HW26_S31_TSF_TIMERS23_20261027 (timer2/3).
    pub fn mask_all_power_interrupts(&mut self) {
        mask_mac_power_interrupts(&mut self.enable);
        self.enable.order(Fence::All);
    }

    /// Mask the bank and acknowledge what stands in it: the enable at zero, one
    /// sample of RAW, which a mask hides nothing of, and that sample alone
    /// stored into the clear word. A cause that comes after the sample stays,
    /// masked, in RAW.
    ///
    /// SOURCE(esp32s31): BLOB_S31_PWR_FIQ_BANK_FORWARDING_20261027 (the vendor's handler
    /// stores its whole RAW sample into the clear word);
    /// HW8_S31_WIFI_TSF_MASK_20261026 (a kept sample clears under the mask).
    pub fn clear_standing_power_interrupts(&mut self) {
        self.mask_all_power_interrupts();
        let standing = self.events.sample_mac_power_interrupt_raw();
        self.events.acknowledge_mac_power_interrupt_raw(standing);
        self.events.order(Fence::All);
    }

    /// Enable the station TBTT event, then order the write.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp[hal_tsf.o]::hal_enable_sta_tbtt`
    /// enables the station TBTT event in the WDEVPWR enable word. One
    /// interrupt epoch serves every Wi-Fi role in turn, so the mask stays
    /// enabled and the station TBTT enable, which only a connected station
    /// sets, gates it.
    pub fn enable_station_tbtt_interrupt(&mut self) {
        self.enable.modify_enable(|w| {
            w.set_tbtt_0(EventEnable::Enabled);
        });
        self.enable.order(Fence::All);
    }

    /// Sample the complete masked WDEVPWR event image.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_tsf.o]::hal_pwr_interrupt_get_event`.
    pub fn power_interrupt_status(&self) -> MacPowerInterruptSnapshot {
        MacPowerInterruptSnapshot(self.events.sample_mac_power_interrupt())
    }

    /// Acknowledge the complete sampled WDEVPWR event image.
    ///
    /// SOURCE(esp32s31): complete `libpp[hal_tsf.o]::hal_pwr_interrupt_clr_event`
    /// stores its argument to the clear word.
    pub fn acknowledge_power_interrupts(&mut self, snapshot: MacPowerInterruptSnapshot) {
        self.events.acknowledge_mac_power_interrupt(snapshot.0);
        self.events.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
