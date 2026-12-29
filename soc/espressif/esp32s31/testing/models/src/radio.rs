//! The blocks of the radio over a journal, for whoever knows their registers and no HAL: their
//! memories, for a run that reaches them by address; the clock of the modem's register bus; and the
//! words of the MAC and of its power bank by name.

use oer_portable_machine_model::{Answers, JournalLog, Probe, Region, offset};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::instances;

use crate::regions;

/// Make in `log` the memory of each block that the radio's parts stand over, the PHY's and the MAC's, every word
/// `fill`: for a run that reaches them by address, as executed code does. Parts that are placed make their own.
pub fn stand<A: Answers, M: Copy>(log: &JournalLog<A, M>, fill: u32) {
    log.fill(fill);
    macro_rules! regions {
        ($($instance:ident),* $(,)?) => { [$(Region::of::<instances::$instance>()),*] };
    }
    for region in regions![
        BtBb,
        Coex,
        Fe,
        HpSysClkrst,
        I2cAnaMst,
        I2cAnaMstMem,
        LpAonClkrst,
        LpPericlkrst,
        LpTsens,
        ModemDatadump,
        ModemLpcon,
        ModemPwr,
        ModemSyscon,
        Pmu,
        WifiBb,
        WifiMac,
    ] {
        // One that a part made already stands.
        log.block(region, fill);
    }
}

/// The modem's register bus clock's gate, as [`modem_bus_clock`] reads it.
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;

/// The modem's register bus clock as `log`'s memory of `HP_SYS_CLKRST`
/// holds it now: what the PHY module's first hold opens and its last
/// release closes, last of all. `None` where the journal holds no such
/// memory.
pub fn modem_bus_clock<A: Answers, M: Copy>(log: &JournalLog<A, M>) -> Option<RegModemClkEn> {
    let (_, mut words) = log
        .memories()
        .into_iter()
        .find(|(region, _)| *region == regions::hp_sys_clkrst::REGION)?;
    let part =
        oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::host(&mut words).ok()?;
    Some(part.read_modem_ctrl0().reg_modem_clk_en())
}

/// The word of the modem's power bank by which a TSF is asked to take the load words.
pub const TSF_LOAD_REQUEST: Offset =
    offset!(oer_ip_espressif_modem_pwr_block::registers::tsf_load_control::OFFSET);

/// The MAC's words over what names one of them to the journal: a test of a layer that has no PAC names them so.
pub fn mac_words(
    at: &Probe,
) -> oer_ip_espressif_wifi_mac_block::registers::MacWords<
    oer_portable_machine_mmio::hook::Hooked<'_, Probe, instances::WifiMac>,
> {
    oer_ip_espressif_wifi_mac_block::registers::MacWords::new(
        oer_portable_machine_mmio::Block::hooked(at),
    )
}
