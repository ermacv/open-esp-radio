//! The entropy source's start over the register journal: the order of its
//! reset's two writes and the generator's word as the start leaves it.

use std::vec::Vec;

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::instances;

#[test]
fn the_entropy_start_asserts_then_releases_the_generator_s_reset() {
    use oer_portable_machine_mmio::{Block, Shut, hook::Hooked};
    use oer_portable_machine_model::{JournalLog, Probe};
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::Reset, lp_peri_clkrst::LpPericlkrstRngInit,
    };
    use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
    use oer_soc_espressif_family_boot::drivers::entropy;

    for fill in [0, u32::MAX] {
        let log = JournalLog::new(FromFacts);
        log.fill(fill);
        {
            let mut generator = crate::peripherals::entropy::Generator::new(
                Shut::new(
                    oer_soc_espressif_esp32s31_pac::trng::trng_divide(Block::hooked_at(
                        &log,
                        instances::Trng,
                    ))
                    .0,
                ),
                LpPericlkrstRngInit::new(Block::hooked_at(&log, instances::LpPericlkrst)),
            );
            drop(entropy::start(
                &mut generator,
                &entropy::Profile {
                    noise_source: U32::constant::<1>(),
                    noise_position: U32::constant::<2>(),
                    repetition_cutoff: U32::constant::<3>(),
                    adaptive_cutoff: U32::constant::<4>(),
                    startup_samples: 5,
                },
            ));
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
        let (trng, _) = oer_soc_espressif_esp32s31_pac::trng::trng_divide(Block::hooked_at(
            &log,
            instances::Trng,
        ));
        assert_eq!(
            trng.read_debug_conf().health_test_bypass(),
            oer_soc_espressif_esp32s31_pac::trng::debug_conf::HealthTestBypass::NotBypassed,
            "{fill:#x}"
        );
    }
}
