//! Entropy from the true random number generator: the device ([`Generator`]), which the
//! bootstrap starts, and the program's owner of its words ([`Entropy`]), which stops it at a
//! failed health test and has the next draw start it again.

use oer_portable_machine_mmio::{At, Placement, Shut, StandsOn};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::Reading;

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    instances,
    lp_peri_clkrst::LpPericlkrstRngInit,
    trng::{Trng, TrngInit, clocks, debug_conf::HealthTestBypass},
};

use super::system_timer::Gate;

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

/// The generator's one set-up, the bootstrap's and the program's.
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

/// The proof that the generator's bus clock is open: [`Generator`] alone makes one, as it opens the clock or finds it
/// open, and takes it as it closes the clock.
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

    /// The proof of the bus clock, where the clock's word shows it open: one read.
    fn found_open(&self) -> Option<RngOpen> {
        (self.clock.read_rng_ctrl().lp_rng_clk_en() == ClockGate::Enabled).then_some(RngOpen(()))
    }
}

/// The generator's noise source and its health tests, started and stopped: the boot starts it, and the
/// program's owner stops it at a failed health test and starts it again, by the one set-up that is
/// here.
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

    /// Stop the health tests and the noise source, and close the clocks: `open` ends with them, so that no word
    /// of the generator is read until its next [`start`](Self::start).
    fn stop(&mut self, open: RngOpen) {
        self.end_health_tests(&open);
        self.disable_sampling(&open);
        self.close_clock(&open);
        self.close_bus_clock(open);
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
    /// `open` shows nothing any more.
    fn close_bus_clock(&mut self, _open: RngOpen) {
        self.clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_clk_en(ClockGate::Disabled);
        });
    }
}

/// The generator with its output and status, as the program's start found it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct EntropyRegisters<P: Placement = TrngPlacement, Q: Placement = RngClockPlacement> {
    trng: Shut<Trng<P>, clocks::Peripheral>,
    generator: Generator<P, Q>,
    /// The proof of its bus clock, absent where the start found that shut.
    open: Option<RngOpen>,
}

impl<P: Placement, Q: Placement> EntropyRegisters<P, Q> {
    /// The generator as the bootstrap handed it over, running: whether its bus clock is open is read once. One
    /// whose clock is shut is a stopped one, which the first draw starts.
    pub(crate) fn taken(
        trng: Shut<Trng<P>, clocks::Peripheral>,
        generator: Generator<P, Q>,
    ) -> (Self, Gate) {
        let open = generator.found_open();
        let gate = match open {
            Some(_) => Gate::Open,
            None => Gate::Shut,
        };
        (
            Self {
                trng,
                generator,
                open,
            },
            gate,
        )
    }
}

/// The generator's state as its owner reads it: the first condition of a working source that
/// does not hold, in the order they are read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntropyStatus {
    /// Its owner stopped it, its clock is closed or its reset is held.
    Unclocked,
    /// Sampling or the output conditioner is off.
    NotSampling,
    /// No health test runs on a selected noise source.
    Untested,
    /// A startup or continuous health test failed.
    Failed,
    /// Every condition of a working source holds.
    Healthy,
}

impl EntropyStatus {
    /// Every condition of a working source holds.
    pub const fn is_healthy(self) -> bool {
        matches!(self, Self::Healthy)
    }
}

/// The shortest time between two reads of the generator's output, as the
/// settle counter counts it.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/hw_random.c:43,89`: consecutive
/// reads are at least 16 APB clock cycles apart (`apb_cycle_wait_num`).
/// That is under one microsecond at every APB frequency of at least
/// 16 MHz; two microseconds of a clock counting whole microseconds
/// guarantee at least one.
pub const READ_GAP: Duration = Duration::from_micros(2);

/// The settle that waits out [`READ_GAP`], checked when the crate compiles.
const READ_GAP_SETTLE: SettleLimit = SettleLimit::constant::<{ READ_GAP.as_micros() }>();

/// How long one look for the health-error flag behind a new start lasts.
const STARTUP_LOOK: SettleLimit = SettleLimit::constant::<20>();

/// How many looks a draw makes behind a new start: 80 us together.
///
/// The 80 us are our margin and no property of the chip. The startup test of [`PROFILE`]'s
/// 1024 samples took 32 to 37 us on one board at one temperature
/// (HW_S31_TRNG_STARTUP_TEST_LENGTH_20261227), and nothing shows a passed test's end. The
/// length does not follow the samples as one would think: at 65535 it came out below that at
/// 1024, and why is not known. A test that lasts longer loses no failure: its flag rises and
/// the next draw sees it.
const STARTUP_LOOKS: usize = 4;

/// Why the generator gave no word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntropyError {
    /// A startup or continuous health test failed: the generator's raw
    /// health-error flag was set. The generator is stopped, and the next draw starts it again.
    HealthTest,
}

/// Whether the generator runs.
enum State<C> {
    /// It runs, and its words were last read, or taken over, at `last`. A gap longer than the
    /// counter's wrap can only read "too soon", so a read never comes before its gap and waits
    /// at most one more [`READ_GAP`]. Its bus clock is open.
    Running { open: RngOpen, last: Reading<C> },
    /// A failed health test stopped it.
    Stopped,
}

/// Owns the true random number generator for the image's lifetime.
///
/// It spaces the reads by [`READ_GAP`] with a named settle and checks the health-error flag
/// after every read; [`Entropy::status`] tells whether the generator runs. A draw that sees the
/// flag stops the generator and is refused; the next draw starts it by the bootstrap's set-up.
/// On the stand each of 200 forced failures cost one draw (HW_S31_TRNG_RESTART_20261227).
/// To clear the flag alone does not mend it: with good noise it stood again at the next read
/// (HW_S31_TRNG_FLAG_ALONE_DOES_NOT_MEND_20261227).
///
/// The bootstrap does not wait for the startup test of its own start. This rests on the order
/// of a program's start: the owner is made and the first word read long after that test, behind
/// the bootstrap's clocks, memory and hand-off, which take milliseconds.
///
/// The counter's sample at the last read lives here, not in a global: over a hart's own
/// counter, whose readings do not leave their hart, the owner stays on its hart too.
pub struct Entropy<K: SettleCounter, P: Placement = TrngPlacement, Q: Placement = RngClockPlacement>
{
    trng: Shut<Trng<P>, clocks::Peripheral>,
    generator: Generator<P, Q>,
    counter: K,
    state: State<K::Counter>,
}

impl<K: SettleCounter, P: Placement + StandsOn<clocks::Peripheral, RngOpen>, Q: Placement>
    Entropy<K, P, Q>
{
    /// Own the generator, which runs, spacing reads on `counter`: the first comes a
    /// [`READ_GAP`] behind this. One that the program's start found with its bus clock shut is stopped.
    pub fn new(registers: EntropyRegisters<P, Q>, counter: K) -> Self {
        let EntropyRegisters {
            trng,
            generator,
            open,
        } = registers;
        let state = match open {
            Some(open) => State::Running {
                open,
                last: counter.sample(),
            },
            None => State::Stopped,
        };
        Self {
            trng,
            generator,
            counter,
            state,
        }
    }

    /// One random word, at least [`READ_GAP`] after the previous read.
    ///
    /// A named settle of at most [`READ_GAP`] waits out the gap. Behind a refusal the draw
    /// first starts the generator and looks for a failure of its startup test,
    /// [`STARTUP_LOOKS`] times [`STARTUP_LOOK`].
    ///
    /// # Errors
    /// The health-error flag, read after the word, is set: the word is dropped and the
    /// generator stopped.
    pub fn random(&mut self) -> Result<u32, EntropyError> {
        let open = match core::mem::replace(&mut self.state, State::Stopped) {
            State::Running { open, last } => {
                self.keep_the_gap(last);
                open
            }
            State::Stopped => self.start_again(),
        };
        let word = self
            .trng
            .opened(&open)
            .read_crc_sync_data()
            .sw_crc_random_data_sync();
        let last = self.counter.sample();
        if self.failed(&open) {
            return Err(self.stop(open));
        }
        self.state = State::Running { open, last };
        Ok(word)
    }

    fn keep_the_gap(&self, last: Reading<K::Counter>) {
        let counter = &self.counter;
        let gap = counter.cycles(READ_GAP_SETTLE);
        // Both ends keep the gap: the settle starts after the last read,
        // and it ends unsettled only once its own limit, the gap, has
        // passed since its start.
        match settle(Settle::new(READ_GAP_SETTLE, counter), || {
            (counter.sample().since(last) >= gap).then_some(())
        }) {
            Ok(()) | Err(Unsettled) => {}
        }
    }

    /// Whether a health test failed since the generator's start.
    fn failed(&mut self, open: &RngOpen) -> bool {
        self.trng.opened(open).read_int_raw().error_int_raw()
    }

    /// Start the stopped generator and give its startup test the time to fail: a flag that rises
    /// ends the wait, and the read behind it sees the flag.
    fn start_again(&mut self) -> RngOpen {
        let open = self.generator.start(&PROFILE);
        let trng = self.trng.opened(&open);
        for _ in 0..STARTUP_LOOKS {
            let look = settle(Settle::new(STARTUP_LOOK, &self.counter), || {
                trng.read_int_raw().error_int_raw().then_some(())
            });
            if look.is_ok() {
                break;
            }
        }
        open
    }

    /// Stop the generator at a failed test, whose state is [`State::Stopped`] already: what the draw answers.
    fn stop(&mut self, open: RngOpen) -> EntropyError {
        self.generator.stop(open);
        EntropyError::HealthTest
    }

    /// Fill `bytes` with random bytes, four from each word, little-endian.
    ///
    /// On an error `bytes` is all zero: no word of a failing generator is
    /// left behind.
    pub fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        let filled = self.fill_words(bytes);
        if filled.is_err() {
            bytes.fill(0);
        }
        filled
    }

    fn fill_words(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        let mut places = bytes.iter_mut();
        while let Some(first) = places.next() {
            let word = self.random()?.to_le_bytes();
            let place = core::iter::once(first).chain(places.by_ref().take(3));
            for (byte, random) in place.zip(word) {
                *byte = random;
            }
        }
        Ok(())
    }

    /// MEASURE: the flag and the error code, nothing else read.
    pub fn look(&mut self) -> [u32; 2] {
        let State::Running { open, .. } = &self.state else {
            return [9, 9];
        };
        let trng = self.trng.opened(open);
        [
            u32::from(trng.read_int_raw().error_int_raw()),
            trng.read_debug_conf().health_test_error_code().get(),
        ]
    }

    /// MEASURE: the conditioner off in a running generator.
    pub fn bare(&mut self) {
        if let State::Running { open, .. } = &self.state {
            self.generator.words.opened(open).modify_conf(|w| {
                w.clear_noise_crc_en();
            });
        }
    }

    /// MEASURE: a settle of so many microseconds.
    pub fn pause(&self, micros: u32) {
        for _ in 0..micros {
            let _ = settle(
                Settle::new(SettleLimit::constant::<1>(), &self.counter),
                || None::<()>,
            );
        }
    }

    /// MEASURE: four words, two microseconds apart.
    pub fn four(&mut self) -> [u32; 4] {
        let mut words = [0; 4];
        if let State::Running { open, .. } = &self.state {
            for word in &mut words {
                *word = self
                    .trng
                    .opened(open)
                    .read_crc_sync_data()
                    .sw_crc_random_data_sync();
                let _ = settle(Settle::new(READ_GAP_SETTLE, &self.counter), || None::<()>);
            }
        }
        words
    }

    /// MEASURE: the stop and the one set-up, by these cutoffs.
    pub fn again(&mut self, repetition: u32, adaptive: u32) {
        if let State::Running { open, .. } = core::mem::replace(&mut self.state, State::Stopped) {
            self.generator.stop(open);
        }
        let (Ok(repetition_cutoff), Ok(adaptive_cutoff)) =
            (U32::new(repetition), U32::new(adaptive))
        else {
            return;
        };
        let profile = Profile {
            repetition_cutoff,
            adaptive_cutoff,
            ..PROFILE
        };
        let open = self.generator.start(&profile);
        let last = self.counter.sample();
        self.state = State::Running { open, last };
    }

    /// `N` random bytes.
    pub fn random_bytes<const N: usize>(&mut self) -> Result<[u8; N], EntropyError> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    /// The generator's clock, sampling and health-test state. The words of a stopped one, whose
    /// clock is closed, are not read.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/hal/esp32s31/include/hal/rng_ll.h:163-178`
    /// (`rng_ll_enable`: clocks, reset, sampling and health-test configuration).
    pub fn status(&mut self) -> EntropyStatus {
        let State::Running { open, .. } = &self.state else {
            return EntropyStatus::Unclocked;
        };
        let clock = self.generator.clock.read_rng_ctrl();
        let trng = self.trng.opened(open);
        let conf = trng.read_conf();
        let debug = trng.read_debug_conf();
        if clock.lp_rng_clk_en() != ClockGate::Enabled || clock.lp_rng_rst_en() != Reset::Released {
            EntropyStatus::Unclocked
        } else if !(conf.sample_enable() && conf.noise_crc_en() && conf.random_output_mode()) {
            EntropyStatus::NotSampling
        } else if debug.health_test_bypass() != HealthTestBypass::NotBypassed
            || conf.noise_source_sel().get() == 0
        {
            EntropyStatus::Untested
        } else if trng.read_int_raw().error_int_raw() {
            EntropyStatus::Failed
        } else {
            EntropyStatus::Healthy
        }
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
        Ok(Self::taken(Shut::new(trng), generator).0)
    }
}
