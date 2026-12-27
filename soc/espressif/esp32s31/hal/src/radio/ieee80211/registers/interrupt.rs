//! The MAC and WDEVPWR interrupt banks.
//!
//! The MAC bank's enable is the MAC's own word (`Mac::open_interrupts`); its events (the raw,
//! status and clear words) are the MAC's and its handler's, which samples and acknowledges
//! them for the image's life. The
//! event-status words are acknowledged only through the generated sample and
//! acknowledgement, of either bank. WDEVPWR's two parts are the port's.

use oer_ip_espressif_wifi_mac_block::Open;
use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_ip_espressif_wifi_mac_block::registers::InterruptEvents;
use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    modem_pwr,
    modem_pwr::{WifiMacPowerInterruptEnable, WifiMacPowerInterruptEvents},
};

use oer_portable_values_bounded::{Set, members};

use crate::radio::ieee80211::registers::{Chip, MacPlacement, WifiRadioRegisters};

members! {
    /// Semantic MAC work causes recovered from reviewed vendor transactions.
    ///
    /// These are not register lanes. The generated PAC owns STATUS field
    /// geometry; higher layers can only combine named causes.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacInterruptCause {
        TxComplete,
        TxQueueCollision,
        RxSuccess,
        TxTimeout,
    }
}

/// A set of MAC work causes.
pub type MacInterruptEvents = Set<MacInterruptCause>;

members! {
    /// What a sampled MAC interrupt image holds beside its work causes.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacInterruptSideEvent {
        /// An acknowledge-only auxiliary RX event.
        Auxiliary,
        /// A cause no driver handles.
        Unhandled,
        /// The vendor's fatal assertion: what raises it is not known.
        FatalAssertion,
    }
}

/// Semantic partition of one sampled MAC interrupt image.
///
/// Higher layers route qualified work, acknowledge-only auxiliary events and
/// opaque evidence without applying masks to the sampled register.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MacInterruptObservation {
    pub(crate) work_events: MacInterruptEvents,
    pub(crate) side_events: Set<MacInterruptSideEvent>,
}

impl MacInterruptObservation {
    /// Construct semantic evidence for a host-side interrupt implementation.
    ///
    /// No register image enters this API: test doubles name the causes they
    /// simulate in the same vocabulary consumed by the MAC driver.
    pub const fn from_semantic_events(
        work_events: MacInterruptEvents,
        side_events: Set<MacInterruptSideEvent>,
    ) -> Self {
        Self {
            work_events,
            side_events,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.work_events.is_empty() && self.side_events.is_empty()
    }

    pub const fn side_events(self) -> Set<MacInterruptSideEvent> {
        self.side_events
    }

    pub const fn work_events(self) -> MacInterruptEvents {
        self.work_events
    }

    pub const fn has_auxiliary_event(self) -> bool {
        self.side_events
            .includes(MacInterruptSideEvent::Auxiliary.set())
    }

    pub const fn has_unhandled_event(self) -> bool {
        self.side_events
            .includes(MacInterruptSideEvent::Unhandled.set())
    }

    /// The observation as the set a latch holds.
    pub fn seen(self) -> MacInterruptSeenSet {
        let cause = |cause: MacInterruptCause, seen: MacInterruptSeen| {
            Set::of_present([(self.work_events.contains(cause), seen)])
        };
        cause(MacInterruptCause::TxComplete, MacInterruptSeen::TxComplete)
            .union(cause(
                MacInterruptCause::TxQueueCollision,
                MacInterruptSeen::TxQueueCollision,
            ))
            .union(cause(
                MacInterruptCause::RxSuccess,
                MacInterruptSeen::RxSuccess,
            ))
            .union(cause(
                MacInterruptCause::TxTimeout,
                MacInterruptSeen::TxTimeout,
            ))
            .union(Set::of_present([(
                self.has_auxiliary_event(),
                MacInterruptSeen::Auxiliary,
            )]))
            .union(Set::of_present([(
                self.has_unhandled_event(),
                MacInterruptSeen::Unhandled,
            )]))
            .union(Set::of_present([(
                self.side_events
                    .contains(MacInterruptSideEvent::FatalAssertion),
                MacInterruptSeen::FatalAssertion,
            )]))
    }
}

members! {
    /// What the MAC handler saw in its samples since its reader's last
    /// take: the work causes, the side events, the fatal assertion with
    /// whether its word was kept, and how an entry ended that left its line closed.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacInterruptSeen {
        TxComplete,
        TxQueueCollision,
        RxSuccess,
        TxTimeout,
        /// An acknowledge-only auxiliary RX event.
        Auxiliary,
        /// A cause no driver handles.
        Unhandled,
        /// The fatal assertion.
        FatalAssertion,
        /// A fatal sample whose word was not kept: a word kept earlier was
        /// not yet taken.
        FatalWordNotKept,
        /// A cause that rose again behind each clear of one entry: it stands.
        Standing,
        /// An entry whose first sample held no cause.
        Nothing,
    }
}

/// A set of what the MAC handler saw: what its latch holds.
pub type MacInterruptSeenSet = Set<MacInterruptSeen>;

/// One sampled MAC interrupt image which can be acknowledged exactly once:
/// the generated sample of `STATUS`.
#[must_use = "an interrupt snapshot must be inspected and acknowledged"]
pub struct MacInterruptSnapshot(wifi_mac::MacInterruptSnapshot);

/// The causes that an acknowledgement cleared, bit by bit: what a later sample is compared with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClearedMacInterrupts(u32);

impl MacInterruptSnapshot {
    /// Complete sampled diagnostic value; grants no acknowledgement authority.
    pub const fn bits(&self) -> u32 {
        self.0.bits()
    }

    /// Whether it holds no cause.
    pub const fn is_empty(&self) -> bool {
        self.bits() == 0
    }

    /// Whether one of the causes that `cleared` names is up again. By the word's bits: two causes
    /// that an observation gives one name are two here.
    pub const fn holds_again(&self, cleared: ClearedMacInterrupts) -> bool {
        self.bits() & cleared.0 != 0
    }

    pub fn observation(&self) -> MacInterruptObservation {
        let sample = &self.0;
        let work_events = Set::of_present([
            (sample.tx_complete(), MacInterruptCause::TxComplete),
            (
                sample.tx_queue_collision(),
                MacInterruptCause::TxQueueCollision,
            ),
            (sample.rx_success(), MacInterruptCause::RxSuccess),
            (sample.tx_timeout(), MacInterruptCause::TxTimeout),
        ]);
        let auxiliary_event =
            sample.rx_associated_auxiliary_5() || sample.rx_associated_auxiliary_24();
        let unhandled_event = sample.bits_0_4_opaque().get() != 0
            || sample.bit_6_opaque()
            || sample.bits_9_10_opaque().get() != 0
            || sample.watchdog()
            || sample.bit_12_opaque()
            || sample.bit_13_opaque()
            || sample.sta_beacon_filter()
            || sample.bits_16_18_opaque().get() != 0
            || sample.bit_20_opaque()
            || sample.bit_22_opaque()
            || sample.bit_23_opaque()
            || sample.bits_25_26_opaque().get() != 0
            || sample.wdev_timer_0()
            || sample.wdev_timer_1()
            || sample.bits_29_31_opaque().get() != 0;
        MacInterruptObservation::from_semantic_events(
            work_events,
            Set::of_present([
                (auxiliary_event, MacInterruptSideEvent::Auxiliary),
                (unhandled_event, MacInterruptSideEvent::Unhandled),
                (
                    sample.fatal_assertion(),
                    MacInterruptSideEvent::FatalAssertion,
                ),
            ]),
        )
    }
}

impl core::fmt::Debug for MacInterruptSnapshot {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("MacInterruptSnapshot")
            .field(&self.observation())
            .finish()
    }
}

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

/// Proof that the connected-STA hardware policy was applied.
///
/// Construction is private to the CONTROL transaction below.
#[must_use = "connected STA interrupt activation requires this preparation proof"]
pub struct ConnectedStaWithoutPowerSavePrepared {
    _private: (),
}

impl<M: MacPlacement, Q> WifiRadioRegisters<M, Open<M::Mac, Q>> {
    /// Disable vendor hardware beacon filtering before a connected STA epoch.
    ///
    /// SOURCE: complete `libpp[hal_mac.o]::hal_disable_sta_beacon_filter`
    /// clears CONTROL bits 2:0, then the matching interrupt-enable bit 15.
    /// Both constants of the enable word hold bit 15 clear
    /// (`Mac::open_interrupts`),
    /// so the source is masked before and after this edge.
    pub fn prepare_connected_sta_without_power_save(
        &mut self,
    ) -> ConnectedStaWithoutPowerSavePrepared {
        self.mac
            .sta_beacon_filter
            .modify_sta_beacon_filter_control(|w| {
                w.clear_beacon_filter_enable()
                    .clear_broadcast_wakeup_enable()
                    .clear_unicast_wakeup_enable();
            });
        ConnectedStaWithoutPowerSavePrepared { _private: () }
    }
}

/// Mask every WDEVPWR cause: the whole enable image zero, in one
/// read-modify-write that sets every field.
///
/// SOURCE: `BLOB_LIBPP_HAL_TSF_TIMER` (`mask_mac_power_interrupts`).
fn mask_mac_power_interrupts<P: Placement>(enable: &mut WifiMacPowerInterruptEnable<P>) {
    enable.modify_enable(|w| {
        w.set_tbtt_3(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_tbtt_2(oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled)
        .set_tbtt_1(oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled)
        .set_tbtt_0(oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled)
        .set_tsf_timer_3(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_tsf_timer_2(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_tsf_timer_1(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_tsf_timer_0(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_bits_8_16_opaque(U32::constant::<0>())
        .set_beacon_filter_wake(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .clear_bit_18_opaque()
        .set_beacon_miss(
            oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Disabled,
        )
        .set_bits_20_31_opaque(U32::constant::<0>());
    });
}

/// The WDEVPWR interrupt bank: its enable, status and clear words.
///
/// The receive port holds it; no other owner of these words exists.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacPowerInterruptRegisters<M: MacPlacement = Chip> {
    enable: WifiMacPowerInterruptEnable<M::Power>,
    events: WifiMacPowerInterruptEvents<M::Power>,
}

impl<M: MacPlacement> MacPowerInterruptRegisters<M> {
    /// Take the bank. This performs no MMIO.
    pub(crate) const fn new(
        enable: WifiMacPowerInterruptEnable<M::Power>,
        events: WifiMacPowerInterruptEvents<M::Power>,
    ) -> Self {
        Self { enable, events }
    }

    /// Mask every WDEVPWR cause without acknowledging one.
    ///
    /// Publishes the all-zero ENABLE image, then orders the write. A
    /// pending local TSF timer0/1/2/3 or station TBTT0 cause stays in RAW while
    /// STATUS and output go low in the tested configurations.
    /// A STATUS sample taken after masking cannot acknowledge hidden pending;
    /// retain a positive sample or use [`Self::clear_standing_power_interrupts`].
    /// SOURCE: HW8_S31_WIFI_TSF_MASK_20261026 (timer0/1);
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
    /// SOURCE: BLOB_S31_PWR_FIQ_BANK_FORWARDING_20261027 (the vendor's handler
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
    /// SOURCE: complete pinned `libpp[hal_tsf.o]::hal_enable_sta_tbtt`
    /// enables the station TBTT event in the WDEVPWR enable word. One
    /// interrupt epoch serves every Wi-Fi role in turn, so the mask stays
    /// enabled and the station TBTT enable, which only a connected station
    /// sets, gates it.
    pub fn enable_station_tbtt_interrupt(&mut self) {
        self.enable.modify_enable(|w| {
            w.set_tbtt_0(
                oer_soc_espressif_esp32s31_pac::modem_pwr::dictionaries::EventEnable::Enabled,
            );
        });
        self.enable.order(Fence::All);
    }

    /// Sample the complete masked WDEVPWR event image.
    ///
    /// SOURCE: complete `libpp[hal_tsf.o]::hal_pwr_interrupt_get_event`.
    pub fn power_interrupt_status(&self) -> MacPowerInterruptSnapshot {
        MacPowerInterruptSnapshot(self.events.sample_mac_power_interrupt())
    }

    /// Acknowledge the complete sampled WDEVPWR event image.
    ///
    /// SOURCE: complete `libpp[hal_tsf.o]::hal_pwr_interrupt_clr_event`
    /// stores its argument to the clear word.
    pub fn acknowledge_power_interrupts(&mut self, snapshot: MacPowerInterruptSnapshot) {
        self.events.acknowledge_mac_power_interrupt(snapshot.0);
        self.events.order(Fence::All);
    }
}

/// The MAC interrupt bank's events: its raw, status and clear words, which
/// the MAC handler holds for the image's life. The enable word is the MAC's.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEventRegisters<M: MacPlacement = Chip> {
    pub(crate) events: InterruptEvents<M::Mac>,
}

impl<M: MacPlacement> MacInterruptEventRegisters<M> {
    /// Take the event words. This performs no MMIO.
    pub(crate) const fn new(events: InterruptEvents<M::Mac>) -> Self {
        Self { events }
    }

    /// The whole RAW word, beside a sample of STATUS that holds the fatal assertion: what else
    /// stood then.
    /// SOURCE: BLOB_LIBPP_WIFI_IRQ_FACTS_20261026, BLOB_LIBPP_ISR_REGISTER_DUMP.
    pub fn mac_interrupt_raw_word(&self) -> u32 {
        self.events.sample_mac_interrupt_raw().bits()
    }

    /// Sample the complete MAC interrupt status image.
    ///
    /// SOURCE: complete `libpp.a::hal_mac_interrupt_get_event` proves the
    /// status address and complete `libpp[wdev.o]::wDev_ProcessFiq` consumes exactly this
    /// status image. The runtime mask is configured before IRQ activation and
    /// is not sampled by the vendor FIQ transaction.
    pub fn mac_interrupt_status(&self) -> MacInterruptSnapshot {
        MacInterruptSnapshot(self.events.sample_mac_interrupt())
    }

    /// Acknowledge the complete sampled event image, then order the ISR edge.
    ///
    /// SOURCE: complete `libpp.a::hal_mac_interrupt_clr_event` is one
    /// full-width store to the write-to-clear register.
    pub fn acknowledge_mac_interrupts(
        &mut self,
        snapshot: MacInterruptSnapshot,
    ) -> ClearedMacInterrupts {
        let cleared = ClearedMacInterrupts(snapshot.bits());
        self.events.acknowledge_mac_interrupt(snapshot.0);
        self.events.order(Fence::All);
        cleared
    }
}

#[cfg(test)]
mod tests;
