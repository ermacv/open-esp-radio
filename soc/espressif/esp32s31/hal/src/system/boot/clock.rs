//! The chip's clock tree as the HAL composes it: the crystal's rate, the
//! CPU's rates and the runtime's reader of the CPU clock. The clock words
//! themselves are the ip crates' devices.

#[cfg(any(target_arch = "riscv32", test))]
use core::num::NonZeroU32;

use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
#[cfg(any(target_arch = "riscv32", test))]
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CpuRoot;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{Request, routed_field};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CpllDivider;
#[cfg(any(target_arch = "riscv32", test))]
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CpllDividers;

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
/// PLL_F240M is not brought up by it, so no rate of theirs is known
/// (`frequency` refuses both). A new profile or root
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

/// A stable CPU rate, derived from the owned clock registers, never ROM state:
/// the root behind the CPU's divider, whose code is one less.
#[cfg(any(target_arch = "riscv32", test))]
fn frequency(root: CpuRoot, cpu: u8, pll: CpllDividers) -> Option<Hertz> {
    let root = match root {
        CpuRoot::Xtal => XTAL,
        CpuRoot::Cpll => Hertz::new(
            XTAL.get()
                .checked_mul(u32::from(pll.feedback))?
                .checked_div(pll.reference.get())?,
        )?,
        // The bootstrap profiles use XTAL or the calibrated CPLL. No
        // guessed oscillator rate is admitted for a short settle.
        CpuRoot::RcFast | CpuRoot::PllF240m => return None,
    };
    root.divided(NonZeroU32::MIN.saturating_add(u32::from(cpu)))
}

/// The runtime's reader of the CPU clock: the root and the CPU's divider
/// (`HP_SYS_CLKRST`) and the CPU PLL's pair (`LP_AON_CLKRST`), read through
/// the two devices' read atoms. It is the HAL's implementation of the
/// family's `adoption::CpuClock`.
///
/// Read-only adoption authority: it gives no clock-programming operation.
/// After the sample, the port's finish takes the clock tree's keeper out of
/// it, to rest in the runtime's hardware; the CPLL divider's partition ends
/// there.
pub struct RuntimeCpuClock {
    clocks: BootClocks,
    divider: CpllDivider,
}

impl RuntimeCpuClock {
    pub(crate) fn new(clocks: BootClocks, divider: CpllDivider) -> Self {
        Self { clocks, divider }
    }

    /// The clock tree's keeper, the one writer of its words.
    pub(crate) fn into_keeper(self) -> BootClocks {
        self.clocks
    }
}

impl oer_soc_espressif_family_boot::adoption::CpuClock for RuntimeCpuClock {
    fn sample(&self) -> oer_soc_espressif_family_boot::adoption::CpuRate {
        #[cfg(target_arch = "riscv32")]
        {
            let cpu = self.clocks.cpu_divider();
            cpu_rate(
                self.clocks.root(),
                cpu.integer,
                cpu.fractional,
                self.divider.dividers(),
            )
        }
        // The host has no CPU clock to read: its adoption counts nothing.
        #[cfg(not(target_arch = "riscv32"))]
        {
            let _ = (&self.clocks, &self.divider);
            oer_soc_espressif_family_boot::adoption::CpuRate::Unsupported(
                oer_soc_espressif_family_boot::adoption::UnsupportedCpuClock::UnknownRate,
            )
        }
    }
}

/// The adopted CPU rate from the root, the integer divider, whether a
/// fractional divider is set, and the CPU PLL's dividers.
#[cfg(any(target_arch = "riscv32", test))]
fn cpu_rate(
    root: CpuRoot,
    divider: u8,
    fractional: bool,
    pll: CpllDividers,
) -> oer_soc_espressif_family_boot::adoption::CpuRate {
    use oer_soc_espressif_family_boot::adoption::{CpuRate, UnsupportedCpuClock};
    // The rate first: with a root of no known rate the divider says nothing.
    match (frequency(root, divider, pll), fractional) {
        (None, _) => CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate),
        (Some(_), true) => CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider),
        (Some(hz), false) => CpuRate::Integer(hz),
    }
}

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

/// The memory PLL's `I2C_MPLL_IR_CAL_RSTB`, which reads 1 once the PLL's bytes read: right
/// after its power they read 0, and a field written over that clears its neighbours, this one
/// among them (HW_S31_MPLL_START_20261224).
pub const MEMORY_PLL_IR_CAL_RSTB: ByteField<Request> = const {
    match routed_field(
        oer_soc_espressif_esp32s31_pac::analog_i2c::mpll::ir_cal_ext_cap::IR_CAL_RSTB,
    ) {
        Some(field) => field,
        None => panic!("a host serves the memory PLL's block"),
    }
};

#[cfg(test)]
mod frequency_tests {
    use super::*;
    use oer_portable_values_bounded::bits::U32;

    #[test]
    fn the_adoption_gives_each_profile_s_rate_and_fails_every_other_clock() {
        use oer_soc_espressif_family_boot::adoption::{CpuRate, UnsupportedCpuClock};
        for profile in [
            super::super::CpuProfile::Mhz160,
            super::super::CpuProfile::Mhz320,
        ] {
            let profile = profile.clock();
            let pll = profile.pll.expect("CPLL profile");
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, false, pll),
                CpuRate::Integer(profile.rates.cpu)
            );
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, true, pll),
                CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider)
            );
        }
        let pll = super::super::CPLL_320;
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 0, false, pll),
            CpuRate::Integer(XTAL)
        );
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 1, false, pll),
            CpuRate::Integer(Hertz::new(20_000_000).expect("half the crystal"))
        );
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 0, true, pll),
            CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider)
        );
        for root in [CpuRoot::RcFast, CpuRoot::PllF240m] {
            for fractional in [false, true] {
                assert_eq!(
                    cpu_rate(root, 0, fractional, pll),
                    CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate)
                );
            }
        }
        let mut pll = pll;
        pll.reference = U32::constant::<0>();
        assert_eq!(
            cpu_rate(CpuRoot::Cpll, 0, false, pll),
            CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate)
        );
    }

    #[test]
    fn an_unmeasured_or_invalid_source_cannot_supply_a_delay_rate() {
        let mut pll = super::super::CPLL_320;
        assert_eq!(frequency(CpuRoot::RcFast, 0, pll), None);
        pll.reference = U32::constant::<0>();
        assert_eq!(frequency(CpuRoot::Cpll, 0, pll), None);
    }

    #[test]
    fn the_cpu_s_rates_are_the_crystal_and_every_profile_and_their_ends_follow() {
        let rates: std::vec::Vec<u32> = super::CPU_RATES.iter().map(|rate| rate.get()).collect();
        assert_eq!(rates, [40_000_000, 160_000_000, 320_000_000]);
        assert_eq!(super::SLOWEST_CPU.get(), 40_000_000);
        assert_eq!(super::FASTEST_CPU.get(), 320_000_000);
    }
}
