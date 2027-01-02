//! The initialization against its two parts, in their order, over the register journal.

use oer_portable_machine_mmio::{Block, hook::HookedPlaces};
use oer_portable_machine_model::JournalLog;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts>;

fn soc(log: &Log) -> Soc<HookedPlaces<'_, Log>> {
    Soc::new(
        LpApmFilter::new(Block::hooked(log)),
        HpApmFilter::new(Block::hooked(log)),
        HpMemApmFilter::new(Block::hooked(log)),
        CoreControlRegisters::hooked(log),
    )
}

/// The harts first: nothing is opened while one of them may run.
#[test]
fn the_harts_are_held_before_the_filters_open() {
    for fill in [0, u32::MAX] {
        let (ours, expected) = (Log::new(FromFacts), Log::new(FromFacts));
        ours.fill(fill);
        expected.fill(fill);
        soc(&ours).initialize();
        let mut parts = soc(&expected);
        parts.cores.contain_secondaries();
        parts.open_filters();
        assert!(!expected.entries().is_empty());
        assert_eq!(ours.entries(), expected.entries(), "{fill:#x}");
    }
}
