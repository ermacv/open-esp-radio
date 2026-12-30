//! What a link of 40 MHz does for the networks that overlap it (IEEE Std 802.11-2024, 11.15.5), as the observer hears it.

use std::time::Duration;

use oer_hil_host_air::Overlap;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_station::{LinkStands, Security};
use oer_lab_records::router::{CaptureWidth, RouterChannelWidth, RouterCoexistence, RouterFormat};
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::network::{Listens, Network};
use crate::station::{joins, leases, names, stands};
use crate::{LINK, leaves, traffic};

pub const CASES: [Case; 1] = [Case {
    name: "overlap-search",
    within: Duration::from_secs(480),
    run: overlap_search,
}];

/// How often the router asks its stations to look, the least that the standard has (9.4.2.57).
const INTERVAL: u16 = 10;
/// Two of those, and the beginning of the third.
const LOOKS: Duration = Duration::from_secs(25);
/// From the beginning of one absence to the next one's at the least, less what a frame waits for the air.
const PACE: Duration = Duration::from_millis(380);
/// The absences of [`LOOKS`] at the least. The station has twelve other channels and looks at each twice an interval, and
/// the listener misses one of its frames in seven.
const ABSENCES: usize = 20;

/// A router that is able of 40 MHz and asks for reports: the station leaves its channel to look at the others, at a pace of
/// its own, and its link goes on. One that takes no report has a station that stays.
fn overlap_search(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let format = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);
    let asks = RouterCoexistence::Heeded {
        scan_seconds: INTERVAL,
    };
    let network = Network::unserved()?;
    network.among_others(cx, "asks", format, asks)?;
    let looks = heard(cx, &network, "looks")?;
    network.among_others(cx, "takes-none", format, RouterCoexistence::Ignored)?;
    let stays = heard(cx, &network, "stays")?;
    let pace = looks.pace();
    check(
        pace.is_none_or(|pace| pace >= PACE),
        format!("two absences began {pace:?} apart"),
    )?;
    // That one was not heard refutes nothing: the ear of a station that stays is shown by the same one beside it.
    check(
        stays.absences.is_empty() && stays.reports.is_empty(),
        format!("a router that takes no report was left: {stays:?}"),
    )?;
    if looks.absences.len() < ABSENCES {
        return Err(Failure::NotJudged(
            Cause::Evidence,
            format!("{} absences were heard", looks.absences.len()),
        ));
    }
    Ok(())
}

/// What the observer hears of the station in `network` for [`LOOKS`], while datagrams go and come back.
fn heard(cx: &mut Cx<'_>, network: &Network, name: &str) -> Result<Overlap, Failure> {
    names(cx, network, Security::Wpa2, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    let before = stands(cx)?;
    let own = Eui48::new(before.own);
    let address = leases(cx, LINK)?;
    let ear = Listens::by_the_observer(cx, &format!("{name}.pcap"), CaptureWidth::Ht40Below)?;
    std::thread::sleep(LOOKS);
    let heard = ear.ends_with_overlap(own)?;
    let link = Network::link(cx, &format!("{name}-ends"), own)?;
    let now = stands(cx)?;
    let ms = |at: &Duration| at.as_millis();
    cx.measure(
        name,
        json!({
            "linked": format!("{linked:?}"),
            "the_router_is_mhz_wide": link.width_mhz,
            "absences_ms": heard.absences.iter().map(ms).collect::<Vec<_>>(),
            "least_apart_ms": heard.pace().map(|pace| pace.as_millis()),
            "reports": heard.reports.iter().map(|(at, body)| (ms(at), format!("{body:02x?}"))).collect::<Vec<_>>(),
        }),
    );
    let came = traffic::datagrams(address)?;
    check(came >= 9, format!("{came} of 10 datagrams came back"))?;
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    leaves(cx)?;
    Ok(heard)
}
