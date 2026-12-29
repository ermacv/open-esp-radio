//! The generator over host memory and a stepping clock.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_model::VirtualCounter;
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::ClockGate, instances, lp_peri_clkrst::LpPericlkrstRngInit,
};

use super::{
    Entropy, EntropyError, EntropyRegisters, EntropyStatus, PROFILE, READ_GAP, RngOpen, State,
};

/// A generator word whose bit 0, the health-error flag in the generator's
/// status word, is clear.
const HEALTHY: u32 = 0x0403_0200;

/// A generator word whose bit 0, the health-error flag in the generator's
/// status word, is set.
const FAILED: u32 = 0x0403_0201;

/// Host memory of `bytes` bytes, each word `fill`.
fn memory(bytes: usize, fill: u32) -> Vec<u32> {
    vec![fill; bytes.div_ceil(4)]
}

/// The words of the generator's clock as the bootstrap leaves them: open.
fn clocked() -> Vec<u32> {
    let mut words = memory(instances::lp_periclkrst::SIZE, 0);
    LpPericlkrstRngInit::host(&mut words)
        .expect("host memory holds the block")
        .modify_rng_ctrl(|w| {
            w.set_lp_rng_clk_en(ClockGate::Enabled);
        });
    words
}

/// Where the counter of a running generator's owner stood at its last read.
fn last<K: SettleCounter, P: Placement, Q: Placement>(
    entropy: &Entropy<K, P, Q>,
) -> Reading<K::Counter> {
    match entropy.state {
        State::Running { last, .. } => last,
        State::Stopped => panic!("the generator runs"),
    }
}

#[test]
fn every_read_keeps_the_gap_the_first_from_the_owner_s_making() {
    let mut trng = memory(instances::trng::SIZE, HEALTHY);
    let mut clock_words = clocked();
    let clock = VirtualCounter::new(100, 1);
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &clock,
    );
    let mut before = last(&entropy);
    for _ in 0..3 {
        assert_eq!(entropy.random(), Ok(HEALTHY));
        let read = last(&entropy);
        assert!(u64::from(read.since(before).count()) >= READ_GAP.as_micros());
        before = read;
    }
}

#[test]
fn bytes_come_four_from_each_word_little_endian() {
    let mut trng = memory(instances::trng::SIZE, HEALTHY);
    let mut clock_words = clocked();
    let clock = VirtualCounter::new(0, 1);
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &clock,
    );
    assert_eq!(entropy.random_bytes::<6>(), Ok([0, 2, 3, 4, 0, 2]));
}

#[test]
fn a_health_error_refuses_the_word_and_clears_the_bytes() {
    let mut trng = memory(instances::trng::SIZE, FAILED);
    let mut clock_words = clocked();
    let clock = VirtualCounter::new(0, 1);
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &clock,
    );
    assert_eq!(entropy.random(), Err(EntropyError::HealthTest));
    let mut bytes = [0xff; 6];
    assert_eq!(entropy.fill(&mut bytes), Err(EntropyError::HealthTest));
    assert_eq!(bytes, [0; 6], "no byte of a failing generator is left");
}

#[test]
fn a_read_keeps_the_gap_across_the_counter_s_wrap() {
    let mut trng = memory(instances::trng::SIZE, HEALTHY);
    let mut clock_words = clocked();
    let clock = VirtualCounter::new(u32::MAX - 1, 1);
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &clock,
    );
    entropy.random().expect("a healthy generator gives a word");
    let first = last(&entropy);
    entropy.random().expect("the second read keeps the gap");
    let second = last(&entropy);
    assert!(u64::from(second.since(first).count()) >= READ_GAP.as_micros());
    // A counter that wrapped round to the last read's sample reads "too
    // soon": the read waits one gap more, never less.
    clock.advance(Ticks::new(u32::MAX - 3));
    let before = clock.now();
    entropy.random().expect("a later read keeps the gap");
    assert!(u64::from(clock.now().since(before).count()) >= READ_GAP.as_micros());
}

#[test]
fn a_running_generator_is_healthy_only_without_a_health_error() {
    let mut trng = memory(instances::trng::SIZE, 0);
    let mut clock_words = clocked();
    let clock = VirtualCounter::new(0, 1);
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &clock,
    );
    assert!(
        !entropy.status().is_healthy(),
        "a stopped generator is not healthy"
    );
}

#[test]
fn a_read_sooner_than_the_gap_waits_it_out_and_a_later_one_does_not_wait() {
    /// A hundred cycles a microsecond, one cycle each sample: the gap is
    /// 200 samples, far more than a read takes.
    struct Fast(VirtualCounter);
    impl oer_portable_time_contracts_settle::SettleCounter for Fast {
        type Counter = Self;
        fn cycles(
            &self,
            limit: oer_portable_time_contracts_settle::SettleLimit,
        ) -> oer_portable_values_counter::Ticks<Self::Counter> {
            oer_portable_values_counter::Ticks::new(limit.micros() * 100)
        }
        fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
            oer_portable_values_counter::Reading::new(self.0.sample().count())
        }
    }
    let gap = u32::try_from(READ_GAP.as_micros() * 100).expect("a test gap fits");
    let mut trng = memory(instances::trng::SIZE, HEALTHY);
    let mut clock_words = clocked();
    let counter = Fast(VirtualCounter::new(1_000, 1));
    let mut entropy = Entropy::new(
        EntropyRegisters::host(&mut trng, &mut clock_words).expect("host memory holds the blocks"),
        &counter,
    );
    entropy.random().expect("a healthy generator gives a word");
    let first = last(&entropy);
    // Less than the gap passes before the next read.
    counter.0.advance(Ticks::new(gap / 4));
    entropy.random().expect("the second read waits out the gap");
    let second = last(&entropy);
    assert!(
        second.since(first) >= Ticks::new(gap),
        "the second read came {} cycles after the first",
        second.since(first).count()
    );
    // More than the gap passes: the next read does not wait.
    counter.0.advance(Ticks::new(gap * 5));
    let before = counter.0.now();
    entropy.random().expect("a later read does not wait");
    assert!(
        counter.0.now().since(before) <= Ticks::new(4),
        "a read after the gap took {} samples",
        counter.0.now().since(before).count()
    );
}

#[test]
fn the_generator_is_clocked_only_with_its_clock_enabled_and_its_reset_released() {
    use oer_soc_espressif_esp32s31_pac::dictionaries::Reset;
    for (gate, reset, is_clocked) in [
        (ClockGate::Enabled, Reset::Released, true),
        (ClockGate::Enabled, Reset::Asserted, false),
        (ClockGate::Disabled, Reset::Released, false),
    ] {
        let mut trng = memory(instances::trng::SIZE, 0);
        let mut clock_words = clocked();
        LpPericlkrstRngInit::host(&mut clock_words)
            .expect("host memory holds the block")
            .modify_rng_ctrl(|w| {
                w.set_lp_rng_clk_en(gate).set_lp_rng_rst_en(reset);
            });
        let counter = VirtualCounter::new(0, 1);
        let mut entropy = Entropy::new(
            EntropyRegisters::host(&mut trng, &mut clock_words)
                .expect("host memory holds the blocks"),
            &counter,
        );
        assert_eq!(
            entropy.status() != EntropyStatus::Unclocked,
            is_clocked,
            "{gate:?} {reset:?}"
        );
    }
}

mod restart;

#[test]
fn the_status_is_the_first_condition_that_does_not_hold() {
    use oer_soc_espressif_esp32s31_pac::trng::int_raw;
    use oer_soc_espressif_family_boot::drivers::entropy::Registers as _;
    for (raised, last) in [
        (0, EntropyStatus::Healthy),
        (u32::MAX, EntropyStatus::Failed),
    ] {
        let mut trng = memory(instances::trng::SIZE, 0);
        trng[int_raw::OFFSET / 4] = raised;
        let mut clock_words = clocked();
        let counter = VirtualCounter::new(0, 1);
        let mut entropy = Entropy::new(
            EntropyRegisters::host(&mut trng, &mut clock_words)
                .expect("host memory holds the blocks"),
            &counter,
        );
        entropy.generator.release_reset();
        assert_eq!(entropy.status(), EntropyStatus::NotSampling);
        let open = RngOpen(());
        entropy.generator.enable_sampling(&open);
        assert_eq!(entropy.status(), EntropyStatus::Untested);
        entropy.generator.configure_noise(&open, &PROFILE);
        entropy
            .generator
            .configure_health_test(&open, PROFILE.startup_samples);
        assert_eq!(entropy.status(), last);
    }
}
