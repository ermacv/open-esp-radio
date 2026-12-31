//! MEASURE (tasks/772, 17): what a station of ours says in its answer to a Trigger: the access point, a board, keeps the
//! last PPDU of HE TB that it received, by the levels at which it asks to hear the answer.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Cycle, Join, Measure, Probe, Probed, Protection, Reserves, Traffic,
};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, boot, ear, join, keep, start, start_bss};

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
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, asked)?.station;
    start_bss(cx, AP, Protection::Open)?;
    for (role, peer) in [(AP, own), (asked, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let _none = measured(cx, asked, Measure::Count(Some(Cycle::AID)))?;
    let listening = ear::the_laptop_listens(cx, "headroom.pcap", CHANNEL)?;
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
    ear::heard(listening).map(|_| ())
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
