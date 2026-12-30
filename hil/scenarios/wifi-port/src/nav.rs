//! MEASURE (tasks/763, R8): whether the MAC keeps two NAVs. `c` speaks as a stranger and as `b`'s access point: an RTS
//! that nobody may answer, or that `ap` answers, and a Trigger with carrier sense behind it. `b`'s MAC counts.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Counted, Cycle, Cycled, Join, Move, Moved, Protection, Raw, Reserves, Stay, Traffic, Triggers,
    Width,
};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, boot, check, ear, join, keep, start, start_bss};

pub(crate) const CASES: Group = Group::built(
    &[(AP, &["both", "he"]), ("b", &["he"]), ("c", &["he"])],
    &[Case {
        name: "two-navs",
        within: Duration::from_secs(420),
        run: two_navs,
    }],
)
.leasing(&NEEDS);

const AID: u16 = 0x123;
const TIMES: u16 = 50;
type Mac = [u8; 6];
/// Of nobody here.
const STRANGER: Mac = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x71];
const MEMBER: Mac = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x72];
const NOBODY: Mac = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x73];

fn two_navs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asked, speaks] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?;
    let own = start(cx, asked)?.station;
    let _x = start(cx, speaks)?;
    let (p, y) = (ap.access_point, ap.station);
    let link = |at, peer| Join {
        at,
        peer,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    // `ap` has both addresses on, so that its MAC answers an RTS to either.
    join(cx, AP, link(0, NOBODY))?;
    start_bss(cx, AP, Protection::Open)?;
    join(cx, AP, link(1, own))?;
    join(cx, asked, link(0, p))?;
    let first = count(cx, Some(AID))?;
    keep(cx, asked, "installed", &first);

    let listening = ear::the_laptop_listens(cx, "two-navs.pcap", CHANNEL)?;
    let trigger = |sense, after_millis| Raw::Trigger {
        ap: p,
        to: own,
        aid: AID,
        sense,
        after_millis,
    };
    let alone = |sense| [None, None, Some(trigger(sense, 12))];
    let behind = |reserve, end| [Some(reserve), end, Some(trigger(true, 0))];
    let by = |from, to| Raw::Reserves {
        from,
        to,
        wide: false,
    };
    let cf_end = |of| Raw::CfEnd { of };
    let rows = [
        ("0-no-reservation", alone(true)),
        ("0-no-sense", alone(false)),
        // Nobody answers the RTS.
        ("stranger-unanswered", behind(by(STRANGER, NOBODY), None)),
        ("own-ap-unanswered", behind(by(p, MEMBER), None)),
        // `ap` answers it.
        ("stranger", behind(by(STRANGER, y), None)),
        ("member-to-ap", behind(by(MEMBER, p), None)),
        ("ap-to-member", behind(by(p, y), None)),
        (
            "stranger-no-sense",
            [Some(by(STRANGER, y)), None, Some(trigger(false, 0))],
        ),
        (
            "stranger-over",
            [Some(by(STRANGER, y)), None, Some(trigger(true, 12))],
        ),
        // The CF-End of the other kind, and of the same.
        (
            "stranger-ended-by-ap",
            behind(by(STRANGER, y), Some(cf_end(p))),
        ),
        (
            "stranger-ended-by-stranger",
            behind(by(STRANGER, y), Some(cf_end(STRANGER))),
        ),
        ("again-no-reservation", alone(true)),
        ("again-stranger", behind(by(STRANGER, y), None)),
        ("again-ap-to-member", behind(by(p, y), None)),
    ];
    for (name, frames) in rows {
        row(cx, name, frames)?;
    }
    let _heard = ear::heard(listening)?;

    for role in [AP, asked, speaks] {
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
    let listening = ear::the_laptop_listens(cx, "two-navs-40.pcap", CHANNEL)?;
    for (name, frames) in [
        ("40-no-reservation", alone(true)),
        ("40-primary", behind(by(STRANGER, NOBODY), None)),
        (
            "40-both",
            behind(
                Raw::Reserves {
                    from: STRANGER,
                    to: NOBODY,
                    wide: true,
                },
                None,
            ),
        ),
        ("40-again-no-reservation", alone(true)),
    ] {
        row(cx, name, frames)?;
    }
    let _heard = ear::heard(listening)?;
    Ok(())
}

fn row(cx: &mut Cx<'_>, name: &str, frames: [Option<Raw>; 3]) -> Result<(), Failure> {
    let [asked, speaks] = STATIONS;
    let each = u16::try_from(frames.iter().flatten().count()).unwrap_or(0);
    let before = count(cx, None)?;
    let cycle = Cycle {
        frames,
        times: TIMES,
    };
    let went = cx.device(speaks)?.call(cycle, STEP)?;
    std::thread::sleep(Duration::from_millis(30));
    let after = count(cx, None)?;
    let [taken, answers, nulls, withheld] =
        std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
    keep(
        cx,
        asked,
        name,
        &serde_json::json!({
            "triggers": TIMES, "taken": taken, "answers": answers, "nulls": nulls,
            "withheld": withheld, "went": format!("{went:?}"),
        }),
    );
    check(
        went == Cycled::Went(TIMES.saturating_mul(each)),
        format!("{name}: {went:?}"),
    )
}

fn count(cx: &mut Cx<'_>, install: Option<u16>) -> Result<[u16; 4], Failure> {
    let [asked, _] = STATIONS;
    match cx.device(asked)?.call(Triggers { install }, STEP)? {
        Counted::Counts(counts) => Ok(counts),
        other @ Counted::Refused(_) => Err(Failure::Fail(format!("{other:?}"))),
    }
}
