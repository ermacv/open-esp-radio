//! Entropy from the true random number generator, which stage two only
//! reads.

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, Unsettled, settle};
use oer_portable_time_values::Duration;
use oer_portable_values_counter::Reading;

use oer_soc_espressif_esp32s31_pac::{
    instances, lp_peri_clkrst::LpPericlkrstRngInit, ownership::EntropyPeripherals, trng::Trng,
};

pub mod measure;
#[cfg(test)]
mod tests;

/// Where the device's TRNG block lies.
pub type TrngPlacement = At<instances::Trng>;

/// Where the device's `RNG_CTRL` word lies.
pub type RngClockPlacement = At<instances::LpPericlkrst>;

/// The true random number generator's output and status, and its clock
/// and reset word, which stage two only reads: the bootstrap enabled the
/// generator ([`crate::system::boot::Soc`]).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct EntropyRegisters<P: Placement = TrngPlacement, Q: Placement = RngClockPlacement> {
    trng: Trng<P>,
    clock: LpPericlkrstRngInit<Q>,
    /// MEASURE
    init: Option<oer_soc_espressif_esp32s31_pac::trng::TrngInit<P>>,
}

impl EntropyRegisters {
    /// Own the root's entropy partition and the generator's clock word of
    /// its SoC partition.
    pub(crate) fn new(
        peripherals: EntropyPeripherals,
        clock: LpPericlkrstRngInit,
        init: oer_soc_espressif_esp32s31_pac::trng::TrngInit,
    ) -> Self {
        Self {
            trng: peripherals.trng,
            clock,
            init: Some(init),
        }
    }
}

/// The generator's state as its owner reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntropyStatus {
    /// The generator's clock runs and its reset is released.
    pub clocked: bool,
    /// Sampling and the output conditioner are on.
    pub sampling: bool,
    /// Health tests run on a selected noise source.
    pub health_tested: bool,
    /// A startup or continuous health test failed.
    pub health_error: bool,
}

impl EntropyStatus {
    /// Every condition of a working source holds.
    pub const fn is_healthy(self) -> bool {
        self.clocked && self.sampling && self.health_tested && !self.health_error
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

/// Why the generator gave no word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntropyError {
    /// A startup or continuous health test failed: the generator's raw
    /// health-error flag is set.
    HealthTest,
}

/// Owns the true random number generator's output for the image's lifetime.
///
/// This owner only reads the generator, spacing reads by [`READ_GAP`] with
/// a named settle, and checks the health-error flag after every read;
/// [`Entropy::status`] tells whether it runs. The counter's sample at the
/// last read lives here, not in a global: over a hart's own counter, whose
/// readings do not leave their hart, the owner stays on its hart too.
pub struct Entropy<K: SettleCounter, P: Placement = TrngPlacement, Q: Placement = RngClockPlacement>
{
    registers: EntropyRegisters<P, Q>,
    counter: K,
    /// Where the counter stood at the last read. A gap longer than the
    /// counter's wrap can only read "too soon", so a read never comes
    /// before its gap and waits at most one more [`READ_GAP`].
    last: Option<Reading<K::Counter>>,
}

impl<K: SettleCounter, P: Placement, Q: Placement> Entropy<K, P, Q> {
    /// Own the generator, spacing reads on `counter`.
    pub const fn new(registers: EntropyRegisters<P, Q>, counter: K) -> Self {
        Self {
            registers,
            counter,
            last: None,
        }
    }

    /// One random word, at least [`READ_GAP`] after the previous read.
    ///
    /// A named settle of at most [`READ_GAP`] waits out the gap. The word
    /// is returned only when the health-error flag, read after it, is
    /// clear. Stage two has no writer of the flag, so once set every later
    /// read fails too.
    pub fn random(&mut self) -> Result<u32, EntropyError> {
        if let Some(last) = self.last {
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
        let word = self
            .registers
            .trng
            .read_crc_sync_data()
            .sw_crc_random_data_sync();
        self.last = Some(self.counter.sample());
        if self.registers.trng.read_int_raw().error_int_raw() {
            return Err(EntropyError::HealthTest);
        }
        Ok(word)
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
        #[expect(
            clippy::disallowed_methods,
            reason = "the small peripherals as units remove it: the chunk is the constant 4"
        )]
        for chunk in bytes.chunks_mut(4) {
            let word = self.random()?.to_le_bytes();
            for (byte, random) in chunk.iter_mut().zip(word) {
                *byte = random;
            }
        }
        Ok(())
    }

    /// `N` random bytes.
    pub fn random_bytes<const N: usize>(&mut self) -> Result<[u8; N], EntropyError> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    /// The generator's clock, sampling and health-test state.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/hal/esp32s31/include/hal/rng_ll.h:163-178`
    /// (`rng_ll_enable`: clocks, reset, sampling and health-test configuration).
    pub fn status(&self) -> EntropyStatus {
        let clock = self.registers.clock.read_rng_ctrl();
        let conf = self.registers.trng.read_conf();
        let debug = self.registers.trng.read_debug_conf();
        EntropyStatus {
            clocked: clock.lp_rng_clk_en()
                == oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
                && clock.lp_rng_rst_en()
                    == oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Released,
            sampling: conf.sample_enable() && conf.noise_crc_en() && conf.random_output_mode(),
            health_tested: debug.health_test_bypass()
                == oer_soc_espressif_esp32s31_pac::trng::debug_conf::HealthTestBypass::NotBypassed
                && conf.noise_source_sel().get() != 0,
            health_error: self.registers.trng.read_int_raw().error_int_raw(),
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
        Ok(Self {
            trng: oer_soc_espressif_esp32s31_pac::trng::trng_host(trng)?.1,
            clock: LpPericlkrstRngInit::host(clock)?,
            init: None,
        })
    }
}
