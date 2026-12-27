//! The Wi-Fi MAC's register owner over a journal of register accesses:
//! every part over its instance's memory, as the parts stand over the
//! device's words. The memories are the radio's ([`RadioMemories`]).

use oer_portable_machine_mmio::{HostTooSmall, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog};

use oer_ip_espressif_wifi_mac_block::{ClockedBy, clocks};

use super::{MacPlacement, RadioAccess, sealed};
use crate::radio::domain::WifiPowered;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

impl<A: Answers, M: Copy> sealed::Sealed for JournalPlacement<'_, A, M> {}

impl<'a, A: Answers, M: Copy> MacPlacement for JournalPlacement<'a, A, M> {
    type Radio = Self;
    type Mac = Hooked<'a, JournalLog<A, M>>;
    type Power = Hooked<'a, JournalLog<A, M>>;
    type Baseband = Hooked<'a, JournalLog<A, M>>;
    type BasebandRx = Hooked<'a, JournalLog<A, M>>;
}

impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Mac, WifiPowered<'_, JournalPlacement<'a, A, M>>>
    for Hooked<'a, JournalLog<A, M>>
{
}
impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Bus, WifiPowered<'_, JournalPlacement<'a, A, M>>>
    for Hooked<'a, JournalLog<A, M>>
{
}

/// The DMA memory of the image that a journal's run stands for.
pub const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// Lend `run` the Wi-Fi MAC's registers over `memories` of `log`.
pub fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut RadioAccess<JournalPlacement<'l, A, M>>) -> R,
) -> Result<R, HostTooSmall> {
    Ok(run(&mut RadioAccess::hooked(log, memories)?))
}

/// Give `run` the unit's MAC over `memories` of `log`: for a procedure that is
/// the unit's alone.
///
/// # Errors
///
/// A memory shorter than its block's window.
pub fn with_unit<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut oer_ip_espressif_wifi_mac_block::Open<Hooked<'l, JournalLog<A, M>>>) -> R,
) -> Result<R, HostTooSmall> {
    with_mac(log, memories, |registers| run(&mut registers.mac))
}

/// What a run of the MAC holds and its stop needs, all over one journal: the
/// radio's domain, the MAC's registers taken as clocked and the
/// receive walker's registers.
pub struct MacParts<'l, A: Answers, M: Copy> {
    /// The radio's domain, which resets the MAC's block.
    pub radio: crate::radio::domain::RadioDomain<JournalPlacement<'l, A, M>>,
    /// The MAC's registers.
    pub access: RadioAccess<JournalPlacement<'l, A, M>>,
    /// The walker's registers.
    pub walker: super::WifiRxDmaRegisters<JournalPlacement<'l, A, M>>,
    /// The first interrupt bank's words that the handler has.
    pub events: super::MacInterruptEventRegisters<JournalPlacement<'l, A, M>>,
}

/// Give `run` a run's [`MacParts`] over `memories` of `log`.
pub fn with_mac_parts<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(MacParts<'l, A, M>) -> R,
) -> Result<R, HostTooSmall> {
    let access = RadioAccess::hooked(log, memories)?;
    let walker = oer_ip_espressif_wifi_mac_block::receive::ReceiveWalker::new(
        oer_ip_espressif_wifi_mac_block::registers::RxDma::new(
            oer_portable_machine_mmio::Block::hooked(log, memories.wifi_mac)?,
        ),
        oer_ip_espressif_wifi_mac_block::receive::Limits::round(DMA_MEMORY),
    );
    let events = super::MacInterruptEventRegisters::<JournalPlacement<'l, A, M>>::new(
        oer_ip_espressif_wifi_mac_block::registers::InterruptEvents::new(
            oer_portable_machine_mmio::Block::hooked(log, memories.wifi_mac)?,
        ),
    );
    crate::radio::phy::registers::journal::with_domain(log, memories, |radio| {
        run(MacParts {
            radio,
            access,
            walker,
            events,
        })
    })
}

/// Wi-Fi off, its MAC's registers over `memories` of `log`.
pub fn wifi_off<'l, A: Answers, M: Copy>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
) -> Result<crate::radio::ieee80211::client::WifiOff<JournalPlacement<'l, A, M>>, HostTooSmall> {
    Ok(crate::radio::ieee80211::client::WifiOff::of_registers(
        RadioAccess::hooked(log, memories)?
            .bring(|mac| oer_ip_espressif_wifi_mac_block::Off::of(mac.into_modelled())),
    ))
}

/// The words of the MAC's block a comparison with the vendor's steps names,
/// each by its byte offset in the block: what a tool outside the HAL writes an
/// expectation with.
pub mod words {
    use oer_ip_espressif_wifi_mac_block::registers as wifi_mac;
    use oer_portable_machine_model::{Region, offset};
    use oer_portable_values_address_space::Offset;

    /// The block's region.
    pub const REGION: Region = oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::REGION;

    /// The bank's enable word.
    pub const INTERRUPT_ENABLE: Offset = offset!(wifi_mac::enable::OFFSET);
    /// The bank's status word.
    pub const INTERRUPT_STATUS: Offset = offset!(wifi_mac::status::OFFSET);
    /// The bank's raw word.
    pub const INTERRUPT_RAW: Offset = offset!(wifi_mac::raw::OFFSET);
    /// The second bank's enable word.
    pub const SECOND_INTERRUPT_ENABLE: Offset = offset!(wifi_mac::interrupt_1_enable::OFFSET);
    /// The second bank's clear word.
    pub const SECOND_INTERRUPT_CLEAR: Offset = offset!(wifi_mac::interrupt_1_clear::OFFSET);
    /// The bank's clear word.
    pub const INTERRUPT_CLEAR: Offset = offset!(wifi_mac::clear::OFFSET);
    /// The two priorities of reception.
    pub const RECEIVE_PRIORITIES: Offset = offset!(wifi_mac::rx_pti::OFFSET);
    /// The default priority and its enable.
    pub const DEFAULT_PRIORITY: Offset = offset!(wifi_mac::default_control::OFFSET);
    /// The word whose bit 0 clears the statistics.
    pub const STATISTICS_CLEAR: Offset = offset!(wifi_mac::aux_enable::OFFSET);
    /// What rose on the transmit queues but a completion, and its clear word.
    pub const TX_QUEUE_STATE: Offset = offset!(wifi_mac::queue_state::OFFSET);
    pub const TX_QUEUE_STATE_CLEAR: Offset = offset!(wifi_mac::queue_state_clear::OFFSET);
    /// The receive walker's control word, its enable among it.
    pub const RX_CONTROL: Offset = offset!(wifi_mac::rx_control::OFFSET);
    /// The word of the modem's power bank by which a TSF is asked to take the load words.
    pub const TSF_LOAD_REQUEST: Offset =
        offset!(oer_soc_espressif_esp32s31_pac::modem_pwr::tsf_load_control::OFFSET);
    /// The walker's BASE.
    pub const RX_BASE: Offset = offset!(wifi_mac::rx_descriptor_base::OFFSET);
    /// The cold handshake's request and answer.
    pub const COLD_HANDSHAKE: Offset = offset!(wifi_mac::cold_handshake_control::OFFSET);
    /// The station's interface word of the crypto block: its cipher.
    pub const STATION_CIPHER: Offset = offset!(wifi_mac::interface_control::OFFSET);
    /// The key table's first word; its entries lie one after another.
    pub const KEY_TABLE: Offset = offset!(wifi_mac::entry_peer_low::OFFSET);
    /// The key table's words.
    pub const KEY_TABLE_WORDS: usize =
        wifi_mac::entry_peer_low::COUNT * wifi_mac::entry_peer_low::STRIDE / 4;
}
