//! The generator of random numbers: its noise source and its health tests, started and stopped.
//! The boot starts it, and the program's owner stops it at a failed health test and starts it
//! again, by the one set-up that is here.
//! SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-193` (`rng_ll_enable`,
//! `rng_ll_disable`).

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
    fn open_bus_clock(&mut self);
    fn open_clock(&mut self);
    /// Assert the generator's reset.
    fn assert_reset(&mut self);
    /// Release the generator's reset.
    fn release_reset(&mut self);
    fn configure_noise(&mut self, profile: &Profile<Self::Noise, Self::Cutoff>);
    fn configure_health_test(&mut self, samples: u16);
    fn enable_sampling(&mut self);
    fn start_health_test(&mut self);
    fn end_health_tests(&mut self);
    /// Take sampling, the conditioner and the output mode off.
    fn disable_sampling(&mut self);
    fn close_clock(&mut self);
    fn close_bus_clock(&mut self);
}

/// The profile of the generator that `R` reaches.
pub type ProfileOf<R> = Profile<<R as Registers>::Noise, <R as Registers>::Cutoff>;

/// Start the noise source and its health tests, from any state: the reset is a part of it.
/// Nothing waits for the startup test.
pub fn start<R: Registers>(registers: &mut R, profile: &ProfileOf<R>) {
    registers.open_bus_clock();
    // REDUNDANT: the block's own clock bit, set before the block's reset. The reset below
    // clears it: behind this set-up it reads zero, and the words change with it at zero and
    // at one alike (HW_S31_TRNG_CLOCK_BIT_LOST_TO_RESET_20261227). Not known: what the bit
    // gates, and whether the reset's pulse needs it, and so it stays.
    registers.open_clock();
    registers.assert_reset();
    registers.release_reset();
    registers.configure_noise(profile);
    registers.configure_health_test(profile.startup_samples);
    registers.enable_sampling();
    registers.start_health_test();
}

/// Stop the health tests and the noise source, and close the clocks. No word of the generator
/// is read until its next [`start`].
pub fn stop<R: Registers>(registers: &mut R) {
    registers.end_health_tests();
    registers.disable_sampling();
    registers.close_clock();
    registers.close_bus_clock();
}
