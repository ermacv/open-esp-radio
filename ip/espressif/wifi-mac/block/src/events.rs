//! What the first interrupt bank's events say: its causes by their names, one sample of them, and
//! the three words by which its handler reads and clears it.
//!
//! The bank's enable is the MAC's own word (`Mac::open_interrupts`); its events (the raw, status and
//! clear words) are the MAC's and its handler's, which samples and acknowledges them for the image's
//! life. The status word is acknowledged only through the generated sample and acknowledgement.

use oer_portable_machine_mmio::{Fence, InterruptSource, Placement, SourceNumber};
use oer_portable_values_bounded::{Set, members};

use crate::registers::{self as wifi_mac, InterruptEvents};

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
    work_events: MacInterruptEvents,
    side_events: Set<MacInterruptSideEvent>,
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

/// The MAC interrupt bank's events: its raw, status and clear words, which
/// the MAC handler holds for the image's life. The enable word is the MAC's.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct MacInterruptEventRegisters<P: Placement> {
    events: InterruptEvents<P>,
}

/// The interrupt source that its part's bank serves.
impl<P: Placement> InterruptSource for MacInterruptEventRegisters<P>
where
    InterruptEvents<P>: InterruptSource,
{
    const SOURCE: SourceNumber = <InterruptEvents<P> as InterruptSource>::SOURCE;
}

impl<P: Placement> MacInterruptEventRegisters<P> {
    /// Take the event words. This performs no MMIO.
    pub const fn new(events: InterruptEvents<P>) -> Self {
        Self { events }
    }

    /// The whole RAW word, beside a sample of STATUS that holds the fatal assertion: what else
    /// stood then.
    /// SOURCE(esp32s31): BLOB_LIBPP_WIFI_IRQ_FACTS_20261026, BLOB_LIBPP_ISR_REGISTER_DUMP.
    pub fn mac_interrupt_raw_word(&self) -> u32 {
        self.events.sample_mac_interrupt_raw().bits()
    }

    /// Sample the complete MAC interrupt status image.
    ///
    /// SOURCE(esp32s31): complete `libpp.a::hal_mac_interrupt_get_event` proves the
    /// status address and complete `libpp[wdev.o]::wDev_ProcessFiq` consumes exactly this
    /// status image. The runtime mask is configured before IRQ activation and
    /// is not sampled by the vendor FIQ transaction.
    pub fn mac_interrupt_status(&self) -> MacInterruptSnapshot {
        MacInterruptSnapshot(self.events.sample_mac_interrupt())
    }

    /// Acknowledge the complete sampled event image, then order the ISR edge.
    ///
    /// SOURCE(esp32s31): complete `libpp.a::hal_mac_interrupt_clr_event` is one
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

#[cfg(any(test, feature = "test-support"))]
impl<'a, H: oer_portable_machine_mmio::hook::Hook>
    MacInterruptEventRegisters<oer_portable_machine_mmio::hook::Hooked<'a, H>>
{
    /// The event words over `memory` of a test's hook.
    ///
    /// # Errors
    ///
    /// A memory shorter than the block.
    pub fn hooked(
        hook: &'a H,
        memory: H::Memory,
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        let events = oer_portable_machine_mmio::Block::hooked(hook, memory)?;
        Ok(Self::new(InterruptEvents::new(events)))
    }
}

/// What a look behind a clear found of the causes that were cleared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Behind {
    /// Each is down. Another cause may be up.
    Down,
    /// One is up again.
    UpAgain,
}

/// The MAC bank's event words as its handler reads them: samples of STATUS, each acknowledged
/// alone, and RAW beside a fatal assertion. [`MacInterruptEventRegisters`] is the bank; a test or a
/// probe may stand before it.
pub trait MacEvents {
    /// A sample of STATUS.
    type Status;
    /// What an acknowledgement cleared.
    type Cleared: Copy;
    /// Sample STATUS.
    fn status(&self) -> Self::Status;
    /// What a sample holds.
    fn seen(status: &Self::Status) -> MacInterruptSeenSet;
    /// Acknowledge a sample.
    fn acknowledge(&mut self, status: Self::Status) -> Self::Cleared;
    /// What a sample behind the clear of `cleared` says of its causes.
    fn behind(status: &Self::Status, cleared: Self::Cleared) -> Behind;
    /// The whole RAW word: what stands beside a fatal assertion.
    fn raw_word(&self) -> u32;
}

impl<P: Placement> MacEvents for MacInterruptEventRegisters<P> {
    type Status = MacInterruptSnapshot;
    type Cleared = ClearedMacInterrupts;

    fn status(&self) -> MacInterruptSnapshot {
        self.mac_interrupt_status()
    }

    fn seen(status: &MacInterruptSnapshot) -> MacInterruptSeenSet {
        status.observation().seen()
    }

    fn acknowledge(&mut self, status: MacInterruptSnapshot) -> ClearedMacInterrupts {
        self.acknowledge_mac_interrupts(status)
    }

    fn behind(status: &MacInterruptSnapshot, cleared: ClearedMacInterrupts) -> Behind {
        if status.holds_again(cleared) {
            Behind::UpAgain
        } else {
            Behind::Down
        }
    }

    fn raw_word(&self) -> u32 {
        self.mac_interrupt_raw_word()
    }
}

#[cfg(test)]
mod tests;
