//! The places of the radio's blocks over a journal of register accesses: each over the memory of its
//! instance, as on the chip over the device's words.

use oer_portable_machine_mmio::{Instance, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog};
use oer_soc_espressif_esp32s31_pac::instances;

use super::RadioPlaces;
use crate::{
    peripherals::temperature_sensor::SensorPlaces,
    places::{Places, sealed},
};

/// The placement of the blocks of the instance `I` over a journal whose test marks it with `M`.
pub type InJournal<'a, A, M, I> = Hooked<'a, JournalLog<A, M>, I>;

/// The place of every block over one journal.
pub struct JournalPlaces<'a, A: Answers, M>(core::marker::PhantomData<&'a JournalLog<A, M>>);

impl<A: Answers, M: Copy> sealed::Sealed for JournalPlaces<'_, A, M> {}

impl<'a, A: Answers, M: Copy> Places for JournalPlaces<'a, A, M> {
    type At<I: Instance> = InJournal<'a, A, M, I>;
}

impl<'a, A: Answers, M: Copy> SensorPlaces for JournalPlaces<'a, A, M> {
    type Sensor = InJournal<'a, A, M, instances::LpTsens>;
}

impl<'a, A: Answers, M: Copy> RadioPlaces for JournalPlaces<'a, A, M> {
    type WifiBb = InJournal<'a, A, M, instances::WifiBb>;
    type WifiMac = InJournal<'a, A, M, instances::WifiMac>;
    type Coex = InJournal<'a, A, M, instances::Coex>;
    type ModemPwr = InJournal<'a, A, M, instances::ModemPwr>;
    type FrontEnd = InJournal<'a, A, M, instances::Fe>;
    type LowPower = InJournal<'a, A, M, instances::ModemLpcon>;
    type Coexistence = crate::radio::modem::ownership::GrantTimerBlock<Self::Coex>;
}
