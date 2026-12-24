use std::vec::Vec;

use oer_portable_records_diagnostics::note::Topic;

use super::*;

/// An interrupt that stopped the hart, and one that did not.
fn interrupts() -> [Observed; 2] {
    let stopped = interrupt();
    [
        stopped,
        Observed {
            stopped: false,
            ..stopped
        },
    ]
}

fn interrupt() -> Observed {
    Observed {
        stopped: true,
        mtvec: 0x4000_0003,
        mtvt: 0x4000_0400,
        pending: [1, 0, 0, 0, 0, 1 << 31],
        line: Some(LineView {
            vector: 23,
            slot: 0x4000_1234,
            state: 0x0201,
            routed: [0, 1 << 4, 0, 0, 0, 0],
        }),
    }
}

fn exception() -> Observed {
    Observed {
        stopped: true,
        mtvec: 0x4000_0003,
        mtvt: 0x4000_0400,
        pending: [0, 0, 1 << 7, 0, 0, 0],
        line: None,
    }
}

/// The notes a whole report of `observed` emits.
fn reported(observed: &Observed) -> Vec<&'static str> {
    let mut notes = Vec::new();
    report(7, 0x5013_1378, observed, |note| {
        notes.push(match note.topic {
            Topic::FatalTrapVectors => {
                assert_eq!(note.words().get(..2), Some(&[7, 0x5013_1378][..]));
                "vectors"
            }
            Topic::FatalIrqVector => "vector",
            Topic::FatalIrqPending => "pending",
            Topic::FatalIrqRouted => "routed",
            _ => "other",
        });
        Ok(())
    })
    .unwrap();
    notes
}

#[test]
fn the_observations_survive_their_octets_unchanged() {
    for observed in interrupts().into_iter().chain([exception()]) {
        let payload = observed.payload();
        assert_eq!(Observed::of(bytemuck::bytes_of(&payload)), Some(observed));
    }
}

#[test]
fn an_interrupt_under_the_stop_reports_its_line_pending_and_routes() {
    assert_eq!(
        reported(&interrupt()),
        ["vectors", "vector", "pending", "routed"]
    );
}

#[test]
fn routes_read_without_the_stop_are_not_reported() {
    assert_eq!(reported(&interrupts()[1]), ["vectors", "vector", "pending"]);
}

#[test]
fn an_exception_names_no_line_and_reports_its_vector_registers_and_pending_sources() {
    assert_eq!(reported(&exception()), ["vectors", "pending"]);
}

#[test]
fn a_refused_note_ends_the_report() {
    for refused in 0..4 {
        let mut count = 0;
        let report = report(7, 0, &interrupt(), |_| {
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
    let mut flags = interrupt().payload();
    flags.flags |= 1 << 7;
    assert_eq!(Observed::of(bytemuck::bytes_of(&flags)), None);
}
