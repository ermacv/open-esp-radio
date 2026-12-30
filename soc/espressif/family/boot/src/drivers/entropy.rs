//! The generator of random numbers: its noise source and its health tests, started and stopped.
//! The boot starts it, and the program's owner stops it at a failed health test and starts it
//! again, by the one set-up that is here.
//! SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-193` (`rng_ll_enable`,
//! `rng_ll_disable`).
//!
//! No clock but these is its owner's to open: the vendor's loader keeps the fast RC oscillator on for it ("RNG always
//! needs it", ESP-IDF 4d80c1b2 `rtc_clk_init.c`), and the generator starts and runs with that oscillator off
//! (HW_S31_RANDOM_WORDS_WITHOUT_RC_FAST_20261230).

pub struct Profile<N, C> {
    pub noise_source: N,
    pub noise_position: N,
    pub repetition_cutoff: C,
    pub adaptive_cutoff: C,
    pub startup_samples: u16,
}

pub trait Registers {
    type Noise: Copy;
    type Cutoff: Copy;
    /// What shows that the bus clock is open: the generator's own words are reached by it alone.
    type Open;
    fn open_bus_clock(&mut self) -> Self::Open;
    fn open_clock(&mut self, open: &Self::Open);
    /// Assert the generator's reset.
    fn assert_reset(&mut self);
    /// Release the generator's reset.
    fn release_reset(&mut self);
    fn configure_noise(&mut self, open: &Self::Open, profile: &Profile<Self::Noise, Self::Cutoff>);
    fn configure_health_test(&mut self, open: &Self::Open, samples: u16);
    fn enable_sampling(&mut self, open: &Self::Open);
    fn start_health_test(&mut self, open: &Self::Open);
    fn end_health_tests(&mut self, open: &Self::Open);
    /// Take sampling, the conditioner and the output mode off.
    fn disable_sampling(&mut self, open: &Self::Open);
    fn close_clock(&mut self, open: &Self::Open);
    /// Close the bus clock: `open` shows nothing any more.
    fn close_bus_clock(&mut self, open: Self::Open);
}

/// The profile of the generator that `R` reaches.
pub type ProfileOf<R> = Profile<<R as Registers>::Noise, <R as Registers>::Cutoff>;

/// Start the noise source and its health tests, from any state: the reset is a part of it.
/// Nothing waits for the startup test. The bus clock is open behind it, as the result shows.
pub fn start<R: Registers>(registers: &mut R, profile: &ProfileOf<R>) -> R::Open {
    let open = registers.open_bus_clock();
    // REDUNDANT: the block's own clock bit, set before the block's reset. The reset below
    // clears it: behind this set-up it reads zero, and the words change with it at zero and
    // at one alike (HW_S31_TRNG_CLOCK_BIT_LOST_TO_RESET_20261227). Not known: what the bit
    // gates, and whether the reset's pulse needs it, and so it stays.
    registers.open_clock(&open);
    registers.assert_reset();
    registers.release_reset();
    registers.configure_noise(&open, profile);
    registers.configure_health_test(&open, profile.startup_samples);
    registers.enable_sampling(&open);
    registers.start_health_test(&open);
    open
}

/// Stop the health tests and the noise source, and close the clocks: `open` ends with them, so that no word
/// of the generator is read until its next [`start`].
pub fn stop<R: Registers>(registers: &mut R, open: R::Open) {
    registers.end_health_tests(&open);
    registers.disable_sampling(&open);
    registers.close_clock(&open);
    registers.close_bus_clock(open);
}
