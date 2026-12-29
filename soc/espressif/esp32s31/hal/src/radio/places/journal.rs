//! The places of the radio's blocks over a journal of register accesses: each over the memory of its
//! instance, as on the chip over the device's words.

use oer_ip_espressif_coex_block::grant_protect::clocks as coex;
use oer_ip_espressif_wifi_bb_block::clocked::clocks as baseband;
use oer_ip_espressif_wifi_mac_block::clocks;
use oer_portable_machine_mmio::{ClockedBy, Instance, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog};
use oer_soc_espressif_esp32s31_pac::instances;

use super::{Places, RadioPlaces, sealed};
use crate::radio::{
    domain::{WifiPowered, WithCalibration, WithCoexistence},
    ieee80211::registers::WifiBus,
};

/// The placement of the blocks of the instance `I` over a journal whose test marks it with `M`.
pub type InJournal<'a, A, M, I> = Hooked<'a, JournalLog<A, M>, I>;

/// The place of every block over one journal.
pub struct JournalPlaces<'a, A: Answers, M>(core::marker::PhantomData<&'a JournalLog<A, M>>);

impl<A: Answers, M: Copy> sealed::Sealed for JournalPlaces<'_, A, M> {}

impl<'a, A: Answers, M: Copy> Places for JournalPlaces<'a, A, M> {
    type At<I: Instance> = InJournal<'a, A, M, I>;
}

impl<'a, A: Answers, M: Copy> RadioPlaces for JournalPlaces<'a, A, M> {
    type WifiBb = InJournal<'a, A, M, instances::WifiBb>;
    type WifiMac = InJournal<'a, A, M, instances::WifiMac>;
    type Coex = InJournal<'a, A, M, instances::Coex>;
    type Coexistence = crate::radio::modem::ownership::GrantTimerBlock<Self::Coex>;
}

// The clocks run as the chip's do: what shows it is the same value.
impl<A: Answers, M: Copy> ClockedBy<baseband::Bus, WithCalibration>
    for InJournal<'_, A, M, instances::WifiBb>
{
}
impl<'a, A: Answers, M: Copy>
    ClockedBy<baseband::Bus, WifiBus<'_, InJournal<'a, A, M, instances::WifiMac>>>
    for InJournal<'a, A, M, instances::WifiBb>
{
}
impl<A: Answers, M: Copy> ClockedBy<coex::Function, WithCoexistence>
    for InJournal<'_, A, M, instances::Coex>
{
}
impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Mac, WifiPowered<'_, JournalPlaces<'a, A, M>>>
    for InJournal<'a, A, M, instances::WifiMac>
{
}
impl<'a, A: Answers, M: Copy> ClockedBy<clocks::Bus, WifiPowered<'_, JournalPlaces<'a, A, M>>>
    for InJournal<'a, A, M, instances::WifiMac>
{
}
