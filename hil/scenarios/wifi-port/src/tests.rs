//! What is judged of the start behind an end.

use oer_protocols_hil_protocol::base::{ResetReason, Stood};

use super::*;

const COLD: Started = Started {
    modem_conf: 0x25,
    clk_conf1: Some(0),
};

fn restarted() -> BootEvidence {
    BootEvidence {
        reset_reason: ResetReason::Software,
        raw_reset_reason: SOFTWARE,
        raw_reset_reason_hart1: SOFTWARE,
        stood: [Stood::Untold; 2],
        end: base::End::Restart,
        starts: 1,
    }
}

#[test]
fn a_start_behind_an_end_is_judged_by_each_of_its_signs() {
    assert_eq!(unlike(Ends::Restart, COLD, &restarted(), COLD), None);
    // Another end than the one asked for.
    assert!(unlike(Ends::Trapped, COLD, &restarted(), COLD).is_some());
    let watchdog = BootEvidence {
        raw_reset_reason: 0x10,
        ..restarted()
    };
    assert!(unlike(Ends::Restart, COLD, &watchdog, COLD).is_some());
    // A start between that nobody heard.
    let later = BootEvidence {
        starts: 2,
        ..restarted()
    };
    assert!(unlike(Ends::Restart, COLD, &later, COLD).is_some());
    // The modem that runs on: its source at the PLL, or a gate open.
    for found in [
        Started {
            modem_conf: 0x1d,
            ..COLD
        },
        Started {
            clk_conf1: Some(0x38_e7ff),
            ..COLD
        },
    ] {
        assert!(unlike(Ends::Restart, COLD, &restarted(), found).is_some());
    }
}
