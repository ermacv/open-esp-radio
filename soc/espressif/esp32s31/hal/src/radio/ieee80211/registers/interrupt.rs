//! The MAC and WDEVPWR interrupt banks.
//!
//! The MAC bank is two owners: its enable word, which the receive port
//! publishes and masks, and its events (the raw, status and clear words),
//! which the MAC handler samples and acknowledges for the image's life. The
//! event-status words are acknowledged only through the generated sample and
//! acknowledgement, of either bank. WDEVPWR's two parts are the port's.

use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
use oer_ip_espressif_wifi_mac_block::registers::{InterruptEnable, InterruptEvents};
use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    modem_pwr,
    modem_pwr::{WifiMacPowerInterruptEnable, WifiMacPowerInterruptEvents},
};

use oer_portable_values_bounded::{Set, members};

use crate::radio::ieee80211::registers::{
    Chip, MacInterruptMask, MacPlacement, WifiRadioRegisters,
};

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
    }
}

members! {
    /// What the MAC handler saw in its samples since its reader's last
    /// take: the work causes, the side events, and the fatal assertion with
    /// whether its word was kept.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacInterruptSeen {
        TxComplete,
        TxQueueCollision,
        RxSuccess,
        TxTimeout,
        /// An acknowledge-only auxiliary RX event.
        Auxiliary,
        /// A cause no driver handles.
        Unhandled,
        /// The fatal assertion, in RAW.
        FatalAssertion,
        /// A fatal sample whose word was not kept: a word kept earlier was
        /// not yet taken.
        FatalWordNotKept,
    }
}

/// A set of what the MAC handler saw: what its latch holds.
pub type MacInterruptSeenSet = Set<MacInterruptSeen>;

/// One sampled MAC interrupt image which can be acknowledged exactly once:
/// the generated sample of `STATUS`.
#[must_use = "an interrupt snapshot must be inspected and acknowledged"]
pub struct MacInterruptSnapshot(wifi_mac::MacInterruptSnapshot);

members! {
    /// Independently selectable RX-associated lanes of the MAC interrupt
    /// bank. The auxiliary names identify register lanes, not established
    /// event causes.
    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]    pub enum MacRxLane {
        Auxiliary5,
        Success,
        Auxiliary24,
    }
}

/// A set of RX-associated lanes of the MAC interrupt bank.
pub type MacRxInterrupts = Set<MacRxLane>;

impl MacInterruptSnapshot {
    /// Complete sampled diagnostic value; grants no acknowledgement authority.
    pub const fn bits(&self) -> u32 {
        self.0.bits()
    }

    pub fn rx_causes(&self) -> MacRxInterrupts {
        Set::of_present([
            (self.0.rx_associated_auxiliary_5(), MacRxLane::Auxiliary5),
            (self.0.rx_success(), MacRxLane::Success),
            (self.0.rx_associated_auxiliary_24(), MacRxLane::Auxiliary24),
        ])
    }

    /// Consume this sample, retaining only selected RX lanes for acknowledgement.
    /// Unselected causes remain unacknowledged; this never selects a later arrival.
    pub const fn retain_rx_causes(self, selected: MacRxInterrupts) -> Self {
        Self(
            self.0
                .drop_bits_0_4_opaque()
                .retain_rx_associated_auxiliary_5_if(selected.includes(MacRxLane::Auxiliary5.set()))
                .drop_bit_6_opaque()
                .drop_tx_complete()
                .drop_tx_queue_collision()
                .drop_bits_9_10_opaque()
                .drop_watchdog()
                .drop_bit_12_opaque()
                .drop_bit_13_opaque()
                .retain_rx_success_if(selected.includes(MacRxLane::Success.set()))
                .drop_sta_beacon_filter()
                .drop_bits_16_18_opaque()
                .drop_tx_timeout()
                .drop_bit_20_opaque()
                .drop_fatal_assertion()
                .drop_bit_22_opaque()
                .drop_bit_23_opaque()
                .retain_rx_associated_auxiliary_24_if(
                    selected.includes(MacRxLane::Auxiliary24.set()),
                )
                .drop_bits_25_26_opaque()
                .drop_wdev_timer_0()
                .drop_wdev_timer_1()
                .drop_bits_29_31_opaque(),
        )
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
        // Fatal assertions are checked independently in unmasked RAW before
        // this STATUS sample can be acknowledged.
        MacInterruptObservation::from_semantic_events(
            work_events,
            Set::of_present([
                (auxiliary_event, MacInterruptSideEvent::Auxiliary),
                (unhandled_event, MacInterruptSideEvent::Unhandled),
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

/// One unmasked MAC RAW sample, acknowledged at most once. The handler keeps
/// a fatal sample's word, then acknowledges the sample: the vendor's
/// interrupt acknowledges its whole sample, the fatal bit with it, and the
/// word kept loses nothing observed.
///
/// SOURCE: BLOB_LIBPP_WIFI_IRQ_FACTS_20261026 (the full-snapshot clear).
/// Not established: whether an acknowledged fatal cause rises again at
/// once. If it does, the handler is entered without end until the bank's
/// enable is masked; no run of ours has made the cause.
#[must_use = "inspect RAW for a fatal assertion before acknowledging the sample"]
pub struct MacInterruptRawSnapshot(wifi_mac::MacInterruptRawSnapshot);

impl MacInterruptRawSnapshot {
    /// Complete unmasked diagnostic value; grants no write authority.
    pub const fn bits(&self) -> u32 {
        self.0.bits()
    }

    /// The complete diagnostic word if the named fatal assertion was sampled.
    pub fn fatal_assertion_raw(&self) -> Option<u32> {
        self.0.fatal_assertion().then_some(self.0.bits())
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

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Disable vendor hardware beacon filtering before a connected STA epoch.
    ///
    /// SOURCE: complete `libpp[hal_mac.o]::hal_disable_sta_beacon_filter`
    /// clears CONTROL bits 2:0, then the matching interrupt-enable bit 15.
    /// Every image the enable word's owner publishes holds bit 15 clear
    /// ([`publish_mac_interrupt_mask`]), and it stays masked between epochs,
    /// so the source is masked before and after this edge.
    pub fn prepare_connected_sta_without_power_save(
        &mut self,
    ) -> ConnectedStaWithoutPowerSavePrepared {
        self.mac
            .wifi_mac_sta_beacon_filter
            .modify_sta_beacon_filter_control(|w| {
                w.clear_beacon_filter_enable()
                    .clear_broadcast_wakeup_enable()
                    .clear_unicast_wakeup_enable();
            });
        ConnectedStaWithoutPowerSavePrepared { _private: () }
    }
}

/// Publish the whole MAC interrupt enable image of `event_mask` in one
/// read-modify-write that sets every field: the vendor's whole-word store.
///
/// SOURCE: `BLOB_LIBPP_HAL_ENABLE_MAC` (`mask_mac_interrupts`, the zero
/// image) and `BLOB_LIBPP_HAL_INIT_TAIL`, `POLICY_STATION_TX_COLLISION_MASK`
/// (`enable_station_mac_interrupts`, the station image `0x19a8_48e0`: the
/// cold receive image with TX queue collision bit 8 disabled, and causes 12 and
/// 13, which the vendor's head enables no more:
/// `BLOB_LIBPP_HAL_INIT_MASK_20261224`). The separate
/// INT1 BSS-color source is outside this primary mask.
/// [`MacInterruptMask`] holds only those two images.
fn publish_mac_interrupt_mask<P: Placement>(
    interrupt: &mut InterruptEnable<P>,
    event_mask: MacInterruptMask,
) {
    let station = event_mask != MacInterruptMask::NONE;
    let (auxiliary_5, success, auxiliary_24) = if station {
        (
            oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled,
            oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled,
            oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Enabled,
        )
    } else {
        (
            oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Disabled,
            oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Disabled,
            oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Disabled,
        )
    };
    interrupt.modify_enable(|w| {
        w.set_bits_0_4_opaque(U32::constant::<0>())
            .set_rx_associated_auxiliary_5(auxiliary_5)
            .assign_bit_6_opaque(station)
            .assign_tx_complete(station)
            .clear_tx_queue_collision()
            .set_bits_9_10_opaque(U32::constant::<0>())
            .assign_watchdog(station)
            .clear_bit_12_opaque()
            .clear_bit_13_opaque()
            .set_rx_success(success)
            .clear_sta_beacon_filter()
            .set_bits_16_18_opaque(U32::constant::<0>())
            .assign_tx_timeout(station)
            .clear_bit_20_opaque()
            .assign_fatal_assertion(station)
            .clear_bit_22_opaque()
            .assign_bit_23_opaque(station)
            .set_rx_associated_auxiliary_24(auxiliary_24)
            .set_bits_25_26_opaque(U32::constant::<0>())
            .assign_wdev_timer_0(station)
            .assign_wdev_timer_1(station)
            .set_bits_29_31_opaque(U32::constant::<0>());
    });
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
/// The receive port holds it, beside [`MacInterruptEnableRegisters`]; no
/// other owner of these words exists.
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

/// The MAC interrupt bank's enable word, which the receive port holds: it
/// publishes the bank's mask at its start and masks it at its stop. The
/// events part ([`MacInterruptEventRegisters`]) has its other words.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEnableRegisters<M: MacPlacement = Chip> {
    pub(crate) enable: InterruptEnable<M::Mac>,
}

impl<M: MacPlacement> MacInterruptEnableRegisters<M> {
    /// Take the enable word. This performs no MMIO.
    pub(crate) const fn new(enable: InterruptEnable<M::Mac>) -> Self {
        Self { enable }
    }

    /// Mask every MAC interrupt source without acknowledging one.
    ///
    /// Publishes the all-zero ENABLE image, then orders the write, without
    /// acknowledging pending events. The tested RX_SUCCESS/combined-auxiliary
    /// STATUS observation was hidden under the code-requested mask in
    /// run `hw18-20261027-rx-radio-01-s31b` (ENABLE was not read back);
    /// [`Self::unmask_rx_delivery_interrupts`] restores only the RX group.
    /// RAW retention and other causes are not qualified by the RX observation.
    ///
    /// SOURCE: `HW18_RX_MASK_STATUS_20261027` in the register model.
    pub fn mask_all_mac_interrupts(&mut self) {
        publish_mac_interrupt_mask(&mut self.enable, MacInterruptMask::NONE);
        self.enable.order(Fence::All);
    }

    /// Publish one reviewed MAC interrupt mask, then order the write.
    pub fn publish_mac_interrupt_mask(&mut self, event_mask: MacInterruptMask) {
        publish_mac_interrupt_mask(&mut self.enable, event_mask);
        self.enable.order(Fence::All);
    }

    /// Change only the selected RX delivery lanes, preserving every other lane.
    /// This is a mask operation and acknowledges nothing.
    pub fn set_mac_rx_interrupt_enable(&mut self, enabled: MacRxInterrupts) {
        self.enable.modify_enable(|w| {
            w.set_rx_associated_auxiliary_5(if enabled.contains(MacRxLane::Auxiliary5) {
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled
            } else {
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Disabled
            })
            .set_rx_success(if enabled.contains(MacRxLane::Success) {
                oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled
            } else {
                oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Disabled
            })
            .set_rx_associated_auxiliary_24(
                if enabled.contains(MacRxLane::Auxiliary24) {
                    oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Enabled
                } else {
                    oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Disabled
                },
            );
        });
        self.enable.order(Fence::All);
    }

    /// Suppress the observed RX delivery group without changing any other
    /// member of the reviewed runtime mask.
    ///
    /// This is a source-moderation operation, not an acknowledgement. The
    /// group contains RX_SUCCESS and the two auxiliary sources observed on
    /// every saturated RX edge; TX and unrelated sources remain
    /// independently live.
    pub fn mask_rx_delivery_interrupts(&mut self) {
        self.enable.modify_enable(|w| {
            w.set_rx_associated_auxiliary_5(
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Disabled,
            )
            .set_rx_success(oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Disabled)
            .set_rx_associated_auxiliary_24(
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Disabled,
            );
        });
        self.enable.order(Fence::All);
    }

    /// Restore the RX delivery group while preserving the current mask.
    ///
    /// Pending RX_SUCCESS and at least one auxiliary cause reappeared in STATUS
    /// after this write in the short producer-stopped observation. That run
    /// did not observe RAW, CPU delivery, or IRQ-to-DMA ordering.
    ///
    /// SOURCE: `HW18_RX_MASK_STATUS_20261027` in the register model.
    pub fn unmask_rx_delivery_interrupts(&mut self) {
        self.enable.modify_enable(|w| {
            w.set_rx_associated_auxiliary_5(
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary5::Enabled,
            )
            .set_rx_success(oer_ip_espressif_wifi_mac_block::registers::enable::RxSuccess::Enabled)
            .set_rx_associated_auxiliary_24(
                oer_ip_espressif_wifi_mac_block::registers::enable::RxAssociatedAuxiliary24::Enabled,
            );
        });
        self.enable.order(Fence::All);
    }
}

/// The MAC interrupt bank's events: its raw, status and clear words, which
/// the MAC handler holds for the image's life. The enable part
/// ([`MacInterruptEnableRegisters`]) has its enable word.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEventRegisters<M: MacPlacement = Chip> {
    pub(crate) events: InterruptEvents<M::Mac>,
}

impl<M: MacPlacement> MacInterruptEventRegisters<M> {
    /// Take the event words. This performs no MMIO.
    pub(crate) const fn new(events: InterruptEvents<M::Mac>) -> Self {
        Self { events }
    }

    /// Sample RAW independently of the delivery mask. The handler checks the
    /// named fatal cause in it.
    /// SOURCE: BLOB_LIBPP_WIFI_IRQ_FACTS_20261026, BLOB_LIBPP_ISR_REGISTER_DUMP.
    pub fn mac_interrupt_raw(&self) -> MacInterruptRawSnapshot {
        MacInterruptRawSnapshot(self.events.sample_mac_interrupt_raw())
    }

    /// Acknowledge only this RAW sample, then order the write. A distinct
    /// cause arriving after the sample is not selected by the clear word.
    pub fn acknowledge_mac_interrupt_raw(&mut self, snapshot: MacInterruptRawSnapshot) {
        self.events.acknowledge_mac_interrupt_raw(snapshot.0);
        self.events.order(Fence::All);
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
    pub fn acknowledge_mac_interrupts(&mut self, snapshot: MacInterruptSnapshot) {
        self.events.acknowledge_mac_interrupt(snapshot.0);
        self.events.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
