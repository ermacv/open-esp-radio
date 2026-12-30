//! What bounds an HE PPDU of the engine's: the RTS that a network asks for, the window of an agreement, the time of a PPDU
//! and the TXOP of a category. Over a build of both boards with the widest window that a port of ours grants.

use std::time::Duration;

use oer_hil_host_air::{Fcs, Records, Refusal, radiotap};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group};
use oer_hil_services_wifi_port::{
    Agree, Agreed, Category, HeGuard, Key, Long, Protection, Reserves,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, ControlSubtype};

use crate::he::{CHANNEL, NEEDS, at_a_rate, goes_at, joined};
use crate::{AP, FRAMES, STATIONS, STEP, aggregated, check, ear, keep};

pub(crate) const CASES: Group = Group::built(
    &[
        (AP, &["access-point", "he", "long-aggregates"]),
        ("b", &["he", "long-aggregates"]),
    ],
    &[
        Case {
            name: "he-behind-an-rts",
            within: Duration::from_secs(180),
            run: he_behind_an_rts,
        },
        Case {
            name: "he-above",
            within: Duration::from_secs(180),
            run: he_above,
        },
        Case {
            name: "he-to-the-bound",
            within: Duration::from_secs(300),
            run: he_to_the_bound,
        },
    ],
)
.leasing(&NEEDS);

/// The window that a board grants.
const WINDOW: u16 = 59;
/// The rate of the rows that no time bounds before the rest does.
const MCS: u8 = 3;

/// A network whose threshold is the least has every HE PPDU of its station behind an RTS.
fn he_behind_an_rts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let (ap, own) = joined(cx, Protection::Sealed(Key::First), Reserves::ByRts)?;
    let listening = ear::the_laptop_listens(cx, "he-behind-an-rts.pcap", CHANNEL)?;
    let mut chains = 0_u64;
    for (from, to) in [(station, AP), (AP, station)] {
        goes_at(cx, from, MCS, HeGuard::Ltf2xNs800)?;
        if let Some(wrong) = at_a_rate(cx, (from, to), "rts/alone")? {
            return Err(Failure::Fail(wrong));
        }
        agrees(cx, from, Category::BestEffort)?;
        let what = (FRAMES, Long::Full, Category::BestEffort);
        let settled = aggregated(cx, (from, to), what, "rts/aggregates")?;
        if from == station {
            chains = u64::from(FRAMES).saturating_add(settled.aggregates.into());
        }
    }
    let (file, _) = ear::heard(listening)?;
    let [of_station, of_ap] = [own, ap].map(|sender| reservations(&file, sender));
    let cut = |error| Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"));
    let (of_station, of_ap) = (of_station.map_err(cut)?, of_ap.map_err(cut)?);
    keep(cx, "laptop", "rts/heard", &[of_station, of_ap]);
    check(
        of_station.saturating_mul(10) >= chains.saturating_mul(9) && of_ap == 0,
        format!(
            "{of_station} RTS were heard for {chains} chains of {station}, and {of_ap} of {AP}"
        ),
    )
}

/// The rows of the bounds: how the frames go, and the most of them in one PPDU.
const ROWS: [(&str, u8, Long, Category, u16); 4] = [
    // The whole window: 3.4 ms.
    ("window", MCS, Long::Short, Category::BestEffort, WINDOW),
    // An open frame of 200 octets is 244 of the A-MPDU's: 23 last some 5 290 us at HE-MCS 0, and 24 some 5 520.
    ("time", 0, Long::Short, Category::BestEffort, 23),
    ("video", MCS, Long::Full, Category::Video, 7),
    ("voice", MCS, Long::Full, Category::Voice, 3),
];

fn he_to_the_bound(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let mut wrong = Vec::new();
    for (name, mcs, long, category, most) in ROWS {
        joined(cx, Protection::Open, Reserves::Nothing)?;
        for (from, to) in [(station, AP), (AP, station)] {
            agrees(cx, from, category)?;
            goes_at(cx, from, mcs, HeGuard::Ltf2xNs800)?;
            let settled = aggregated(cx, (from, to), (0, long, category), name)?;
            if settled.longest != most {
                wrong.push(format!(
                    "{name}: {} frames went in one PPDU of {from}, not {most}",
                    settled.longest
                ));
            }
        }
    }
    check(wrong.is_empty(), wrong.join("; "))
}

/// MEASURE: full frames at HE-MCS 9, as many in one as the build lets.
fn he_above(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    let listening = ear::the_laptop_listens(cx, "he-above.pcap", CHANNEL)?;
    let mut wrong = Vec::new();
    for (from, to) in [(station, AP), (AP, station)] {
        agrees(cx, from, Category::BestEffort)?;
        goes_at(cx, from, 9, HeGuard::Ltf2xNs800)?;
        for first in [0, FRAMES, 400, 600] {
            let what = (first, Long::Full, Category::BestEffort);
            wrong.extend(aggregated(cx, (from, to), what, &format!("above/{first}")).err());
        }
    }
    ear::heard(listening)?;
    match wrong.into_iter().next() {
        Some(first) => Err(first),
        None => Ok(()),
    }
}

fn agrees(cx: &mut Cx<'_>, role: &str, category: Category) -> Result<(), Failure> {
    let agreed = cx.device(role)?.call(Agree { at: 0, category }, STEP)?;
    check(
        agreed == Agreed::Agreed { window: WINDOW },
        format!("{role} asked for {category:?}: {agreed:?}"),
    )
}

/// The RTS of `sender` in a capture.
fn reservations(octets: &[u8], sender: Eui48) -> Result<u64, Refusal> {
    let mut heard = 0_u64;
    for record in Records::new(octets)? {
        let record = record?;
        let is_one = radiotap::read(record.octets)
            .filter(|one| one.fcs != Fcs::Failed)
            .and_then(|one| AddressFields::parse(one.frame).ok())
            .is_some_and(|fields| {
                fields.control().is_control(ControlSubtype::Rts)
                    && fields.transmitter() == Some(sender)
            });
        heard = heard.saturating_add(is_one.into());
    }
    Ok(heard)
}
