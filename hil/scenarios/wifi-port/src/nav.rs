//! MEASURE (tasks/772, 17): what a station of ours says in its answer to a Trigger: the access point, a board, keeps the
//! last PPDU of HE TB that it received, by the levels at which it asks to hear the answer.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Cycle, HeGuard, Key, Measure, Probe, Probed, Protection, Rate, Reserves, SetRate,
};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, ear, keep};

pub(crate) const CASES: Group = Group::built(
    &[(AP, &["access-point", "he"]), ("b", &["he"])],
    &[Case {
        name: "headroom",
        within: Duration::from_secs(240),
        run: headroom,
    }],
)
.leasing(&NEEDS);

/// The levels asked for: -80, -50, -30 dBm, the most that the station has, and the second again.
const TARGETS: [u8; 5] = [30, 60, 80, 127, 60];

fn headroom(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asked, _] = STATIONS;
    let _open = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    ordinary(cx, (asked, AP), "open-1-to-the-ap")?;
    ordinary(cx, (AP, asked), "open-2-of-the-ap")?;
    ordinary(cx, (asked, AP), "open-3-to-the-ap")?;
    let _none = measured(cx, asked, Measure::Count(Some(Cycle::AID)))?;
    ordinary(cx, (asked, AP), "open-4-behind-the-identifier")?;
    let _sealed = crate::he::joined(cx, Protection::Sealed(Key::First), Reserves::Nothing)?;
    ordinary(cx, (asked, AP), "sealed-1-to-the-ap")?;
    let _none = measured(cx, asked, Measure::Count(Some(Cycle::AID)))?;
    let listening = ear::the_laptop_listens(cx, "headroom.pcap", CHANNEL)?;
    ordinary(cx, (asked, AP), "ordinary-before")?;
    for (row, target) in TARGETS.into_iter().enumerate() {
        let before = measured(cx, asked, Measure::Count(None))?;
        let cycle = Cycle {
            reserves: None,
            ended_by: None,
            trigger: Some(false),
            target,
            after_millis: 5,
            times: 50,
        };
        let went = cx.device(AP)?.call(
            Probe {
                frames: 0,
                measure: Some(Measure::Cycle(cycle)),
            },
            STEP,
        )?;
        let after = measured(cx, asked, Measure::Count(None))?;
        let mut last = Vec::new();
        for at in 0..14 {
            for half in measured(cx, AP, Measure::Heard(at))? {
                last.push(half);
            }
        }
        let mut formats = Vec::new();
        for at in 32..40 {
            formats.push(measured(cx, AP, Measure::Heard(at))?);
        }
        let hex: String = last
            .iter()
            .flat_map(|half| half.to_le_bytes())
            .map(|octet| format!("{octet:02x}"))
            .collect();
        keep(
            cx,
            asked,
            &format!("target-{row}-{target}"),
            &serde_json::json!({
                "went": format!("{went:?}"), "triggers_answers_nulls_withheld": [before, after],
                "formats": formats, "last_tb": hex,
            }),
        );
    }
    ordinary(cx, (asked, AP), "ordinary-behind")?;
    ear::heard(listening).map(|_| ())
}

/// The control: what the access point counts of 200 frames in HE SU.
fn ordinary(cx: &mut Cx<'_>, (asked, to): (&str, &str), name: &str) -> Result<(), Failure> {
    let rate = Rate::He {
        mcs: 0,
        guard: HeGuard::Ltf2xNs800,
    };
    let _set = cx.device(asked)?.call(SetRate { rate }, STEP)?;
    let _wrong = crate::he::at_a_rate(cx, (asked, to), name)?;
    let mut formats = Vec::new();
    for at in 32..40 {
        formats.push(measured(cx, AP, Measure::Heard(at))?);
    }
    keep(
        cx,
        asked,
        &format!("{name}-formats"),
        &serde_json::json!({ "formats": formats }),
    );
    Ok(())
}

fn measured(cx: &mut Cx<'_>, role: &str, measure: Measure) -> Result<[u16; 4], Failure> {
    let asked = Probe {
        frames: 0,
        measure: Some(measure),
    };
    match cx.device(role)?.call(asked, STEP)? {
        Probed::Counts(counts) => Ok(counts),
        other => Err(Failure::Fail(format!("{other:?}"))),
    }
}
