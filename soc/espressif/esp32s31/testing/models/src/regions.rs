//! The regions of the chip's instances, as the journal of register accesses has them: one
//! module a block, named as its PAC instance, whose `REGION` is that instance's. A model or
//! a test knows a block by its region.

use oer_portable_machine_model::Region;
use oer_soc_espressif_esp32s31_pac::instances;

/// For each PAC instance named, a module of its name whose `REGION` is that instance's.
macro_rules! regions {
    ($($module:ident: $instance:ident),* $(,)?) => {
        $(
            #[doc = concat!("The `", stringify!($module), "` instance.")]
            pub mod $module {
                use super::Region;
                /// The instance, for a part that a test places over a journal: a name, which gives no access.
                pub use super::instances::$instance as Instance;

                /// The instance's region.
                pub const REGION: Region = Region::of::<Instance>();
            }
        )*
    };
}

regions! {
    bt_bb: BtBb,
    bus_monitor: BusMonitor,
    cache: Cache,
    clic: Clic,
    cnnt_sys: CnntSys,
    coex: Coex,
    ecc: Ecc,
    efuse: Efuse,
    fe: Fe,
    hp_apm: HpApm,
    hp_alive_sys: HpAliveSys,
    hp_mem_apm: HpMemApm,
    hp_sys: HpSys,
    hp_sys_clkrst: HpSysClkrst,
    i2c_ana_mst: I2cAnaMst,
    i2c_ana_mst_mem: I2cAnaMstMem,
    interrupt_core0: InterruptCore0,
    iomux_mspi_pin: IomuxMspiPin,
    lp_ana_peri: LpAnaPeri,
    lp_aon_clkrst: LpAonClkrst,
    lp_apm: LpApm,
    lp_periclkrst: LpPericlkrst,
    lp_sys: LpSys,
    lp_tsens: LpTsens,
    lp_wdt: LpWdt,
    memspi2: Memspi2,
    memspi3: Memspi3,
    modem_datadump: ModemDatadump,
    modem_lpcon: ModemLpcon,
    modem_pwr: ModemPwr,
    modem_syscon: ModemSyscon,
    pmu: Pmu,
    pvt: Pvt,
    spi0: Spi0,
    spi1: Spi1,
    systimer: Systimer,
    timg0: Timg0,
    timg1: Timg1,
    trng: Trng,
    usb_device: UsbDevice,
    wifi_bb: WifiBb,
    wifi_mac: WifiMac,
}
