//! The chip's clock tree as the HAL composes it: the crystal's rate and the
//! CPU's rates. The clock words
//! themselves are the ip crates' devices.

use oer_portable_bus_byte_registers::FieldValue;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{Request, routed_field};

use oer_portable_values_counter::Hertz;

use super::CpuProfile;

/// The chip's supported crystal: the clock owner's divider
/// calculation and the PHY's RFPLL read it.
/// SOURCE: ESP-IDF 4d80c1b2 `soc/esp32s31/include/soc/clk_tree_defs.h:125-127`.
pub const XTAL: Hertz = Hertz::constant::<40_000_000>();

/// The rates the CPU runs at on this chip, while the bootstrap runs and
/// after it:
///
/// - the crystal undivided: the ROM's rate after a power-on reset, on which
///   the bootstrap starts before the clock owner switches the CPU to its
///   profile;
/// - every [`CpuProfile`]'s rate: what the clock owner sets.
///
/// The CPU's two other roots (`SOC_CLK_SEL`) are not among them: the clock
/// owner admits neither for the CPU. RC_FAST's rate is not measured and the
/// PLL_F240M is not brought up by it, so no rate of theirs is known. A new profile or root
/// moves [`SLOWEST_CPU`] and [`FASTEST_CPU`] or fails the build.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/bootloader_support/src/bootloader_clock_init.c:23-25` ("the
/// ROM bootloader is running at 40 MHz" on a power-on reset) and
/// [`XTAL`].
pub const CPU_RATES: [Hertz; 1 + CpuProfile::ALL.len()] = const {
    let mut rates = [XTAL; 1 + CpuProfile::ALL.len()];
    let mut index = 0;
    while index < CpuProfile::ALL.len() {
        rates[index + 1] = CpuProfile::ALL[index].clock().rates.cpu;
        index += 1;
    }
    rates
};

/// The slowest of [`CPU_RATES`].
pub const SLOWEST_CPU: Hertz = const {
    let mut slowest = CPU_RATES[0];
    let mut index = 1;
    while index < CPU_RATES.len() {
        if CPU_RATES[index].get() < slowest.get() {
            slowest = CPU_RATES[index];
        }
        index += 1;
    }
    slowest
};

/// The fastest of [`CPU_RATES`].
pub const FASTEST_CPU: Hertz = const {
    let mut fastest = CPU_RATES[0];
    let mut index = 1;
    while index < CPU_RATES.len() {
        if CPU_RATES[index].get() > fastest.get() {
            fastest = CPU_RATES[index];
        }
        index += 1;
    }
    fastest
};

/// A field of the memory PLL's analog block with its value, a constant of this module.
macro_rules! memory_pll_field {
    ($register:ident :: $field:ident = $value:literal) => {
        const {
            match routed_field(oer_soc_espressif_esp32s31_pac::analog_i2c::mpll::$register::$field)
            {
                Some(field) => match field.place($value) {
                    Some(value) => value,
                    None => panic!("the value fits the field"),
                },
                None => panic!("a host serves the memory PLL's block"),
            }
        }
    };
}

/// The memory PLL's `I2C_MPLL_IR_CAL_EXT_CAP`, 3; the chip's own is 1
/// (HW_S31_MPLL_START_20261224). It is taken only by a PLL with power. Its name
/// says a capacitor's code for the calibration, and the vendor no more.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:535-553`
/// (`clk_ll_mpll_set_config`), which the values below come from too.
pub const MEMORY_PLL_IR_CAL_EXT_CAP: FieldValue<Request> =
    memory_pll_field!(ir_cal_ext_cap::IR_CAL_EXT_CAP = 3);

/// The memory PLL's `I2C_MPLL_IR_CAL_ENX_CAP` set, while its divider and its
/// reference change.
pub const MEMORY_PLL_IR_CAL_ENX_CAP_SET: FieldValue<Request> =
    memory_pll_field!(ir_cal_ext_cap::IR_CAL_ENX_CAP = 1);

/// The memory PLL's `I2C_MPLL_IR_CAL_ENX_CAP` clear, as its reset leaves it.
pub const MEMORY_PLL_IR_CAL_ENX_CAP_CLEAR: FieldValue<Request> =
    memory_pll_field!(ir_cal_ext_cap::IR_CAL_ENX_CAP = 0);

/// The memory PLL's reference `I2C_MPLL_DHREF`, 3; the chip's own is 1
/// (HW_S31_MPLL_START_20261224).
pub const MEMORY_PLL_DHREF: FieldValue<Request> = memory_pll_field!(dhref::DHREF = 3);

#[cfg(test)]
mod rate_tests {
    #[test]
    fn the_cpu_s_rates_are_the_crystal_and_every_profile_and_their_ends_follow() {
        let rates: std::vec::Vec<u32> = super::CPU_RATES.iter().map(|rate| rate.get()).collect();
        assert_eq!(rates, [40_000_000, 160_000_000, 320_000_000]);
        assert_eq!(super::SLOWEST_CPU.get(), 40_000_000);
        assert_eq!(super::FASTEST_CPU.get(), 320_000_000);
    }
}
