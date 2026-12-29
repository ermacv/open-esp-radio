//! Register ports for the bootstrap's SoC initialization, which `esp_hal::init` and the
//! ESP-IDF application startup did before the bootstrap owned the chip:
//! hart 1 contained, the three APM access-path filters opened, the LP TRNG
//! running with its health tests. The PMS words and PSRAM PMA7 are the
//! bundled bootloader's and stay as found.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/mod.rs:22-141`
//! (`riscv_preinit`: the TRNG enable),
//! `esp-hal/src/soc/esp32s31/cpu_control.rs:6-96` (hart 1 stalled and held),
//! `esp-hal/src/soc/mod.rs:81-565` (`init`: the APM filters),
//! `esp-hal/src/soc/esp32s31/trng.rs` (`rng_ll_enable`) and ESP-IDF 4d80c1b2
//! `components/soc/esp32s31/register/soc/{lp_apm,hp_apm,hp_mem_apm}_reg.h`
//! (`FUNC_CTRL`: the masters' filter enables) and
//! `components/hal/esp32s31/include/hal/rng_ll.h:163-178`.

use crate::peripherals::entropy::Generator;
use crate::system::platform::{Hart, SecondaryHart, core_control::CoreControlRegisters};
use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    hp_apm::HpApmFilter, hp_mem_apm::HpMemApmFilter, instances, lp_apm::LpApmFilter,
};
use oer_soc_espressif_family_boot::drivers::{access_control, cores, soc};

/// The SoC words the bootstrap initializes: the three APM filters, the
/// generator of random numbers, and the core-control words that contain hart 1.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Soc<
    P: Placement = At<instances::LpApm>,
    Q: Placement = At<instances::HpApm>,
    R: Placement = At<instances::HpMemApm>,
    S: Placement = At<instances::Trng>,
    T: Placement = At<instances::LpPericlkrst>,
    C = CoreControlRegisters,
> {
    lp_apm: LpApmFilter<P>,
    hp_apm: HpApmFilter<Q>,
    hp_mem_apm: HpMemApmFilter<R>,
    generator: Generator<S, T>,
    cores: C,
}

impl Soc {
    /// Own the bootstrap's SoC parts and the core-control words.
    pub(crate) fn new(
        lp_apm: LpApmFilter,
        hp_apm: HpApmFilter,
        hp_mem_apm: HpMemApmFilter,
        generator: Generator,
        cores: CoreControlRegisters,
    ) -> Self {
        Self {
            lp_apm,
            hp_apm,
            hp_mem_apm,
            generator,
            cores,
        }
    }
}
impl<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement> cores::Registers
    for Soc<P, Q, R, S, T>
{
    type Secondary = SecondaryHart;
    const SECONDARIES: &'static [SecondaryHart] = &Hart::SECONDARIES;
    fn request_stall(&mut self, hart: SecondaryHart) {
        self.cores.request_stall(hart.hart());
    }
    fn hold(&mut self, hart: SecondaryHart) {
        self.cores.hold(hart);
    }
    fn clear_boot_address(&mut self, hart: SecondaryHart) {
        self.cores.set_boot_address(hart, 0);
    }
}
impl<P: Placement, Q: Placement, R: Placement, S: Placement, T: Placement, C>
    access_control::Registers for Soc<P, Q, R, S, T, C>
{
    fn open_lp_filter(&mut self) {
        self.lp_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en();
        });
    }
    fn open_hp_filter(&mut self) {
        self.hp_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en()
                .clear_m4_func_en()
                .clear_m5_func_en()
                .clear_m6_func_en();
        });
    }
    fn open_memory_filter(&mut self) {
        self.hp_mem_apm.modify_func_ctrl(|w| {
            w.clear_m0_func_en()
                .clear_m1_func_en()
                .clear_m2_func_en()
                .clear_m3_func_en()
                .clear_m4_func_en()
                .clear_m5_func_en();
        });
    }
}
impl<P, Q, R, S, T> soc::Registers for Soc<P, Q, R, S, T>
where
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    Generator<S, T>: oer_soc_espressif_family_boot::drivers::entropy::Registers,
{
    type Generator = Generator<S, T>;
    fn generator(&mut self) -> &mut Self::Generator {
        &mut self.generator
    }
}
