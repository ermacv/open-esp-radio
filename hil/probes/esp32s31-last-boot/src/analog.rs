//! The registers of the 480 MHz PLL's analog block, read over the analog bus.
//!
//! The bus's master runs from the 160 MHz reference here, as in the bootstrap, so the registers are read
//! while the PLL is on alone.

use oer_hil_services_last_boot::ANALOG;
use oer_ip_espressif_i2c_ana_mst_block::{
    Master, read_byte, registers::clocks as master, space::Request,
};
use oer_portable_machine_mmio::{At, StandsOn};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_hal::system::{boot::BOOT_BUDGET, radio_parts::RadioParts};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::routed;
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::LowPowerGates;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::ModemGates;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::bbpll,
    dictionaries::ClockGate,
    instances, modem_lpcon,
    modem_syscon::{self, clk_conf::ClkI2cMstSel160m},
};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait};

/// The modem's register bus is open as the loader left it: no radio of this image ever closes it.
struct NeverClosed;

impl StandsOn<modem_lpcon::clocks::Bus, NeverClosed> for At<instances::ModemLpcon> {}
impl StandsOn<modem_syscon::clocks::Bus, NeverClosed> for At<instances::ModemSyscon> {}

/// The master's clock is on: [`read`] switched it on around its reads.
struct Clocked;

impl StandsOn<master::Master, Clocked> for At<instances::I2cAnaMst> {}

/// One transaction of the bus: microseconds.
const BUS: BootWait = const {
    match BootWait::new("baseband-bus", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The register at `$address`, routed to its host.
macro_rules! register {
    ($($name:ident),*) => {
        [$(match routed(bbpll::$name::ADDRESS) {
            Some(register) => register,
            None => panic!("a host serves the PLL's block"),
        }),*]
    };
}

/// Each register at its place in [`ANALOG`].
const REGISTERS: [Request; ANALOG.len()] = const {
    register!(
        ir_cal_delay,
        ir_cal_ext_cap,
        oc_ref_div,
        oc_div_7_0,
        rstb_div_adc,
        oc_dr1,
        oc_dhref_sel,
        or_cal_udf,
        oc_vco_dbias,
        ent_pll
    )
};

/// Read them all, the master's clock on around the reads; none if a transaction did not end.
pub fn read(radio: &mut RadioParts, timer: &Timer<'_>) -> Option<[u8; ANALOG.len()]> {
    let clocks = &mut radio.radio_clocks;
    let mut clock = |gate, source| {
        LowPowerGates::new(clocks.modem_lpcon_chip_clocks.opened(&NeverClosed))
            .set_analog_master(gate);
        ModemGates::new(clocks.modem_syscon_clocks.opened(&NeverClosed))
            .select_analog_master_source(source);
    };
    clock(ClockGate::Enabled, ClkI2cMstSel160m::I2cMst160m);
    let deadline = BootDeadline::start(timer, BOOT_BUDGET);
    let mut master = Master::new(radio.analog_bus.i2c_ana_mst.lent(&Clocked));
    let mut values = [0; ANALOG.len()];
    let mut all = Some(());
    for (value, register) in values.iter_mut().zip(REGISTERS) {
        match read_byte(master.renew(), register, deadline.bounded(BUS)) {
            Ok(read) => *value = read,
            Err(_) => all = None,
        }
    }
    clock(ClockGate::Disabled, ClkI2cMstSel160m::Default);
    all.map(|()| values)
}
