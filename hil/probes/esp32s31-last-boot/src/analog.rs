//! The registers of the 480 MHz PLL's analog block, read over the analog bus.
//!
//! The bus's master runs from the 160 MHz reference here, as in the bootstrap, so the registers are read
//! while the PLL is on alone.

use oer_hil_services_last_boot::ANALOG;
use oer_ip_espressif_i2c_ana_mst_block::{
    Master, read_byte, registers::clocks as master, space::Request,
};
use oer_portable_machine_mmio::StandsOn;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_hal::system::{boot::BOOT_BUDGET, radio_parts::RadioParts};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::{Placed as MasterPlaced, bbpll, routed};
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::{self as lpcon, ClockGate, LowPowerGates};
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{
    self as syscon, ClkI2cMstSel160m, ModemGates,
};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait};

/// The modem's register bus is open as the loader left it: no radio of this image ever closes it.
struct NeverClosed;

impl StandsOn<lpcon::clocks::Bus, NeverClosed> for lpcon::Placed {}
impl StandsOn<syscon::clocks::Bus, NeverClosed> for syscon::Placed {}

/// The master's clock is on: [`read`] switched it on around its reads.
struct Clocked;

impl StandsOn<master::Master, Clocked> for MasterPlaced {}

/// One transaction of the bus: microseconds.
const BUS: BootWait = const {
    match BootWait::new("baseband-bus", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// Each register at its place in [`ANALOG`], routed to its host.
const REGISTERS: [Request; ANALOG.len()] = const {
    let requests = [
        routed(bbpll::ir_cal_delay::ADDRESS),
        routed(bbpll::ir_cal_ext_cap::ADDRESS),
        routed(bbpll::oc_ref_div::ADDRESS),
        routed(bbpll::oc_div_7_0::ADDRESS),
        routed(bbpll::rstb_div_adc::ADDRESS),
        routed(bbpll::oc_dr1::ADDRESS),
        routed(bbpll::oc_dhref_sel::ADDRESS),
        routed(bbpll::or_cal_udf::ADDRESS),
        routed(bbpll::oc_vco_dbias::ADDRESS),
        routed(bbpll::ent_pll::ADDRESS),
    ];
    match requests {
        [
            Some(a),
            Some(b),
            Some(c),
            Some(d),
            Some(e),
            Some(f),
            Some(g),
            Some(h),
            Some(i),
            Some(j),
        ] => [a, b, c, d, e, f, g, h, i, j],
        _ => panic!("a host serves the PLL's block"),
    }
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
