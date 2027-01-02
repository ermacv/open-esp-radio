#![no_std]
#![forbid(unsafe_code)]

//! The true random number generator: its start and its stop, a word of it and its health flag. When it runs, and how long
//! its reader waits, is its driver's (`drivers/entropy`).

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    instances,
    lp_peri_clkrst::LpPericlkrstRngInit,
    trng::{Trng, TrngInit, clocks, debug_conf::HealthTestBypass},
};

#[cfg(test)]
mod tests;

/// Where the device's TRNG block lies.
pub type TrngPlacement = At<instances::Trng>;

/// Where the device's `RNG_CTRL` word lies.
pub type RngClockPlacement = At<instances::LpPericlkrst>;

/// What the generator is set up with.
pub struct Profile {
    pub noise_source: U32<5>,
    pub noise_position: U32<5>,
    pub repetition_cutoff: U32<9>,
    pub adaptive_cutoff: U32<9>,
    pub startup_samples: u16,
}

/// The generator's one set-up.
///
/// SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-178`:
/// noise source/position 0x10, repetition/adaptive cutoffs 0x1f/0x12,
/// 1024 startup health-test samples.
pub const PROFILE: Profile = Profile {
    noise_source: U32::constant::<0x10>(),
    noise_position: U32::constant::<0x10>(),
    repetition_cutoff: U32::constant::<0x1f>(),
    adaptive_cutoff: U32::constant::<0x12>(),
    startup_samples: 1024,
};

/// The clock that the generator's words stand on.
pub type Clock = clocks::Peripheral;

/// The proof that the generator's bus clock is open: [`Generator`] alone makes one, as it opens the clock. Who has it
/// lends it to the stop that closes the clock, and ends with that.
pub struct RngOpen(());

/// `RNG_CTRL` gates this instance.
impl StandsOn<clocks::Peripheral, RngOpen> for TrngPlacement {}

/// The words the generator is started and stopped by: its configuration, and its clock and
/// reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Generator<P: Placement = TrngPlacement, Q: Placement = RngClockPlacement> {
    words: Shut<TrngInit<P>, clocks::Peripheral>,
    clock: LpPericlkrstRngInit<Q>,
}

impl<P: Placement, Q: Placement> Generator<P, Q> {
    /// The device over its parts. This performs no MMIO.
    pub const fn new(
        words: Shut<TrngInit<P>, clocks::Peripheral>,
        clock: LpPericlkrstRngInit<Q>,
    ) -> Self {
        Self { words, clock }
    }
}

/// The generator's noise source and its health tests, started and stopped.
///
/// SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-193` (`rng_ll_enable`,
/// `rng_ll_disable`).
///
/// No clock but these is its owner's to open: the vendor's loader keeps the fast RC oscillator on for it ("RNG always
/// needs it", ESP-IDF 4d80c1b2 `rtc_clk_init.c`), and the generator starts and runs with that oscillator off
/// (HW_S31_RANDOM_WORDS_WITHOUT_RC_FAST_20261230).
impl<P: Placement + StandsOn<clocks::Peripheral, RngOpen>, Q: Placement> Generator<P, Q> {
    /// Start the noise source and its health tests, from any state: the reset is a part of it.
    /// Nothing waits for the startup test. The bus clock is open behind it, as the result shows.
    fn start(&mut self, profile: &Profile) -> RngOpen {
        let open = self.open_bus_clock();
        // REDUNDANT: the block's own clock bit, set before the block's reset. The reset below
        // clears it: behind this set-up it reads zero, and the words change with it at zero and
        // at one alike (HW_S31_TRNG_CLOCK_BIT_LOST_TO_RESET_20261227). Not known: what the bit
        // gates, and whether the reset's pulse needs it, and so it stays.
        self.open_clock(&open);
        self.assert_reset();
        self.release_reset();
        self.configure_noise(&open, profile);
        self.configure_health_test(&open, profile.startup_samples);
        self.enable_sampling(&open);
        self.start_health_test(&open);
        open
    }

    /// Stop the health tests and the noise source, and close the clocks: who has `open` ends with this, so that no word
    /// of the generator is read until its next [`start`](Self::start).
    fn stop(&mut self, open: &RngOpen) {
        self.end_health_tests(open);
        self.disable_sampling(open);
        self.close_clock(open);
        self.close_bus_clock();
    }

    fn open_bus_clock(&mut self) -> RngOpen {
        self.clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_clk_en(ClockGate::Enabled);
        });
        RngOpen(())
    }
    fn open_clock(&mut self, open: &RngOpen) {
        self.words.opened(open).modify_date(|w| {
            w.set_clk_en();
        });
    }
    fn assert_reset(&mut self) {
        self.clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_rst_en(Reset::Asserted);
        });
    }
    fn release_reset(&mut self) {
        self.clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_rst_en(Reset::Released);
        });
    }
    fn configure_noise(&mut self, open: &RngOpen, profile: &Profile) {
        self.words.opened(open).modify_conf(|w| {
            w.set_noise_source_sel(profile.noise_source)
                .set_noise_pos_sel(profile.noise_position)
                .set_repetition_value_c(profile.repetition_cutoff)
                .set_adpative_value_c(profile.adaptive_cutoff);
        });
    }
    fn configure_health_test(&mut self, open: &RngOpen, samples: u16) {
        self.words.opened(open).modify_debug_conf(|w| {
            w.set_startup_test_limit(samples)
                .set_health_test_bypass(HealthTestBypass::NotBypassed);
        });
    }
    fn enable_sampling(&mut self, open: &RngOpen) {
        self.words.opened(open).modify_conf(|w| {
            w.set_random_output_mode()
                .set_noise_crc_en()
                .set_sample_enable();
        });
    }
    fn start_health_test(&mut self, open: &RngOpen) {
        self.words
            .opened(open)
            .trigger_debug_conf_startup_test_start();
    }
    fn end_health_tests(&mut self, open: &RngOpen) {
        self.words.opened(open).trigger_debug_conf_health_test_end();
    }
    /// Take sampling, the conditioner and the output mode off.
    fn disable_sampling(&mut self, open: &RngOpen) {
        self.words.opened(open).modify_conf(|w| {
            w.clear_random_output_mode()
                .clear_noise_crc_en()
                .clear_sample_enable();
        });
    }
    fn close_clock(&mut self, open: &RngOpen) {
        self.words.opened(open).modify_date(|w| {
            w.clear_clk_en();
        });
    }
    fn close_bus_clock(&mut self) {
        self.clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_clk_en(ClockGate::Disabled);
        });
    }
}

/// The generator with its output and its flag, as the split of the chip gives them: no word of it was read.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct EntropyRegisters<P: Placement = TrngPlacement, Q: Placement = RngClockPlacement> {
    trng: Shut<Trng<P>, clocks::Peripheral>,
    generator: Generator<P, Q>,
}

impl<P: Placement, Q: Placement> EntropyRegisters<P, Q> {
    pub const fn new(trng: Shut<Trng<P>, clocks::Peripheral>, generator: Generator<P, Q>) -> Self {
        Self { trng, generator }
    }
}

impl<P: Placement + StandsOn<clocks::Peripheral, RngOpen>, Q: Placement> EntropyRegisters<P, Q> {
    /// Start the noise source and its health tests by `profile`, from any state. Nothing waits for the startup test. The
    /// bus clock is open behind it, as the result shows.
    pub fn start(&mut self, profile: &Profile) -> RngOpen {
        self.generator.start(profile)
    }

    /// Stop the health tests and the noise source, and close the clocks: who has `open` ends with this, so that no word
    /// of the generator is read until its next [`start`](Self::start).
    pub fn stop(&mut self, open: &RngOpen) {
        self.generator.stop(open);
    }

    /// The word that the generator gives now. How far two reads lie apart is the reader's.
    pub fn word(&mut self, open: &RngOpen) -> u32 {
        self.trng
            .opened(open)
            .read_crc_sync_data()
            .sw_crc_random_data_sync()
    }

    /// Whether a health test failed since the start.
    pub fn failed(&mut self, open: &RngOpen) -> bool {
        self.trng.opened(open).read_int_raw().error_int_raw()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b>
    EntropyRegisters<oer_portable_machine_mmio::Host<'a>, oer_portable_machine_mmio::Host<'b>>
{
    /// The generator over host memory from each instance's base.
    pub fn host(
        trng: &'a mut [u32],
        clock: &'b mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        let (words, trng) = oer_soc_espressif_esp32s31_pac::trng::trng_host(trng)?;
        let generator = Generator::new(Shut::new(words), LpPericlkrstRngInit::host(clock)?);
        Ok(Self::new(Shut::new(trng), generator))
    }
}
