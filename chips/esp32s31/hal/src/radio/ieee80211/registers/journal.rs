//! The Wi-Fi MAC's register owner over a journal of register accesses:
//! every part over its instance's memory, as the parts stand over the
//! device's words. The memories are the radio's ([`RadioMemories`]).

use oer_portable_mmio::{HostTooSmall, hook::Hooked};
use oer_tools_test_journal::{Answers, JournalLog};

use super::{MacBlocks, MacLocalTime, MacPlacement, WifiRadioRegisters, sealed};
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

impl<A: Answers, M: Copy> sealed::Sealed for JournalPlacement<'_, A, M> {}

impl<'a, A: Answers, M: Copy> MacPlacement for JournalPlacement<'a, A, M> {
    type Mac = Hooked<'a, JournalLog<A, M>>;
    type Power = Hooked<'a, JournalLog<A, M>>;
    type Baseband = Hooked<'a, JournalLog<A, M>>;
    type BasebandRx = Hooked<'a, JournalLog<A, M>>;
}

/// Lend `run` the Wi-Fi MAC's registers over `memories` of `log`.
pub fn with_mac<'l, A: Answers, M: Copy, R>(
    log: &'l JournalLog<A, M>,
    memories: RadioMemories,
    run: impl FnOnce(&mut WifiRadioRegisters<JournalPlacement<'l, A, M>>) -> R,
) -> Result<R, HostTooSmall> {
    let mut registers = WifiRadioRegisters {
        mac: MacBlocks::hooked(log, memories)?,
        interface: oer_chips_esp32s31_pac::wifi_mac::WifiMacInterfaceAddress::new(
            oer_portable_mmio::Block::hooked(log, memories.wifi_mac)?,
        ),
        local_time: MacLocalTime::hooked(log, memories.modem_pwr)?,
    };
    Ok(run(&mut registers))
}
