//! What this crate's own tests make of the radio's clocks over a journal.

use crate::radio::{
    clocks::RadioClocks,
    hooked::{parts, reference},
};
use oer_portable_machine_model::{Answers, JournalLog, JournalPlaces};

/// A journal of a test's length and after, for what is not read by its accesses.
pub(crate) fn kept_log()
-> &'static JournalLog<oer_soc_espressif_esp32s31_testing_models::facts::FromFacts> {
    std::boxed::Box::leak(std::boxed::Box::new(JournalLog::new(
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    )))
}

/// The radio's clocks over `log`, nothing held.
pub(crate) fn clocks<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> RadioClocks<JournalPlaces<'_, A, M>> {
    RadioClocks::new(parts(log).radio_clocks, reference(log))
}
