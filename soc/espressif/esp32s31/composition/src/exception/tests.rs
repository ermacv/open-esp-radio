use std::vec::Vec;

use oer_portable_records_diagnostics::note::Topic;

use super::*;

const OBSERVED: Observed = Observed {
    stopped: true,
    mtvec: 0x4000_0003,
    mtvt: 0x4000_0400,
    pending: [1, 0, 1 << 7, 0, 0, 1 << 31],
};

#[test]
fn the_observations_survive_their_octets_unchanged() {
    for stopped in [true, false] {
        let observed = Observed {
            stopped,
            ..OBSERVED
        };
        let payload = observed.payload();
        assert_eq!(Observed::of(bytemuck::bytes_of(&payload)), Some(observed));
    }
}

#[test]
fn a_report_names_its_trap_with_the_vector_registers_and_then_the_pending_sources() {
    let mut notes = Vec::new();
    report(7, 0x5013_1378, &OBSERVED, |note| {
        notes.push((note.topic, note.words().to_vec()));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        notes,
        [
            (
                Topic::FatalTrapVectors,
                Vec::from([7, 0x5013_1378, OBSERVED.mtvec, OBSERVED.mtvt])
            ),
            (Topic::FatalIrqPending, Vec::from(OBSERVED.pending)),
        ]
    );
}

#[test]
fn a_refused_note_ends_the_report() {
    for refused in 0..2 {
        let mut count = 0;
        let report = report(7, 0, &OBSERVED, |_| {
            let accept = count != refused;
            count += 1;
            if accept { Ok(()) } else { Err(Refused) }
        });
        assert_eq!((report, count), (Err(Refused), refused + 1));
    }
}

#[test]
fn octets_of_another_length_or_with_unknown_flags_are_no_observations() {
    assert_eq!(Observed::of(&0x1234_u32.to_le_bytes()), None);
    let mut flags = OBSERVED.payload();
    flags.flags |= 1 << 1;
    assert_eq!(Observed::of(bytemuck::bytes_of(&flags)), None);
}
