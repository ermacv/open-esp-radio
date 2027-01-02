#![no_std]
#![forbid(unsafe_code)]

//! Entropy from the true random number generator: the program's owner of it ([`Entropy`]), which has it run for the time
//! of a draw alone.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{Placement, StandsOn};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_ip_trng_block::{
    Clock, PROFILE, RngClockPlacement, RngOpen, TrngPlacement,
};

/// The generator, as the split of the chip gives it: what an [`Entropy`] is made of.
pub use oer_soc_espressif_esp32s31_ip_trng_block::EntropyRegisters;

#[cfg(test)]
mod tests;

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
    P: Placement + StandsOn<Clock, RngOpen>,
{
    registers: &'e mut EntropyRegisters<P, Q>,
    counter: &'e K,
    open: RngOpen,
}

impl<'e, K: SettleCounter, P, Q: Placement> Running<'e, K, P, Q>
where
    P: Placement + StandsOn<Clock, RngOpen>,
{
    fn begins(registers: &'e mut EntropyRegisters<P, Q>, counter: &'e K) -> Self {
        let open = registers.start(&PROFILE);
        let running = Self {
            registers,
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
        let word = self.registers.word(&self.open);
        self.waits(READ_GAP_SETTLE);
        word
    }

    /// Whether a health test failed since the start.
    fn failed(&mut self) -> bool {
        self.registers.failed(&self.open)
    }
}

impl<K: SettleCounter, P, Q: Placement> Drop for Running<'_, K, P, Q>
where
    P: Placement + StandsOn<Clock, RngOpen>,
{
    fn drop(&mut self) {
        self.registers.stop(&self.open);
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

impl<K: SettleCounter, P: Placement + StandsOn<Clock, RngOpen>, Q: Placement> Entropy<K, P, Q> {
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
        let mut running = Running::begins(&mut self.registers, &self.counter);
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
