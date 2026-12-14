//! The regions the tests place over a journal of register accesses: one
//! module a block, named as its PAC instance, whose `REGION` is made from
//! that one name: the instance's name, base address and bytes. A model or
//! a test knows a block by its region, never by its name, which is for a
//! difference's message alone.

use oer_chips_esp32s31_pac::instances;
use oer_tools_test_journal::Region;

/// For each PAC instance named, a module of its name whose `REGION` is
/// that instance's, made from the one name so that it cannot cite two.
macro_rules! regions {
    ($($instance:ident),* $(,)?) => {
        $(
            #[doc = concat!("The `", stringify!($instance), "` instance.")]
            pub mod $instance {
                use super::{Region, instances};

                /// The instance's region: its name, base address and bytes.
                pub const REGION: Region = Region::new(
                    stringify!($instance),
                    instances::$instance::BASE,
                    instances::$instance::SIZE,
                );
            }
        )*
    };
}

regions! {
    bt_bb,
    cache,
    coex,
    efuse,
    fe,
    hp_apm,
    hp_alive_sys,
    hp_mem_apm,
    hp_sys_clkrst,
    i2c_ana_mst,
    i2c_ana_mst_mem,
    lp_aon_clkrst,
    lp_apm,
    lp_periclkrst,
    lp_tsens,
    modem_datadump,
    modem_lpcon,
    modem_pwr,
    modem_syscon,
    pmu,
    trng,
    wifi_bb,
    wifi_bb_brx,
    wifi_mac,
}
