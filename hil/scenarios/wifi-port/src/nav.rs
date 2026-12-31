//! MEASURE (tasks/763, R8): whether the MAC keeps two NAVs. `c` speaks as a stranger and as `b`'s access point: an RTS
//! that nobody answers, or that `ap` answers, and a Trigger with carrier sense behind it. `b`'s MAC counts.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Cycle, Join, Measure, Probe, Probed, Protection, Reserves, Traffic,
};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, boot, ear, join, keep, start};

pub(crate) const CASES: Group = Group::built(
    &[(AP, &["he"]), ("b", &["he"]), ("c", &["he"])],
    &[Case {
        name: "two-navs",
        within: Duration::from_secs(420),
        run: two_navs,
    }],
)
.leasing(&NEEDS);

const TIMES: u8 = 50;

fn two_navs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    // MEASURE (tasks/772, 7): NDP Announcements with no NDP behind them, from `c` to `b`.
    let [asks, speaks] = STATIONS;
    boot(cx)?;
    let asked = start(cx, asks)?.station;
    let _speaker = start(cx, speaks)?;
    for (role, peer) in [(asks, Cycle::AP), (speaks, asked)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let listening = ear::the_laptop_listens(cx, "announcements.pcap", CHANNEL)?;
    for (name, install, how) in [
        ("announced-alone", Some(Cycle::AID), 0),
        ("whole", None, 3),
        ("nothing", None, 4),
        ("nothing-as-an-aggregate", None, 5),
        ("whole-again", None, 3),
        ("nothing-again", None, 4),
    ] {
        let before = count(cx, install)?;
        let cycle = Cycle {
            reserves: None,
            ended_by: None,
            announces: Some(Cycle::AID),
            trigger: None,
            after_millis: how,
            times: TIMES,
        };
        let went = cx.device(speaks)?.call(cycles(cycle), STEP)?;
        std::thread::sleep(Duration::from_millis(100));
        let after = count(cx, None)?;
        keep(
            cx,
            asks,
            name,
            &serde_json::json!({ "delivered_unanswered_unsent_all": format!("{went:?}"), "detected_reports_timeouts_errors": [before, after] }),
        );
    }
    ear::heard(listening).map(|_| ())
}

const fn cycles(cycle: Cycle) -> Probe {
    Probe {
        frames: 0,
        measure: Some(Measure::Cycle(cycle)),
    }
}

fn count(cx: &mut Cx<'_>, install: Option<u16>) -> Result<[u16; 4], Failure> {
    let [asks, _] = STATIONS;
    let asked = Probe {
        frames: 0,
        measure: Some(Measure::Count(install)),
    };
    match cx.device(asks)?.call(asked, STEP)? {
        Probed::Counts(counts) => Ok(counts),
        other => Err(Failure::Fail(format!("{other:?}"))),
    }
}
