//! The entropy source's start over the register journal: the order of its
//! reset's two writes and the generator's word as the start leaves it.

use std::{vec, vec::Vec};

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::instances;

fn memory(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

#[test]
fn the_entropy_start_asserts_then_releases_the_generator_s_reset() {
    use oer_portable_machine_mmio::Block;
    use oer_portable_machine_model::{AsWritten, Direction, JournalLog};
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::Reset, hp_apm::HpApmFilter, hp_mem_apm::HpMemApmFilter, lp_apm::LpApmFilter,
        lp_peri_clkrst::LpPericlkrstRngInit,
    };
    use oer_soc_espressif_family_boot::drivers::entropy;

    use oer_soc_espressif_esp32s31_testing_models::regions;

    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(AsWritten);
        let lp_apm = log.block(regions::lp_apm::REGION, fill);
        let hp_apm = log.block(regions::hp_apm::REGION, fill);
        let hp_mem_apm = log.block(regions::hp_mem_apm::REGION, fill);
        let trng = log.block(regions::trng::REGION, fill);
        let rng_clock = log.block(regions::lp_periclkrst::REGION, fill);
        {
            let mut soc = super::Soc::parts(
                LpApmFilter::new(Block::hooked(&log, lp_apm).expect("the memory holds it")),
                HpApmFilter::new(Block::hooked(&log, hp_apm).expect("the memory holds it")),
                HpMemApmFilter::new(Block::hooked(&log, hp_mem_apm).expect("the memory holds it")),
                oer_soc_espressif_esp32s31_pac::trng::trng_divide(
                    Block::hooked(&log, trng).expect("the memory holds it"),
                )
                .0,
                LpPericlkrstRngInit::new(
                    Block::hooked(&log, rng_clock).expect("the memory holds it"),
                ),
            );
            entropy::start(
                &mut soc,
                &entropy::Profile {
                    noise_source: U32::constant::<1>(),
                    noise_position: U32::constant::<2>(),
                    repetition_cutoff: U32::constant::<3>(),
                    adaptive_cutoff: U32::constant::<4>(),
                    startup_samples: 5,
                },
            );
        }
        // Each write to the clock block, its reset field read by the PAC
        // from a copy of the block holding the written word alone.
        let resets: Vec<Reset> = log
            .accesses()
            .into_iter()
            .filter(|access| {
                access.region == regions::lp_periclkrst::REGION
                    && access.direction == Direction::Write
            })
            .map(|access| {
                let mut words = memory(instances::lp_periclkrst::SIZE, fill);
                words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
                LpPericlkrstRngInit::host(&mut words)
                    .expect("host memory holds it")
                    .read_rng_ctrl()
                    .lp_rng_rst_en()
            })
            .collect();
        assert_eq!(
            resets.last_chunk::<2>(),
            Some(&[Reset::Asserted, Reset::Released]),
            "{fill:#x}"
        );
        // The health tests run: the TRNG's debug word as the start left it.
        let mut trng_words = memory(instances::trng::SIZE, fill);
        for access in log.accesses() {
            if access.region == regions::trng::REGION && access.direction == Direction::Write {
                trng_words[usize::try_from(access.offset.get() / 4).unwrap()] = access.value;
            }
        }
        let (trng, _) = oer_soc_espressif_esp32s31_pac::trng::trng_host(&mut trng_words)
            .expect("host memory holds it");
        assert_eq!(
            trng.read_debug_conf().health_test_bypass(),
            oer_soc_espressif_esp32s31_pac::trng::debug_conf::HealthTestBypass::NotBypassed,
            "{fill:#x}"
        );
    }
}
