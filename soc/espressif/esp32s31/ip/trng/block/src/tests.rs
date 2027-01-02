//! The generator's start and stop over the register journal: the order of its
//! reset's two writes, its word as the start leaves it, and the atoms of each.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, Shut, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, Probe};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::Reset, instances, lp_peri_clkrst::LpPericlkrstRngInit, trng,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::{Generator, PROFILE, RngOpen};

type Log = JournalLog<FromFacts>;
/// The generator over a journal.
type Hosted<'a> =
    Generator<Hooked<'a, Log, instances::Trng>, Hooked<'a, Log, instances::LpPericlkrst>>;

#[test]
fn the_entropy_start_asserts_then_releases_the_generator_s_reset() {
    for fill in [0, u32::MAX] {
        let log = JournalLog::new(FromFacts);
        log.fill(fill);
        {
            let mut generator = crate::Generator::new(
                Shut::new(trng::trng_divide(Block::hooked_at(&log, instances::Trng)).0),
                LpPericlkrstRngInit::new(Block::hooked_at(&log, instances::LpPericlkrst)),
            );
            generator.start(&crate::Profile {
                noise_source: U32::constant::<1>(),
                noise_position: U32::constant::<2>(),
                repetition_cutoff: U32::constant::<3>(),
                adaptive_cutoff: U32::constant::<4>(),
                startup_samples: 5,
            });
        }
        let resets: Vec<Reset> = log
            .writes_of(|at| {
                LpPericlkrstRngInit::<Hooked<'_, Probe, instances::LpPericlkrst>>::new(
                    Block::hooked(at),
                )
                .read_rng_ctrl()
                .lp_rng_rst_en()
            })
            .into_iter()
            .map(|(_, reset)| reset)
            .collect();
        assert_eq!(
            resets.last_chunk::<2>(),
            Some(&[Reset::Asserted, Reset::Released]),
            "{fill:#x}"
        );
        // The health tests run: the TRNG's debug word as the start left it.
        let (trng, _) = trng::trng_divide(Block::hooked_at(&log, instances::Trng));
        assert_eq!(
            trng.read_debug_conf().health_test_bypass(),
            trng::debug_conf::HealthTestBypass::NotBypassed,
            "{fill:#x}"
        );
    }
}

/// The start and the stop against the atoms that each is made of. The stop ends the tests before it
/// takes what feeds them, and the bus clock, by which the other words are reached, last.
#[test]
fn the_generator_starts_behind_its_reset_and_its_stop_closes_the_bus_clock_last() {
    let made = |step: fn(&mut Hosted<'_>)| {
        let log = JournalLog::new(FromFacts);
        let clock = LpPericlkrstRngInit::new(Block::hooked_at(&log, instances::LpPericlkrst));
        let (init, _) = trng::trng_divide(Block::hooked_at(&log, instances::Trng));
        step(&mut Generator::new(Shut::new(init), clock));
        let stores = log.accesses().into_iter();
        stores
            .filter(|access| access.direction == Direction::Write)
            .collect::<Vec<_>>()
    };
    let started = made(|generator| {
        let open = generator.open_bus_clock();
        generator.open_clock(&open);
        generator.assert_reset();
        generator.release_reset();
        generator.configure_noise(&open, &PROFILE);
        generator.configure_health_test(&open, PROFILE.startup_samples);
        generator.enable_sampling(&open);
        generator.start_health_test(&open);
    });
    assert_eq!(
        made(|generator| {
            let _: RngOpen = generator.start(&PROFILE);
        }),
        started
    );
    let stopped = made(|generator| {
        let open = RngOpen(());
        generator.end_health_tests(&open);
        generator.disable_sampling(&open);
        generator.close_clock(&open);
        generator.close_bus_clock();
    });
    assert_eq!(made(|generator| generator.stop(&RngOpen(()))), stopped);
}
