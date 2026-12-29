//! What is judged of the start behind an end.

use oer_protocols_hil_protocol::{ResetReason, Stood};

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
        end: evidence::End::Restart,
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

/// The chain is told from the function that trapped to the interrupt's entry, and leads through the
/// engine and the level's task.
#[test]
fn a_chain_of_the_level_passes_whole_and_in_its_order_alone() {
    let lines = [
        "called from 0x1: runtime oer_hil_probes_esp32s31_port::ends::trap_in_the_level+0xa",
        "called from 0x2: runtime oer_hil_probes_esp32s31_port::ends::took_a_frame+0x4",
        "called from 0x3: runtime oer_protocols_ieee80211_core_datapath::engine::turn+0x20",
        "called from 0x4: runtime oer_soc_espressif_family_platform_executor::level::poll+0x8",
        "called from 0x5: runtime _runtime_isr_h0_l20+0xdc",
        "the chain is whole",
    ]
    .map(str::to_owned);
    let unlike = |whole, lines: Vec<String>| unlike_the_level(Some(&CrashChain { whole, lines }));
    assert_eq!(unlike(true, lines.to_vec()), None);
    assert!(unlike(false, lines.to_vec()).is_some());
    let mut turned = lines.to_vec();
    turned.swap(1, 2);
    assert!(unlike(true, turned).is_some());
    for left_out in 0..5 {
        let mut fewer = lines.to_vec();
        fewer.remove(left_out);
        assert!(unlike(true, fewer).is_some(), "without {}", lines[left_out]);
    }
    assert!(unlike_the_level(None).is_some());
}
