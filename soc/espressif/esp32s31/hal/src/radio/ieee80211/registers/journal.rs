//! The Wi-Fi MAC as the radio's domain lends it, over a journal of register accesses: the unit's
//! MAC, the words of `MODEM_PWR` and of the baseband beside it, and the domain that resets it. The
//! memories are the radio's ([`RadioMemories`]). What is the unit's alone is over a hook in the unit.

use oer_portable_machine_mmio::{HostTooSmall, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog};

use oer_ip_espressif_wifi_bb_block::clocked as baseband;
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
}

impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Mac, WifiPowered<'_, JournalPlacement<'a, A, M>>>
    for Hooked<'a, JournalLog<A, M>>
{
}
impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Bus, WifiPowered<'_, JournalPlacement<'a, A, M>>>
    for Hooked<'a, JournalLog<A, M>>
{
}

impl<'a, A: Answers, M: Copy>
    baseband::ClockedBy<baseband::clocks::Bus, super::WifiBus<'_, Hooked<'a, JournalLog<A, M>>>>
    for Hooked<'a, JournalLog<A, M>>
{
}

/// The DMA memory of the image that a journal's run stands for.
pub const DMA_MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The word of the modem's power bank by which a TSF is asked to take the load words.
pub const TSF_LOAD_REQUEST: oer_portable_values_address_space::Offset = oer_portable_machine_model::offset!(
    oer_ip_espressif_modem_pwr_block::registers::tsf_load_control::OFFSET
);

/// Lend `run` the Wi-Fi MAC's registers over `memories` of `log`.
pub fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut RadioAccess<JournalPlacement<'l, A, M>>) -> R,
) -> Result<R, HostTooSmall> {
    Ok(run(&mut RadioAccess::hooked(log, memories)?))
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
    let limits = oer_ip_espressif_wifi_mac_block::receive::Limits::round(DMA_MEMORY);
    let walker = super::WifiRxDmaRegisters::<JournalPlacement<'l, A, M>>::hooked(
        log,
        memories.wifi_mac,
        limits,
    )?;
    let events = super::MacInterruptEventRegisters::<JournalPlacement<'l, A, M>>::hooked(
        log,
        memories.wifi_mac,
    )?;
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
