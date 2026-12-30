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

const TIMES: u8 = 100;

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
    for (name, install, aid) in [
        ("no-association", None, Cycle::AID),
        ("ours", Some(Cycle::AID), Cycle::AID),
        ("another-s", None, Cycle::AID + 1),
        ("ours-again", None, Cycle::AID),
    ] {
        let before = count(cx, install)?;
        let cycle = Cycle {
            reserves: None,
            ended_by: None,
            announces: Some(aid),
            trigger: None,
            after_millis: 0,
            times: TIMES,
        };
        let went = cx.device(speaks)?.call(cycles(cycle), STEP)?;
        std::thread::sleep(Duration::from_millis(100));
        let after = count(cx, None)?;
        keep(
            cx,
            asks,
            name,
            &serde_json::json!({ "went": format!("{went:?}"), "triggers_reports_timeouts_errors": [before, after] }),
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
