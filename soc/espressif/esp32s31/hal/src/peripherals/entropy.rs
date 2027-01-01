//! Entropy from the true random number generator: the device ([`Generator`]) and the program's owner of its
//! words ([`Entropy`]), which has it run for the time of a draw alone.

use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};
use oer_portable_time_values::Duration;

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
    pub(crate) const fn new(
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
    pub(crate) fn start(&mut self, profile: &Profile) -> RngOpen {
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
    pub(crate) const fn new(
        trng: Shut<Trng<P>, clocks::Peripheral>,
        generator: Generator<P, Q>,
    ) -> Self {
        Self { trng, generator }
    }
}

/// The shortest time between two reads of the generator's output, as the
/// settle counter counts it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/hw_random.c:43,89`: consecutive
/// reads are at least 16 APB clock cycles apart (`apb_cycle_wait_num`).
/// That is under one microsecond at every APB frequency of at least
/// 16 MHz; two microseconds of a clock counting whole microseconds
/// guarantee at least one. TRM_S31_V02_RNG asks for no more than a million reads a second.
pub const READ_GAP: Duration = Duration::from_micros(2);

/// The settle that waits out [`READ_GAP`], checked when the crate compiles.
const READ_GAP_SETTLE: SettleLimit = SettleLimit::constant::<{ READ_GAP.as_micros() }>();

/// A part of the wait for the startup test, and how many there are: 80 us together.
///
/// The 80 us are our margin and no property of the chip. The startup test of [`PROFILE`]'s
/// samples took 32 to 37 us on one board at one temperature
/// (HW_S31_TRNG_STARTUP_TEST_LENGTH_20261227), and nothing shows a passed test's end. A failure that
/// comes later is seen too, as long as it comes before the last word of the draw: the flag is read behind that.
const STARTUP_PART: SettleLimit = SettleLimit::constant::<20>();
const STARTUP_PARTS: usize = 4;

/// Why the generator gave no word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntropyError {
    /// A startup or continuous health test failed while the words were drawn: the generator's raw
    /// health-error flag was set.
    HealthTest,
}

/// The generator for the time of one draw: it runs from here on, its startup test over, and the destructor
/// stops it.
struct Running<'e, K: SettleCounter, P, Q: Placement>
where
    P: Placement + StandsOn<clocks::Peripheral, RngOpen>,
{
    trng: &'e mut Shut<Trng<P>, clocks::Peripheral>,
    generator: &'e mut Generator<P, Q>,
    counter: &'e K,
    open: RngOpen,
}

impl<'e, K: SettleCounter, P, Q: Placement> Running<'e, K, P, Q>
where
    P: Placement + StandsOn<clocks::Peripheral, RngOpen>,
{
    fn begins(
        trng: &'e mut Shut<Trng<P>, clocks::Peripheral>,
        generator: &'e mut Generator<P, Q>,
        counter: &'e K,
    ) -> Self {
        let open = generator.start(&PROFILE);
        let running = Self {
            trng,
            generator,
            counter,
            open,
        };
        for _ in 0..STARTUP_PARTS {
            running.waits(STARTUP_PART);
        }
        running
    }

    fn waits(&self, limit: SettleLimit) {
        match settle(Settle::new(limit, self.counter), || None::<()>) {
            Ok(()) | Err(Unsettled) => {}
        }
    }

    /// The next word; the one behind it is at least [`READ_GAP`] away.
    fn word(&mut self) -> u32 {
        let word = self
            .trng
            .opened(&self.open)
            .read_crc_sync_data()
            .sw_crc_random_data_sync();
        self.waits(READ_GAP_SETTLE);
        word
    }

    /// Whether a health test failed since the start.
    fn failed(&mut self) -> bool {
        self.trng.opened(&self.open).read_int_raw().error_int_raw()
    }
}

impl<K: SettleCounter, P, Q: Placement> Drop for Running<'_, K, P, Q>
where
    P: Placement + StandsOn<clocks::Peripheral, RngOpen>,
{
    fn drop(&mut self) {
        self.generator.stop(&self.open);
    }
}

/// Owns the true random number generator for the image's lifetime. It runs for the time of a draw alone.
///
/// A draw starts it, waits for its startup test ([`STARTUP_PARTS`] times [`STARTUP_PART`]), takes its words
/// [`READ_GAP`] apart, reads the health-error flag behind the last of them and stops it. So the tests judged the noise
/// right before the words and while they were taken, and a flag speaks of this draw alone. One of 32 octets takes some 100 us.
///
/// **The vendor's generator runs on from the start of the program** (ESP-IDF 4d80c1b2
/// `components/esp_hw_support/hw_random.c:115`, `init_rng`), and nothing there reads the flag. A generator that runs fails its tests by chance:
/// at the vendor's cutoffs about once in 14 minutes (HW_S31_TRNG_FALSE_FAILURES_20270101), and its flag stands until a reset. So the
/// first draw behind an idle hour would be refused nearly always. The words behind a start are like those of a generator
/// that runs on (HW_S31_TRNG_WORDS_BEHIND_A_START_20270101).
///
/// Nobody else needs it to run: its numbers go to the software here, and by TRM_S31_V02_RNG to the chip's key manager and its
/// ECDSA block, which have no owner in this tree. Who takes one of these up borrows the generator for it.
///
/// Until its first draw it stands as the chip's earlier stages left it: the start is made from any state.
pub struct Entropy<K: SettleCounter, P: Placement = TrngPlacement, Q: Placement = RngClockPlacement>
{
    registers: EntropyRegisters<P, Q>,
    counter: K,
    failures: u32,
}

impl<K: SettleCounter, P: Placement + StandsOn<clocks::Peripheral, RngOpen>, Q: Placement>
    Entropy<K, P, Q>
{
    /// Own the generator, whose waits `counter` counts. This performs no MMIO.
    pub const fn new(registers: EntropyRegisters<P, Q>, counter: K) -> Self {
        Self {
            registers,
            counter,
            failures: 0,
        }
    }

    /// Fill `bytes` with random bytes of one draw, four from each word, little-endian. None are drawn for none.
    ///
    /// # Errors
    /// The health-error flag, read behind the last word, is set. `bytes` is all zero then: no word of a
    /// failing generator is left behind. The next draw starts the generator anew.
    pub fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let EntropyRegisters { trng, generator } = &mut self.registers;
        let mut running = Running::begins(trng, generator, &self.counter);
        let mut places = bytes.iter_mut();
        while let Some(first) = places.next() {
            let place = core::iter::once(first).chain(places.by_ref().take(3));
            for (byte, random) in place.zip(running.word().to_le_bytes()) {
                *byte = random;
            }
        }
        let failed = running.failed();
        drop(running);
        if failed {
            bytes.fill(0);
            self.failures = self.failures.saturating_add(1);
            return Err(EntropyError::HealthTest);
        }
        Ok(())
    }

    /// `N` random bytes of one draw.
    ///
    /// # Errors
    /// As [`Self::fill`].
    pub fn random_bytes<const N: usize>(&mut self) -> Result<[u8; N], EntropyError> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    /// One random word, a draw of its own.
    ///
    /// # Errors
    /// As [`Self::fill`].
    pub fn random(&mut self) -> Result<u32, EntropyError> {
        self.random_bytes().map(u32::from_le_bytes)
    }

    /// How many draws were refused since the owner was made.
    pub const fn failures(&self) -> u32 {
        self.failures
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
