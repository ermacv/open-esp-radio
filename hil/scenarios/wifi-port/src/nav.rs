//! MEASURE (tasks/763, R8): whether the MAC keeps two NAVs. `c` speaks as a stranger and as `b`'s access point: an RTS
//! that nobody answers, or that `ap` answers, and a Trigger with carrier sense behind it. `b`'s MAC counts.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Cycle, Join, Measure, Move, Moved, Probe, Probed, Protection, Reserves, Stay, Traffic,
    Who::{self, Ap, Stranger, Third},
    Width,
};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, boot, check, ear, join, keep, start};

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

/// A row: the reservations of `c`, one behind the other for as long as the row lasts; the CF-End that `ap` sends ahead
/// of each of its Triggers; and whether these ask for carrier sense.
type Row = (&'static str, Option<(Who, Who, bool)>, Option<Who>, bool);

const STRANGE: Option<(Who, Who, bool)> = Some((Stranger, Third, false));
const OURS: Option<(Who, Who, bool)> = Some((Ap, Third, false));

const ROWS: [Row; 11] = [
    ("none", None, None, true),
    ("stranger", STRANGE, None, true),
    ("ap", OURS, None, true),
    ("stranger-no-sense", STRANGE, None, false),
    ("stranger-ended-by-ap", STRANGE, Some(Ap), true),
    ("stranger-ended-by-it", STRANGE, Some(Stranger), true),
    ("ap-ended-by-stranger", OURS, Some(Stranger), true),
    ("ap-ended-by-it", OURS, Some(Ap), true),
    ("again-none", None, None, true),
    ("again-stranger", STRANGE, None, true),
    ("again-ap", OURS, None, true),
];

const OWN: [Row; 5] = [
    ("own-none", None, None, true),
    ("own-stranger", STRANGE, None, true),
    ("own-ap", OURS, None, true),
    ("own-again-stranger", STRANGE, None, true),
    ("own-again-ap", OURS, None, true),
];

const WIDE: [Row; 5] = [
    ("40-none", None, None, true),
    ("40-primary", STRANGE, None, true),
    ("40-both", Some((Stranger, Third, true)), None, true),
    ("40-both-ap", Some((Ap, Third, true)), None, true),
    ("40-again-none", None, None, true),
];

fn two_navs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    meet(cx, Width::Mhz20)?;
    rows(cx, "own-frames.pcap", &OWN, STATIONS[0])?;
    rows(cx, "two-navs.pcap", &ROWS, AP)?;
    meet(cx, Width::Mhz40)?;
    rows(cx, "two-navs-40.pcap", &WIDE, AP)
}

/// Every board afresh, on its channel, linked. One that moves behind its link is silent until it hears its access point.
fn meet(cx: &mut Cx<'_>, width: Width) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    boot(cx)?;
    let third = start(cx, AP)?.station;
    let _asked = start(cx, asks)?;
    let _speaker = start(cx, speaks)?;
    if width == Width::Mhz40 {
        for role in [AP, asks, speaks] {
            let wide = Move {
                to: CHANNEL.primary(),
                width,
                stay: Stay::Home,
            };
            let moved = cx.device(role)?.call(wide, STEP)?;
            check(
                matches!(moved, Moved::Moved { .. }),
                format!("{role}: {moved:?}"),
            )?;
        }
    }
    // Nobody is the network's access point; the third board is a station of it, and the speaker knows its address.
    for (role, peer) in [(AP, Cycle::AP), (asks, Cycle::AP), (speaks, third)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let first = count(cx, Some(Cycle::AID))?;
    keep(cx, asks, "installed", &first);
    Ok(())
}

const fn cycles(cycle: Cycle) -> Probe {
    Probe {
        frames: 0,
        measure: Some(Measure::Cycle(cycle)),
    }
}

/// `sends` sends the Triggers. Those of the station that is asked are its own frames, and wait for either of its NAVs.
fn rows(cx: &mut Cx<'_>, file: &str, rows: &[Row], sends: &str) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let listening = ear::the_laptop_listens(cx, file, CHANNEL)?;
    for &(name, reserves, ended_by, sense) in rows {
        let reserved = match reserves {
            Some(_) => {
                let cycle = Cycle {
                    reserves,
                    ended_by: None,
                    trigger: None,
                    after_millis: 0,
                    times: TIMES,
                };
                Some(cx.device(speaks)?.post(cycles(cycle))?)
            }
            None => None,
        };
        std::thread::sleep(Duration::from_millis(100));
        let before = count(cx, None)?;
        let cycle = Cycle {
            reserves: None,
            ended_by,
            trigger: Some(sense),
            after_millis: 2,
            times: TIMES,
        };
        let went = cx.device(sends)?.call(cycles(cycle), STEP)?;
        let after = count(cx, None)?;
        let reserved = match reserved {
            Some(posted) => Some(cx.device(speaks)?.wait(posted, STEP)?),
            None => None,
        };
        let [taken, answers, nulls, withheld] =
            std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
        keep(
            cx,
            asks,
            name,
            &serde_json::json!({
                "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                "went": format!("{went:?}"), "reserved": format!("{reserved:?}"),
            }),
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    ear::heard(listening).map(|_| ())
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
