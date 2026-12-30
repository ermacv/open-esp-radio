use super::{reunite, split};
use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked::{parts, reference};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

/// The split and its reunion, twice round: the parts and the share of the reference that come back are
/// what a split takes.
#[test]
fn a_split_reunites_into_what_a_split_takes() {
    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let mut whole = (parts(&log), reference(&log));
    for _ in 0..2 {
        whole = reunite(split(whole.0, whole.1));
    }
    let _whole = whole;
    assert!(log.accesses().is_empty());
}
