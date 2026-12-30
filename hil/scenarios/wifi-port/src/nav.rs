//! MEASURE (tasks/763, R8): whether the MAC keeps two NAVs. `c` speaks as a stranger and as `b`'s access point: an RTS
//! that nobody answers, or that `ap` answers, and a Trigger with carrier sense behind it. `b`'s MAC counts.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Cycle, Join, Measure, Move, Moved, Probe, Probed, Protection, Reserves, Stay, Traffic,
    Who::{self, Ap, Member, Nobody, Stranger, Third},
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

const TIMES: u8 = 50;

/// A row: the reservation, who ends it, whether the Trigger asks for carrier sense, and how long it waits.
type Row = (
    &'static str,
    Option<(Who, Who, bool)>,
    Option<Who>,
    bool,
    u8,
);

const ROWS: [Row; 15] = [
    ("0-no-reservation", None, None, true, 12),
    ("0-no-sense", None, None, false, 12),
    // Nobody answers the RTS.
    (
        "stranger-unanswered",
        Some((Stranger, Nobody, false)),
        None,
        true,
        0,
    ),
    ("ap-unanswered", Some((Ap, Member, false)), None, true, 0),
    (
        "member-unanswered",
        Some((Member, Ap, false)),
        None,
        true,
        0,
    ),
    // `ap` answers it.
    ("stranger", Some((Stranger, Third, false)), None, true, 0),
    ("ap-to-member", Some((Ap, Third, false)), None, true, 0),
    (
        "stranger-no-sense",
        Some((Stranger, Third, false)),
        None,
        false,
        0,
    ),
    (
        "stranger-over",
        Some((Stranger, Third, false)),
        None,
        true,
        12,
    ),
    // A CF-End of the other kind, and of the same.
    (
        "stranger-ended-by-ap",
        Some((Stranger, Third, false)),
        Some(Ap),
        true,
        0,
    ),
    (
        "stranger-ended-by-it",
        Some((Stranger, Third, false)),
        Some(Stranger),
        true,
        0,
    ),
    ("again-no-reservation", None, None, true, 12),
    (
        "again-stranger-unanswered",
        Some((Stranger, Nobody, false)),
        None,
        true,
        0,
    ),
    (
        "again-ap-unanswered",
        Some((Ap, Member, false)),
        None,
        true,
        0,
    ),
    (
        "again-stranger",
        Some((Stranger, Third, false)),
        None,
        true,
        0,
    ),
];

const WIDE: [Row; 4] = [
    ("40-no-reservation", None, None, true, 12),
    ("40-primary", Some((Stranger, Nobody, false)), None, true, 0),
    ("40-both", Some((Stranger, Nobody, true)), None, true, 0),
    ("40-again-no-reservation", None, None, true, 12),
];

fn two_navs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    boot(cx)?;
    let third = start(cx, AP)?.station;
    let _asked = start(cx, asks)?;
    let _speaker = start(cx, speaks)?;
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
    rows(cx, "two-navs.pcap", &ROWS)?;
    for role in [AP, asks, speaks] {
        let wide = Move {
            to: CHANNEL.primary(),
            width: Width::Mhz40,
            stay: Stay::Home,
        };
        let moved = cx.device(role)?.call(wide, STEP)?;
        check(
            matches!(moved, Moved::Moved { .. }),
            format!("{role}: {moved:?}"),
        )?;
    }
    rows(cx, "two-navs-40.pcap", &WIDE)
}

fn rows(cx: &mut Cx<'_>, file: &str, rows: &[Row]) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let listening = ear::the_laptop_listens(cx, file, CHANNEL)?;
    for &(name, reserves, ended_by, sense, after_millis) in rows {
        let before = count(cx, None)?;
        let cycle = Cycle {
            reserves,
            ended_by,
            sense,
            after_millis,
            times: TIMES,
        };
        let went = cx.device(speaks)?.call(
            Probe {
                frames: 0,
                measure: Some(Measure::Cycle(cycle)),
            },
            STEP,
        )?;
        std::thread::sleep(Duration::from_millis(30));
        let after = count(cx, None)?;
        let [taken, answers, nulls, withheld] =
            std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
        keep(
            cx,
            asks,
            name,
            &serde_json::json!({
                "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                "went": format!("{went:?}"),
            }),
        );
        let whole =
            u16::from(TIMES) * (1 + u16::from(reserves.is_some()) + u16::from(ended_by.is_some()));
        check(went == Probed::Sent(whole), format!("{name}: {went:?}"))?;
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
