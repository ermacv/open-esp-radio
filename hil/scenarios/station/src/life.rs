//! The station's life: networks that are not there, that go and that come back, boots and starts one behind the other,
//! and how soon lone datagrams come back.

use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{own_stops, spread};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_link::OwnStops;
use oer_hil_services_station::{Akm, Connect, Connected, LinkStands, Protection, Security, Why};
use oer_lab_records::router::{
    ManagementProtection, RouterChannelWidth, RouterFormat, RouterSecurity,
};
use oer_lab_records::station_link::RateFormat;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::measured::channel;
use crate::network::{Listens, Network};
use crate::station::{ANSWER, DUT, joins, leases, names, stands};
use crate::{GIVES_UP, LINK, ends, leaves, traffic};

pub const CASES: [Case; 7] = [
    Case {
        name: "echoes-legacy",
        within: Duration::from_secs(240),
        run: echoes_legacy,
    },
    Case {
        name: "echoes",
        within: Duration::from_secs(240),
        run: echoes_wide,
    },
    Case {
        name: "absent",
        within: Duration::from_secs(480),
        run: absent,
    },
    Case {
        name: "gone-for-good",
        within: Duration::from_secs(360),
        run: gone_for_good,
    },
    Case {
        name: "lost-and-found",
        within: Duration::from_secs(360),
        run: lost_and_found,
    },
    Case {
        name: "restarts",
        within: Duration::from_secs(360),
        run: restarts,
    },
    Case {
        name: "cold-starts",
        within: Duration::from_secs(1_200),
        run: cold_starts,
    },
];

/// Of a hundred lone datagrams, how many are back soon at the least, and how soon.
const MOST: usize = 95;
const SOON: Duration = Duration::from_millis(20);
/// How often a network that is not there is asked for.
const ABSENT: usize = 3;
/// How often an access point is lost and found again.
const LOSSES: usize = 3;
/// How long the station may take to say that it lost one: its policy's silence and probes, 8.5 s, and some.
const NOTICES: Duration = Duration::from_secs(15);
/// How soon the station is linked again behind its access point's return.
const BACK: Duration = Duration::from_secs(10);
/// How often the radio starts again in one boot.
const RESTARTS: usize = 3;
const COLD_STARTS: usize = 10;
const JOINS_A_BOOT: usize = 3;
/// How often the station is read while it looks for a network that went.
const LOOK: Duration = Duration::from_millis(200);

const WPA2: RouterSecurity = RouterSecurity::Wpa2(ManagementProtection::Offered);
const WIDE: RouterFormat = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);

/// An access point without HT: the link is of its rates alone, both ways.
fn echoes_legacy(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, WPA2, RouterFormat::NonHt)?;
    let own = echoes(cx, &network)?;
    let known = Network::station(cx, own)?;
    let link = Network::link(cx, "behind-the-echoes", own)?;
    cx.measure(
        "the-router",
        json!({ "knows": known, "from_it": link.rx_bitrate, "to_it": link.tx_bitrate }),
    );
    leaves(cx)?;
    check(
        known.authorized && !known.ht && !known.he,
        format!("the router knows the station so: {known:?}"),
    )?;
    for (whose, rate) in [
        ("station's", link.rx_bitrate),
        ("router's", link.tx_bitrate),
    ] {
        // A rate that the driver does not tell says nothing.
        if let Some(rate) = rate {
            check(
                rate.format == RateFormat::Legacy,
                format!("the {whose} last frame went by {}", rate.text),
            )?;
        }
    }
    Ok(())
}

fn echoes_wide(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, WPA2, WIDE)?;
    echoes(cx, &network)?;
    leaves(cx)
}

/// A hundred lone datagrams, one each 20 ms: all come back, and 95 of them soon. The station's own address, which stays
/// linked.
fn echoes(cx: &mut Cx<'_>, network: &Network) -> Result<Eui48, Failure> {
    names(cx, network, Security::Wpa2, network.passphrase())?;
    let linked = joins(cx, LINK)?;
    let own = Eui48::new(stands(cx)?.own);
    let address = leases(cx, LINK)?;
    // The router keeps the first frames of a link of HT until it has asked for an agreement, 27 to 55 ms by the ear and
    // once a quarter of a second.
    datagrams(cx, "before-the-echoes", address)?;
    let before = Network::link(cx, "echoes-begin", own)?;
    let came = traffic::quick(address)?;
    let behind = Network::link(cx, "echoes-end", own)?;
    cx.measure(
        "echoes",
        json!({
            "linked": format!("{linked:?}"),
            "round_trips": spread(&came),
            "in_their_order_us": came,
            "channel": channel(&before, &behind),
        }),
    );
    soon(&came)?;
    Ok(own)
}

/// All that went came back, and [`MOST`] of them [`SOON`].
pub fn soon(came: &[u64]) -> Result<(), Failure> {
    check(
        came.len() == usize::from(traffic::QUICK),
        format!("{} of {} datagrams came back", came.len(), traffic::QUICK),
    )?;
    let soon = came
        .iter()
        .filter(|us| Duration::from_micros(**us) <= SOON)
        .count();
    check(
        soon >= MOST,
        format!("{soon} of {} came back within {SOON:?}", came.len()),
    )
}

/// A network that is not on the air is not found, each time that it is asked for, and is joined once it is there.
fn absent(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    network.goes(cx)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    for time in 0..ABSENT {
        let begun = Instant::now();
        let came = cx.device(DUT)?.call(Connect, GIVES_UP)?;
        cx.measure(
            "not-there",
            json!({ "time": time, "came_to": format!("{came:?}"), "ms": begun.elapsed().as_millis() }),
        );
        check(
            came == Connected::GivenUp(Why::NotFound),
            format!("a network that is not there ended so: {came:?}"),
        )?;
        let link = stands(cx)?.link;
        check(
            link == LinkStands::GivenUp(Why::NotFound),
            format!("and it stands so: {link:?}"),
        )?;
    }
    is_there_again(cx, &network)
}

/// The access point says farewell and is gone: the station looks for it as often as its policy says, and gives up.
fn gone_for_good(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    leases(cx, LINK)?;
    network.goes(cx)?;
    let begun = Instant::now();
    let mut said = Vec::new();
    loop {
        let link = stands(cx)?.link;
        let words = format!("{link:?}");
        if said.last() != Some(&words) {
            said.push(words);
        }
        match link {
            LinkStands::GivenUp(why) => {
                cx.measure(
                    "gave-up",
                    json!({ "said": said, "ms": begun.elapsed().as_millis() }),
                );
                check(why == Why::NotFound, format!("it gave up for {why:?}"))?;
                break;
            }
            LinkStands::Linked(_) | LinkStands::Interrupted(_) | LinkStands::None => {
                check(
                    begun.elapsed() < GIVES_UP,
                    format!("it does not give up: {said:?}"),
                )?;
                std::thread::sleep(LOOK);
            }
        }
    }
    is_there_again(cx, &network)
}

/// The access point's frames end without a word, as with its power. The station says so by itself, and joins it by itself
/// once it is there again, three times.
pub fn lost_and_found(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::served(cx, RouterSecurity::Wpa3)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    leases(cx, LINK)?;
    for time in 0..LOSSES {
        let before = stands(cx)?;
        network.vanishes(cx, &format!("router-vanishes-{time}"))?;
        let begun = Instant::now();
        let lost = until(cx, NOTICES, |link| !matches!(link, LinkStands::Linked(_)))?;
        let noticed = begun.elapsed();
        check(
            lost == LinkStands::Interrupted(Why::Lost),
            format!("an access point that vanished ended the link so: {lost:?}"),
        )?;
        network.comes_back(cx, &format!("router-on-{time}"))?;
        let back = begun.elapsed();
        let found = until(cx, LINK, |link| {
            matches!(link, LinkStands::Linked(_) | LinkStands::GivenUp(_))
        })?;
        let found_at = begun.elapsed();
        cx.measure(
            "lost-and-found",
            json!({
                "time": time,
                "noticed_ms": noticed.as_millis(),
                "on_the_air_again_ms": back.as_millis(),
                "linked_again_ms": found_at.as_millis(),
                "came_to": format!("{found:?}"),
            }),
        );
        check(
            matches!(found, LinkStands::Linked(_)),
            format!("the station did not come back: {found:?}"),
        )?;
        let took = found_at.saturating_sub(back);
        check(
            took <= BACK,
            format!("the station was back {took:?} behind its access point"),
        )?;
        check(
            stands(cx)?.interrupted == before.interrupted.saturating_add(1),
            "the link was lost once",
        )?;
        let address = leases(cx, LINK)?;
        datagrams(cx, "found-again", address)?;
    }
    leaves(cx)
}

/// Where the link stands once `is_it` says so of it, within `limit`; where it stands behind that, if it never does.
fn until(
    cx: &mut Cx<'_>,
    limit: Duration,
    is_it: impl Fn(LinkStands) -> bool,
) -> Result<LinkStands, Failure> {
    let begun = Instant::now();
    loop {
        let link = stands(cx)?.link;
        if is_it(link) || begun.elapsed() > limit {
            return Ok(link);
        }
        std::thread::sleep(LOOK);
    }
}

/// The network is on the air again, and one Connect joins it.
fn is_there_again(cx: &mut Cx<'_>, network: &Network) -> Result<(), Failure> {
    network.comes_back(cx, "router-on")?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    datagrams(cx, "there-again", address)?;
    leaves(cx)
}

fn datagrams(cx: &mut Cx<'_>, name: &str, address: std::net::Ipv4Addr) -> Result<(), Failure> {
    let came = traffic::datagrams(address)?;
    cx.measure(name, json!({ "datagrams": came }));
    check(came >= 9, format!("{came} of 10 datagrams came back"))
}

/// The radio ends with its link up and starts again, three times in one boot, at 40 MHz.
fn restarts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, WPA2, WIDE)?;
    let joined = |cx: &mut Cx<'_>| {
        names(cx, &network, Security::Wpa2, network.passphrase())?;
        let linked = joins(cx, LINK)?;
        let address = leases(cx, LINK)?;
        datagrams(cx, "of-a-start", address)?;
        Ok::<_, Failure>(linked)
    };
    let first = joined(cx)?;
    for _ in 0..RESTARTS {
        ends(cx)?;
        let behind = joined(cx)?;
        check(behind == first, format!("{behind:?} behind {first:?}"))?;
    }
    // Each end was the host's word, and none the radio's own.
    let own = own_stops(cx)?;
    check(own == OwnStops::default(), format!("{own:?}"))?;
    leaves(cx)
}

/// Ten boots from no power, each with three joinings, at 40 MHz.
fn cold_starts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, WIDE)?;
    for boot in 0..COLD_STARTS {
        cx.device(DUT)?.power_cycle()?;
        let begun = Instant::now();
        names(cx, &network, Security::Wpa3, network.passphrase())?;
        for _ in 0..JOINS_A_BOOT {
            joins(cx, LINK)?;
            let address = leases(cx, LINK)?;
            datagrams(cx, "of-a-boot", address)?;
            leaves(cx)?;
        }
        cx.measure(
            "boot",
            json!({ "number": boot, "ms": begun.elapsed().as_millis() }),
        );
    }
    Ok(())
}

/// The device starts anew while its link stands, so the access point has an association of it still, whose management
/// frames are protected: it refuses the next one for a while and asks the old one by SA Query, which nobody answers
/// (IEEE Std 802.11-2024, 11.3.5.3 and 11.13). The station comes again when it is told to.
pub fn restart_pmf_required(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let security = RouterSecurity::Wpa2(ManagementProtection::Required);
    let network = Network::served(cx, security)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    joins(cx, LINK)?;
    leases(cx, LINK)?;
    cx.device(DUT)?.reset()?;

    let listens = Listens::begins(cx)?;
    names(cx, &network, Security::Wpa2, network.passphrase())?;
    let begun = Instant::now();
    let linked = cx.device(DUT)?.call(Connect, LINK);
    let took = begun.elapsed();
    let own = Eui48::new(
        cx.device(DUT)?
            .call(oer_hil_services_station::Read, ANSWER)?
            .own,
    );
    let heard = listens.ends(own)?;
    cx.measure(
        "behind-a-reset",
        json!({ "came_to": format!("{linked:?}"), "ms": took.as_millis(), "heard": heard }),
    );
    let linked = match linked? {
        Connected::Linked(linked) => linked,
        other => {
            return Err(Failure::Fail(format!(
                "the station did not join behind its reset: {other:?}"
            )));
        }
    };
    check(
        matches!(
            linked.protection,
            Protection::Rsn {
                akm: Akm::Psk | Akm::PskSha256,
                management: oer_hil_services_station::Management::Protected
            }
        ),
        format!("it is protected so: {:?}", linked.protection),
    )?;
    let address = leases(cx, LINK)?;
    datagrams(cx, "behind-the-reset", address)?;
    leaves(cx)?;
    // Without the refusal the access point had forgotten the station, and the case has shown a common joining.
    if heard.put_off > 0 {
        Ok(())
    } else {
        Err(Failure::NotJudged(
            Cause::Evidence,
            format!("no refusal for a while was heard: {heard:?}"),
        ))
    }
}
