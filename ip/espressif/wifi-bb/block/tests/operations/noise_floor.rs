//! The measurement of the noise.

use oer_portable_machine_model::{JournalLog, OneBlock};

use super::on_journal::on_journal;

/// The floor is the field's, whatever stands in the word above it, by one read.
#[test]
fn the_noise_floor_is_read_of_its_field_alone() {
    for (word, dbm) in [(0xffff_fa00, -96), (0xa00, -96), (u32::MAX, 0)] {
        let mut log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::WIFI_BB));
        let level = on_journal(&mut log, word, |bb| bb.noise_floor.level());
        assert_eq!(level.dbm(), dbm, "{word:#x}");
        assert_eq!(log.accesses().len(), 1);
    }
}
