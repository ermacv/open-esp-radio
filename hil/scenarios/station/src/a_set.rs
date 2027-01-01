//! Two networks of the router in a set of BSSIDs, whose one beacon the first of them sends (IEEE Std 802.11-2024, 11.1.3.8):
//! the station in the one that is told of, and in the one that tells.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_air::Told;
use oer_hil_host_echo::traffic;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, check};
use oer_hil_services_station::{
    Akm, Connect, Connected, LinkStands, Linked, Management, Protection, Security, Why,
};
use oer_lab_records::router::{ManagementProtection, RouterSecurity};
use serde_json::json;

use crate::network::{self, Network};
use crate::station::{ANSWER, DUT, joins, leases, names, stands};
use crate::{ECHOES, GIVES_UP, LINK, MISSING, leaves, pings};

pub const CASES: [Case; 5] = [
    Case {
        name: "a-told-network-by-wpa2",
        within: Duration::from_secs(300),
        run: by_wpa2,
    },
    Case {
        name: "a-told-network-by-wpa3",
        within: Duration::from_secs(300),
        run: by_wpa3,
    },
    Case {
        name: "a-told-network-five-minutes",
        within: Duration::from_secs(600),
        run: five_minutes,
    },
    Case {
        name: "the-network-that-tells",
        within: Duration::from_secs(300),
        run: the_one_that_tells,
    },
    Case {
        name: "a-told-network-ends",
        within: Duration::from_secs(300),
        run: ends,
    },
];

const WPA2: RouterSecurity = RouterSecurity::Wpa2(ManagementProtection::Offered);
/// The echoes of a minute, ten a second: the router renews its group keys twice meanwhile.
const A_MINUTE: u32 = 600;
/// How long a link may stand at the most without a beacon of its network, and how often it is looked at.
const FALLS: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(1);

/// The laptop joins the told network first: else the router is judged, and not the station.
fn by_wpa2(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (tells, told) = Network::telling(cx, RouterSecurity::Wpa3, WPA2)?;
    told.joined_by_the_laptop(cx, "laptop-joins")?.end(ANSWER)?;
    joined(cx, &tells, &told, Security::Wpa2)
}

fn by_wpa3(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (tells, told) = Network::telling(cx, WPA2, RouterSecurity::Wpa3)?;
    joined(cx, &tells, &told, Security::Wpa3)
}

/// The station joins the told network, whose security the other one has not, and hears what goes to all.
fn joined(
    cx: &mut Cx<'_>,
    tells: &Network,
    told: &Network,
    security: Security,
) -> Result<(), Failure> {
    let listens = network::Listens::begins(cx)?;
    names(cx, told, security.clone(), told.passphrase())?;
    let linked = joins(cx, LINK)?;
    let [said, own] = listens.ends_with_told([told, tells])?;
    cx.measure(
        "joined",
        json!({ "linked": format!("{linked:?}"), "told": said, "tells": own }),
    );
    protected_by(linked, &security)?;
    let address = leases(cx, LINK)?;
    pings::answers(cx, "pings", address)?;
    hears_all(cx, "asks-all", address)?;
    leaves(cx)?;
    of_a_set(said, own)
}

fn protected_by(linked: Linked, security: &Security) -> Result<(), Failure> {
    let Protection::Rsn {
        akm,
        management: Management::Protected,
    } = linked.protection
    else {
        return Err(Failure::Fail(format!("it is protected so: {linked:?}")));
    };
    check(
        (akm == Akm::Sae) == (*security == Security::Wpa3),
        format!("it has the security of the other network: {linked:?}"),
    )
}

/// What the ear heard of the two is a set whose one network tells of the other.
fn of_a_set(told: Option<Told>, tells: Option<Told>) -> Result<(), Failure> {
    match (told, tells) {
        (Some(told), Some(tells)) => check(
            told.by_another && told.index == 1 && !tells.by_another && tells.members == 2,
            format!("the router's set is another: {told:?}, {tells:?}"),
        ),
        (told, tells) => Err(Failure::NotJudged(
            Cause::Evidence,
            format!("the ear heard no beacon of the set: {told:?}, {tells:?}"),
        )),
    }
}

/// A frame to everybody reaches the station: the router, which has forgotten where the station is, asks all for it, by the
/// group key of each of its networks, and sends it nothing before its answer (RFC 826). So ten pings come back or none.
fn hears_all(cx: &mut Cx<'_>, name: &str, address: Ipv4Addr) -> Result<(), Failure> {
    Network::forgets(cx, &format!("{name}-forgets"), address)?;
    pings::answers(cx, name, address)
}

/// Five minutes of a link whose group key the router renews twice a minute. What goes to all comes behind the last of them.
fn five_minutes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (_tells, told) = Network::telling(cx, WPA2, RouterSecurity::Wpa3)?;
    names(cx, &told, Security::Wpa3, told.passphrase())?;
    joins(cx, LINK)?;
    holds(cx, ECHOES, MISSING)?;
    leaves(cx)
}

/// An ordinary member of the set: the network whose own beacons tell of the other.
fn the_one_that_tells(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (tells, _told) = Network::telling(cx, WPA2, RouterSecurity::Wpa3)?;
    names(cx, &tells, Security::Wpa2, tells.passphrase())?;
    let linked = joins(cx, LINK)?;
    protected_by(linked, &Security::Wpa2)?;
    holds(cx, A_MINUTE, MISSING / 5)?;
    leaves(cx)
}

fn holds(cx: &mut Cx<'_>, echoes: u32, missing_at_most: usize) -> Result<(), Failure> {
    let address = leases(cx, LINK)?;
    let before = stands(cx)?;
    let missing = traffic::steady(address, echoes)?;
    let now = stands(cx)?;
    cx.measure(
        "held",
        json!({ "echoes": echoes, "missing": missing, "beacons": format!("{:?}", now.beacons) }),
    );
    check(
        now.interrupted == before.interrupted && matches!(now.link, LinkStands::Linked(_)),
        format!("the link fell: {now:?}"),
    )?;
    check(
        missing.len() <= missing_at_most,
        format!("{} echoes are missing", missing.len()),
    )?;
    hears_all(cx, "asks-all", address)
}

/// The told network ends under its station, and the one that told of it goes on: the link is over, and nothing is found.
fn ends(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (tells, told) = Network::telling(cx, WPA2, RouterSecurity::Wpa3)?;
    names(cx, &told, Security::Wpa3, told.passphrase())?;
    joins(cx, LINK)?;
    let listens = network::Listens::begins(cx)?;
    Network::told_ends(cx)?;
    let begun = Instant::now();
    let over = loop {
        let now = stands(cx)?;
        if !matches!(now.link, LinkStands::Linked(_)) {
            break now.link;
        }
        if begun.elapsed() > FALLS {
            return Err(Failure::Fail(format!(
                "the link stands {} s behind its network's end",
                FALLS.as_secs()
            )));
        }
        std::thread::sleep(LOOK);
    };
    let took = begun.elapsed();
    let [said, own] = listens.ends_with_told([&told, &tells])?;
    cx.measure(
        "ended",
        json!({
            "link": format!("{over:?}"), "ms": took.as_millis(), "told": said, "tells": own,
        }),
    );
    let then = cx.device(DUT)?.call(Connect, GIVES_UP)?;
    check(
        then == Connected::GivenUp(Why::NotFound),
        format!("a network that ended is joined so: {then:?}"),
    )
}
