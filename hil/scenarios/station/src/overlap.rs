//! What a link of 40 MHz does for the networks that overlap it (IEEE Std 802.11-2024, 11.15.5), as the observer hears it.

use std::time::Duration;

use oer_hil_host_air::Overlap;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_station::{LinkStands, Security};
use oer_lab_records::laptop::{LaptopCoexistence, SERVED_ADDRESS};
use oer_lab_records::router::CaptureWidth;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{Listens, Network};
use crate::station::{joins, leases_in, names, stands};
use crate::{LINK, leaves, traffic};

pub const CASES: [Case; 1] = [Case {
    name: "overlap-search",
    within: Duration::from_secs(600),
    run: overlap_search,
}];

/// How often the network asks its stations to look, the least that the standard has (9.4.2.57).
const INTERVAL: u16 = 10;
/// From the beginning of one absence to the next one's at the least: 400 ms, less what the frame that says it may have waited
/// for the air the first time.
const PACE: Duration = Duration::from_millis(380);
/// The absences of the hundred seconds of pings at the least. The station has twelve other channels to look at in each
/// interval, and the listener misses one of its frames in seven.
const ABSENCES: usize = 60;
/// How long the laptop may take to end.
const ENDS: Duration = Duration::from_secs(60);

/// A network of 40 MHz that asks for reports: the station leaves its channel to look at the others, at a pace of its own,
/// and its link goes on. In one that takes no report it stays. The laptop serves both: it begins at 40 MHz whoever is
/// there, and a station that joins at 20 is none of 40 (IEEE Std 802.11-2024, 11.15.2), and does not look.
fn overlap_search(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let asks = LaptopCoexistence::HeededUnscanned {
        scan_seconds: INTERVAL,
    };
    let looks = heard(cx, "looks", asks)?;
    let stays = heard(cx, "stays", LaptopCoexistence::Ignored)?;
    let pace = looks.pace();
    check(
        pace.is_none_or(|pace| pace >= PACE),
        format!("two absences began {pace:?} apart"),
    )?;
    // Nothing heard proves nothing by itself: the same ear beside the same station heard its absences before.
    check(
        stays.absences.is_empty() && stays.reports.is_empty(),
        format!("a network that takes no report was left: {stays:?}"),
    )?;
    if looks.absences.len() < ABSENCES {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("{} absences were heard", looks.absences.len()),
        ));
    }
    Ok(())
}

/// What the observer hears of the station in a network of `coexistence` while the laptop pings it a hundred times.
fn heard(cx: &mut Cx<'_>, name: &str, coexistence: LaptopCoexistence) -> Result<Overlap, Failure> {
    let served = format!("{name}-network");
    let (network, serves) = Network::of_the_laptop_among_others(cx, &served, coexistence)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let before = stands(cx)?;
    let ear = Listens::by_the_observer(cx, &format!("{name}.pcap"), CaptureWidth::Ht40Below)?;
    let came = traffic::of_the_laptop(cx, &format!("{name}-pings"), address)?;
    let heard = ear.ends_with_overlap(Eui48::new(before.own))?;
    let now = stands(cx)?;
    leaves(cx)?;
    let served = serves.end(ENDS)?;
    let ms = |at: &Duration| at.as_millis();
    let reports = heard.reports.iter();
    cx.measure(
        name,
        json!({
            "linked": format!("{linked:?}"),
            "served": served.result,
            "came_of_100": came,
            "absences_ms": heard.absences.iter().map(ms).collect::<Vec<_>>(),
            "least_apart_ms": heard.pace().map(|pace| pace.as_millis()),
            "reports": reports.map(|(at, body)| (ms(at), format!("{body:02x?}"))).collect::<Vec<_>>(),
        }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(came >= 95, format!("{came} of 100 pings came back"))?;
    Ok(heard)
}
