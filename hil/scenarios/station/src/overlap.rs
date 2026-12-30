//! What a link of 40 MHz does for a network without HT that overlaps it (IEEE Std 802.11-2024, 11.15.5 and 11.15.12), as
//! the observer hears it: the laptop serves the link's network, and the router is the neighbour.

use std::time::Duration;

use oer_hil_host_air::Overlap;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_station::{LinkStands, Security};
use oer_lab_records::laptop::{LaptopCoexistence, LaptopServed, SERVED_ADDRESS};
use oer_lab_records::router::{CaptureWidth, RouterChannelWidth};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{Listens, Network, SECONDARY};
use crate::station::{joins, leases_in, names, stands};
use crate::{LINK, leaves, traffic};

pub const CASES: [Case; 2] = [
    Case {
        name: "overlap-search",
        within: Duration::from_secs(480),
        run: overlap_search,
    },
    Case {
        name: "overlap-unasked",
        within: Duration::from_secs(480),
        run: overlap_unasked,
    },
];

/// How often the network asks its stations to look, the least that the standard has (9.4.2.57).
const INTERVAL: u16 = 10;
/// The first search is over so soon behind the link, with its report: an interval, and one more where the neighbour was not
/// heard in it.
const REPORTED: Duration = Duration::from_secs(2 * INTERVAL as u64 + 2);
/// From a report to the last frame of 40 MHz: the network says its width by its next beacon, and one may be missed.
const NARROWED: Duration = Duration::from_secs(1);
/// From the beginning of one absence to the next one's at the least: 400 ms, less what the frame that says it may have waited
/// for the air the first time.
const PACE: Duration = Duration::from_millis(380);
/// The absences of the hundred seconds of pings at the least. The station has twelve other channels to look at in each
/// interval, and the listener misses one of its frames in seven.
const ABSENCES: usize = 60;
/// How long the laptop may take to end.
const ENDS: Duration = Duration::from_secs(60);

/// A network that asks for reports. The station leaves its channel to look at the others, at a pace of its own; it reports the
/// neighbour; the network narrows by that, and the link goes on at 20 MHz.
fn overlap_search(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let asks = LaptopCoexistence::HeededUnscanned {
        scan_seconds: INTERVAL,
    };
    let (heard, served) = beside_a_neighbour(cx, asks)?;
    check(
        served.began != RouterChannelWidth::Mhz20,
        format!("the network began so: {served:?}"),
    )?;
    let pace = heard.pace();
    check(
        pace.is_none_or(|pace| pace >= PACE),
        format!("two absences began {pace:?} apart"),
    )?;
    let named = |report: &&oer_hil_host_air::Report| report.channels.contains(&SECONDARY);
    let Some(report) = heard.reports.iter().find(named) else {
        // The network's own word shows whether one came to it.
        check(
            served.ended == RouterChannelWidth::Mhz20,
            format!("nobody was reported: {served:?}"),
        )?;
        return Err(Failure::NotJudged(
            Cause::Evidence,
            "the report was not heard, and the network narrowed".to_owned(),
        ));
    };
    check(
        report.at <= REPORTED,
        format!("the neighbour was reported after {:?}", report.at),
    )?;
    check(
        served.ended == RouterChannelWidth::Mhz20,
        format!("the network did not narrow: {served:?}"),
    )?;
    let until = report.at.saturating_add(NARROWED);
    let late = heard.wide.iter().filter(|at| **at > until).count();
    check(
        late == 0,
        format!("{late} frames of 40 MHz went behind the report"),
    )?;
    if heard.absences.len() < ABSENCES || heard.wide.is_empty() {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!(
                "{} absences and {} frames of 40 MHz were heard",
                heard.absences.len(),
                heard.wide.len()
            ),
        ));
    }
    Ok(())
}

/// A network beside the same neighbour that takes no report: the station stays, and so does the width.
fn overlap_unasked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (heard, served) = beside_a_neighbour(cx, LaptopCoexistence::Ignored)?;
    check(
        heard.absences.is_empty() && heard.reports.is_empty(),
        format!("a network that takes no report was left: {heard:?}"),
    )?;
    check(
        served.ended == served.began && served.began != RouterChannelWidth::Mhz20,
        format!("the network's width: {served:?}"),
    )?;
    // Nothing heard proves nothing by an ear that hears nothing.
    if heard.wide.len() < 50 {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("{} frames of 40 MHz were heard", heard.wide.len()),
        ));
    }
    Ok(())
}

/// The router is the neighbour for as long as the station is watched, and has its own channel again however that ends.
fn beside_a_neighbour(
    cx: &mut Cx<'_>,
    coexistence: LaptopCoexistence,
) -> Result<(Overlap, LaptopServed), Failure> {
    let neighbour = Network::neighbour(cx)?;
    let watched = watched(cx, coexistence);
    let ended = neighbour.neighbour_ends(cx);
    let watched = watched?;
    ended?;
    Ok(watched)
}

/// What the observer hears of the station in a network of `coexistence` while the laptop pings it a hundred times.
fn watched(
    cx: &mut Cx<'_>,
    coexistence: LaptopCoexistence,
) -> Result<(Overlap, LaptopServed), Failure> {
    let (network, serves) = Network::of_the_laptop_among_others(cx, "network", coexistence)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    let ear = Listens::by_the_observer(cx, "air.pcap", CaptureWidth::Ht40Below)?;
    let linked = joins(cx, LINK)?;
    let address = leases_in(cx, LINK, SERVED_ADDRESS)?;
    let before = stands(cx)?;
    let came = traffic::of_the_laptop(cx, "pings", address)?;
    let heard = ear.ends_with_overlap(Eui48::new(before.own))?;
    let now = stands(cx)?;
    leaves(cx)?;
    let served = serves.end(ENDS)?;
    let served: LaptopServed = serde_json::from_value(served.result)
        .map_err(|error| Failure::NotJudged(Cause::Stand, format!("the laptop's word: {error}")))?;
    let ms = |at: &Duration| at.as_millis();
    let reports = heard.reports.iter();
    cx.measure(
        "heard",
        json!({
            "linked": format!("{linked:?}"),
            "served": served,
            "came_of_100": came,
            "frames": heard.frames,
            "wide": heard.wide.len(),
            "last_wide_ms": heard.wide.last().map(ms),
            "absences": heard.absences.len(),
            "first_absence_ms": heard.absences.first().map(ms),
            "least_apart_ms": heard.pace().map(|pace| pace.as_millis()),
            "reports": reports.map(|one| (ms(&one.at), &one.channels)).collect::<Vec<_>>(),
        }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(came >= 95, format!("{came} of 100 pings came back"))?;
    Ok((heard, served))
}
