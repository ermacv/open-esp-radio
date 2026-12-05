//! The regions the tests place over a journal of register accesses: one
//! constant a block, each made once from its PAC instance's base address
//! and bytes. A model or a test knows a block by its region, never by its
//! name, which is for a difference's message alone.

use oer_chips_esp32s31_pac::instances;
use oer_tools_test_journal::Region;

/// The `bt_bb` instance.
pub const BT_BB: Region = Region::new("bt_bb", instances::bt_bb::BASE, instances::bt_bb::SIZE);
/// The `fe` instance.
pub const FE: Region = Region::new("fe", instances::fe::BASE, instances::fe::SIZE);
/// The `hp_sys_clkrst` instance.
pub const HP_SYS_CLKRST: Region = Region::new(
    "hp_sys_clkrst",
    instances::hp_sys_clkrst::BASE,
    instances::hp_sys_clkrst::SIZE,
);
/// The `i2c_ana_mst` instance.
pub const I2C_ANA_MST: Region = Region::new(
    "i2c_ana_mst",
    instances::i2c_ana_mst::BASE,
    instances::i2c_ana_mst::SIZE,
);
/// The `i2c_ana_mst_mem` instance.
pub const I2C_ANA_MST_MEM: Region = Region::new(
    "i2c_ana_mst_mem",
    instances::i2c_ana_mst_mem::BASE,
    instances::i2c_ana_mst_mem::SIZE,
);
/// The `lp_aon_clkrst` instance.
pub const LP_AON_CLKRST: Region = Region::new(
    "lp_aon_clkrst",
    instances::lp_aon_clkrst::BASE,
    instances::lp_aon_clkrst::SIZE,
);
/// The `lp_periclkrst` instance.
pub const LP_PERICLKRST: Region = Region::new(
    "lp_periclkrst",
    instances::lp_periclkrst::BASE,
    instances::lp_periclkrst::SIZE,
);
/// The `lp_tsens` instance.
pub const LP_TSENS: Region = Region::new(
    "lp_tsens",
    instances::lp_tsens::BASE,
    instances::lp_tsens::SIZE,
);
/// The `modem_datadump` instance.
pub const MODEM_DATADUMP: Region = Region::new(
    "modem_datadump",
    instances::modem_datadump::BASE,
    instances::modem_datadump::SIZE,
);
/// The `modem_lpcon` instance.
pub const MODEM_LPCON: Region = Region::new(
    "modem_lpcon",
    instances::modem_lpcon::BASE,
    instances::modem_lpcon::SIZE,
);
/// The `modem_pwr` instance.
pub const MODEM_PWR: Region = Region::new(
    "modem_pwr",
    instances::modem_pwr::BASE,
    instances::modem_pwr::SIZE,
);
/// The `modem_syscon` instance.
pub const MODEM_SYSCON: Region = Region::new(
    "modem_syscon",
    instances::modem_syscon::BASE,
    instances::modem_syscon::SIZE,
);
/// The `pmu` instance.
pub const PMU: Region = Region::new("pmu", instances::pmu::BASE, instances::pmu::SIZE);
/// The `wifi_bb` instance.
pub const WIFI_BB: Region = Region::new(
    "wifi_bb",
    instances::wifi_bb::BASE,
    instances::wifi_bb::SIZE,
);
/// The `wifi_bb_brx` instance.
pub const WIFI_BB_BRX: Region = Region::new(
    "wifi_bb_brx",
    instances::wifi_bb_brx::BASE,
    instances::wifi_bb_brx::SIZE,
);
/// The `wifi_mac` instance.
pub const WIFI_MAC: Region = Region::new(
    "wifi_mac",
    instances::wifi_mac::BASE,
    instances::wifi_mac::SIZE,
);
