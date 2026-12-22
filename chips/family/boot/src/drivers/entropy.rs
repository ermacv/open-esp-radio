//! Start the noise source and its health tests without waiting for them.
//! SOURCE: ESP-IDF 4d80c1b2 `hal/esp32s31/include/hal/rng_ll.h:163-178`.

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
}

pub fn start<R: Registers>(registers: &mut R, profile: &Profile<R::Noise, R::Cutoff>) {
    registers.open_bus_clock();
    registers.open_clock();
    registers.assert_reset();
    registers.release_reset();
    registers.configure_noise(profile);
    registers.configure_health_test(profile.startup_samples);
    registers.enable_sampling();
    registers.start_health_test();
}
