//! The blocks of the radio over a journal, for whoever knows their registers and no root: their
//! memories, for a run that reaches them by address; the clock of the modem's register bus; and the
//! words of the MAC and of its power bank by name.

use oer_portable_machine_model::{Answers, JournalLog, Probe, Region, offset};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::{instances, pmu::imm_hp_ck_power_0};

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
    // The trigger word of the immediate clock ties holds nothing: it reads zero whatever was written.
    // SOURCE: HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212.
    log.lend(instances::Pmu, |words| {
        words.set(offset!(imm_hp_ck_power_0::OFFSET), 0);
    });
}

/// The modem's register bus clock's gate, as [`modem_bus_clock`] reads it.
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
/// The modem's power state as its words name it: a clock's map, and the PMU's code.
pub use oer_soc_espressif_esp32s31_pac::{
    dictionaries::IcgStateMap, pmu::hp_active_icg_modem::HpActiveDigIcgModemCode,
};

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

/// The place of the MAC's words over `H`, for a test of a layer that has no PAC.
pub type AtTheMac<'l, H> = oer_portable_machine_mmio::hook::Hooked<'l, H, instances::WifiMac>;

/// The gate of the modem's register bus as the access that `at` stands for left it.
pub fn modem_bus_gate(at: &Probe) -> RegModemClkEn {
    let words = oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstRadio::<
        oer_portable_machine_mmio::hook::Hooked<'_, Probe, instances::HpSysClkrst>,
    >::new(oer_portable_machine_mmio::Block::hooked(at));
    words.read_modem_ctrl0().reg_modem_clk_en()
}

/// A line that holds a block in its reset, as [`mac_reset_line`] reads it.
pub use oer_soc_espressif_esp32s31_pac::dictionaries::Reset;

/// The line of the MAC's block as the access that `at` stands for left it.
pub fn mac_reset_line(at: &Probe) -> Reset {
    let words = oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconResets::<
        oer_portable_machine_mmio::hook::Hooked<'_, Probe, instances::ModemSyscon>,
    >::new(oer_portable_machine_mmio::Block::hooked(at));
    words.read_modem_rst_conf().rst_wifimac()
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

/// The clock of Wi-Fi's register bus (`CLK_WIFI_APB_EN`) opened in `log`'s memory, as Wi-Fi's level holds it
/// under a tuning: no entry of the record. The model tells whether a run reached a register behind it shut.
pub fn open_wifi_bus<A: Answers, M: Copy>(log: &JournalLog<A, M>) {
    use oer_soc_espressif_esp32s31_pac::modem_syscon::clk_conf1;
    log.lend(instances::ModemSyscon, |words| {
        let at = offset!(clk_conf1::OFFSET);
        words.set(at, words.word(at) | clk_conf1::CLK_WIFI_APB_EN_MASK);
    });
}
