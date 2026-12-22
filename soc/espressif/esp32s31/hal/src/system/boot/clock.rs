//! The chip's clock tree as the HAL composes it: the crystal's rate, the
//! CPU's rates and the runtime's reader of the CPU clock. The clock words
//! themselves are the ip crates' devices.

use oer_portable_values_byte_registers::FieldValue;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
#[cfg(any(target_arch = "riscv32", test))]
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CpuRoot;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{Request, routed_field};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CpllDivider;
#[cfg(any(target_arch = "riscv32", test))]
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CpllDividers;
use oer_soc_espressif_family_boot::adoption::CpuHz;

use super::CpuProfile;

/// The chip's supported crystal, in hertz: the clock owner's divider
/// calculation and the PHY's RFPLL read it.
/// SOURCE: ESP-IDF 4d80c1b2 `soc/esp32s31/include/soc/clk_tree_defs.h:125-127`.
pub const XTAL_HZ: u32 = 40_000_000;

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
/// (`CpuFrequency::from_dividers` refuses both). A new profile or root
/// moves [`SLOWEST_CPU`] and [`FASTEST_CPU`] or fails the build.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/bootloader_support/src/bootloader_clock_init.c:23-25` ("the
/// ROM bootloader is running at 40 MHz" on a power-on reset) and
/// [`XTAL_HZ`].
pub const CPU_RATES: [CpuHz; 1 + CpuProfile::ALL.len()] = const {
    let mut rates = [hertz(XTAL_HZ); 1 + CpuProfile::ALL.len()];
    let mut index = 0;
    while index < CpuProfile::ALL.len() {
        rates[index + 1] = hertz(CpuProfile::ALL[index].clock().rates.cpu_hz);
        index += 1;
    }
    rates
};

/// The slowest of [`CPU_RATES`].
pub const SLOWEST_CPU: CpuHz = const {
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
pub const FASTEST_CPU: CpuHz = const {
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

/// A rate of [`CPU_RATES`]; zero fails the build.
const fn hertz(hz: u32) -> CpuHz {
    match CpuHz::new(hz) {
        Some(rate) => rate,
        None => panic!("a CPU rate is nonzero"),
    }
}

/// A stable CPU rate, derived from the owned clock registers, never ROM state.
#[cfg(any(target_arch = "riscv32", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CpuFrequency(u32);

#[cfg(any(target_arch = "riscv32", test))]
impl CpuFrequency {
    fn from_dividers(root: CpuRoot, cpu: u8, pll: CpllDividers) -> Option<Self> {
        let root_hz = match root {
            CpuRoot::Xtal => XTAL_HZ,
            CpuRoot::Cpll => XTAL_HZ
                .checked_mul(u32::from(pll.feedback))?
                .checked_div(pll.reference.get())?,
            // The bootstrap profiles use XTAL or the calibrated CPLL. No
            // guessed oscillator rate is admitted for a short settle.
            CpuRoot::RcFast | CpuRoot::PllF240m => return None,
        };
        let hz = root_hz / (u32::from(cpu) + 1);
        (hz != 0).then_some(Self(hz))
    }
}

/// The runtime's reader of the CPU clock: the root and the CPU's divider
/// (`HP_SYS_CLKRST`) and the CPU PLL's pair (`LP_AON_CLKRST`), read through
/// the two devices' read atoms. It is the HAL's implementation of the
/// family's `adoption::CpuClock` until the slice of tasks/711 that takes
/// the runtime's adoption.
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
    use oer_soc_espressif_family_boot::adoption::{CpuHz, CpuRate, UnsupportedCpuClock};
    // The rate first: with a root of no known rate the divider says nothing.
    match (
        CpuFrequency::from_dividers(root, divider, pll).and_then(|rate| CpuHz::new(rate.0)),
        fractional,
    ) {
        (None, _) => CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate),
        (Some(_), true) => CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider),
        (Some(hz), false) => CpuRate::Integer(hz),
    }
}

/// The memory PLL's `I2C_MPLL_IR_CAL_EXT_CAP`, 3, written before the PLL
/// is powered. Its meaning is not known: the vendor's loader writes it
/// without a comment, and the ROM leaves 1 (three boards read in the ROM's
/// download mode); kept until a stand run shows the PSRAM's clock without
/// it.
///
/// SOURCE: ESP-IDF 9a97f6c5
/// `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:61`
/// (`bootloader_hardware_init`, before the memory PLL is configured);
/// the read of 1: `HW_S31_MPLL_ROUTE_20261220`.
pub const MEMORY_PLL_IR_CAL_EXT_CAP: FieldValue<Request> = const {
    match routed_field(
        oer_soc_espressif_esp32s31_pac::analog_i2c::mpll::ir_cal_ext_cap::IR_CAL_EXT_CAP,
    ) {
        Some(field) => match field.place(3) {
            Some(value) => value,
            None => panic!("3 fits the field"),
        },
        None => panic!("a host serves the memory PLL's block"),
    }
};

#[cfg(test)]
mod frequency_tests {
    use super::*;
    use oer_portable_values_bounded::bits::U32;

    #[test]
    fn the_adoption_gives_each_profile_s_rate_and_fails_every_other_clock() {
        use oer_soc_espressif_family_boot::adoption::{CpuHz, CpuRate, UnsupportedCpuClock};
        for profile in [
            super::super::CpuProfile::Mhz160,
            super::super::CpuProfile::Mhz320,
        ] {
            let profile = profile.clock();
            let pll = profile.pll.expect("CPLL profile");
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, false, pll),
                CpuRate::Integer(CpuHz::new(profile.rates.cpu_hz).expect("a profile's rate"))
            );
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, true, pll),
                CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider)
            );
        }
        let pll = super::super::CPLL_320;
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 0, false, pll),
            CpuRate::Integer(CpuHz::new(40_000_000).expect("the crystal's rate"))
        );
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 1, false, pll),
            CpuRate::Integer(CpuHz::new(20_000_000).expect("half the crystal"))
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
        assert_eq!(CpuFrequency::from_dividers(CpuRoot::RcFast, 0, pll), None);
        pll.reference = U32::constant::<0>();
        assert_eq!(CpuFrequency::from_dividers(CpuRoot::Cpll, 0, pll), None);
    }

    #[test]
    fn the_cpu_s_rates_are_the_crystal_and_every_profile_and_their_ends_follow() {
        let rates: std::vec::Vec<u32> = super::CPU_RATES.iter().map(|rate| rate.get()).collect();
        assert_eq!(rates, [40_000_000, 160_000_000, 320_000_000]);
        assert_eq!(super::SLOWEST_CPU.get(), 40_000_000);
        assert_eq!(super::FASTEST_CPU.get(), 320_000_000);
    }
}
