//! The regions the tests place over a journal of register accesses: one
//! module a block, named as its PAC instance, whose `REGION` is made from
//! that one name: the instance's name, base address and bytes. A model or
//! a test knows a block by its region, never by its name, which is for a
//! difference's message alone.

use oer_portable_machine_model::Region;
use oer_portable_values_address_space::{Address, Image};
use oer_soc_espressif_esp32s31_pac::instances;

/// A position of the image's address space: an instance's base.
type Base = Address<Image>;

/// For each PAC instance named, a module of its name whose `REGION` is
/// that instance's, made from the one name so that it cannot cite two.
macro_rules! regions {
    ($($instance:ident),* $(,)?) => {
        $(
            #[doc = concat!("The `", stringify!($instance), "` instance.")]
            pub mod $instance {
                use super::{Base, Region, instances};

                /// The instance's region: its name, base address and bytes.
                pub const REGION: Region = match Base::of_usize(instances::$instance::BASE) {
                    Some(base) => match Region::new(
                        stringify!($instance),
                        base,
                        instances::$instance::SIZE,
                    ) {
                        Some(region) => region,
                        None => panic!("an instance ends inside the 32-bit space"),
                    },
                    None => panic!("an instance's base fits 32 bits"),
                };
            }
        )*
    };
}

regions! {
    bt_bb,
    bus_monitor,
    cache,
    clic,
    cnnt_sys,
    coex,
    ecc,
    efuse,
    fe,
    hp_apm,
    hp_alive_sys,
    hp_mem_apm,
    hp_sys,
    hp_sys_clkrst,
    i2c_ana_mst,
    i2c_ana_mst_mem,
    iomux_mspi_pin,
    lp_ana_peri,
    lp_aon_clkrst,
    lp_apm,
    lp_periclkrst,
    lp_sys,
    lp_tsens,
    lp_wdt,
    memspi2,
    memspi3,
    modem_datadump,
    modem_lpcon,
    modem_pwr,
    modem_syscon,
    pmu,
    pvt,
    spi0,
    spi1,
    systimer,
    timg0,
    timg1,
    trng,
    usb_device,
    wifi_bb,
    wifi_bb_brx,
    wifi_mac,
}
