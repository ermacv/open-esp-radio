//! Two stations of HE in one network of the router's, on two boards: whether the router sends both in one PPDU, whether it
//! asks them for an uplink by a Trigger, and what each receives then. One join a case; the rows go forth and back, by
//! which a change of the air shows itself.

use std::net::UdpSocket;
use std::time::Duration;

use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, Role, Scenario, check};
use oer_hil_services_station::{Request, Security, Way};
use oer_lab_records::router::{HeBasicSet, RouterSecurity, SharedPpdus};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::he::demanding;
use crate::measured::{
    FLOOD, Goes, Joined, LASTS, NINE, OCTETS, channel, counted, mbit, moved, moves, opens, paced,
    told, way_to,
};
use crate::network::{Listens, NEEDS, Network};
use crate::station::{DUT, joins_at, leases_at, names_to, stands_at};
use crate::{LINK, leaves_at};

/// The second station's board.
const OTHER: &str = "other";
const IMAGE: &str = "hil-station-he";
const ROLES: &[Role] = &[
    Role::new(DUT, IMAGE, &[Request::KEYS]),
    Role::new(OTHER, IMAGE, &[Request::KEYS]),
];

const CASES: [Case; 2] = [
    Case {
        name: "the-router-to-two",
        within: Duration::from_secs(480),
        run: to_two,
    },
    Case {
        name: "the-two-to-the-router",
        within: Duration::from_secs(480),
        run: from_two,
    },
];

pub fn main() -> Main {
    oer_hil_host_harness::main(
        &Scenario::with_roles("station-he-two", ROLES).using_air_exclusively(),
        &[Group::built(&[(DUT, &["speed"]), (OTHER, &["speed"])], &CASES).leasing(&NEEDS)],
    )
}

/// A station that has joined, on the board of its role.
struct Station {
    role: &'static str,
    joined: Joined,
}

/// Whether the router counts meanwhile.
#[derive(Clone, Copy)]
enum Router {
    Counts,
    /// So a row says whether the count itself changes what the router sends.
    DoesNot,
}

/// Which way the datagrams of a row go, of all its stations at once.
#[derive(Clone, Copy)]
enum Ways {
    /// This host's to them, more to each than the air carries to both.
    To,
    /// Theirs, each as fast as it goes.
    From,
    /// Both.
    Both,
}

/// The stations of a row, the way of its datagrams, and what the router does beside.
type Row = (&'static [&'static str], Ways, Router);

fn to_two(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ROWS: [Row; 4] = [
        (&[DUT], Ways::To, Router::Counts),
        (&[OTHER], Ways::To, Router::Counts),
        (&[DUT, OTHER], Ways::To, Router::Counts),
        (&[DUT], Ways::To, Router::DoesNot),
    ];
    forth_and_back(cx, &ROWS)
}

/// A Trigger asks for what a station has to send, so here they have.
fn from_two(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ROWS: [Row; 4] = [
        (&[DUT], Ways::From, Router::Counts),
        (&[OTHER], Ways::From, Router::Counts),
        (&[DUT, OTHER], Ways::From, Router::Counts),
        (&[DUT, OTHER], Ways::Both, Router::Counts),
    ];
    forth_and_back(cx, &ROWS)
}

fn forth_and_back(cx: &mut Cx<'_>, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let mut stations = Vec::new();
    for role in [DUT, OTHER] {
        names_to(cx, role, &network, Security::Wpa3, network.passphrase())?;
        joins_at(cx, role, LINK)?;
        let address = leases_at(cx, role, LINK)?;
        let own = Eui48::new(stands_at(cx, role)?.own);
        let joined = Joined::of(cx, &format!("{role}-"), own, address, 20)?;
        stations.push(Station { role, joined });
    }
    let fell = |cx: &mut Cx<'_>| -> Result<Vec<u32>, Failure> {
        [DUT, OTHER]
            .into_iter()
            .map(|role| stands_at(cx, role).map(|stands| stands.interrupted))
            .collect()
    };
    let before = fell(cx)?;
    for (number, of) in rows.iter().chain(rows.iter().rev()).enumerate() {
        let told = row(cx, &stations, number, *of)?;
        cx.measure(format!("row-{number}"), told);
    }
    let now = fell(cx)?;
    for role in [DUT, OTHER] {
        leaves_at(cx, role)?;
    }
    check(now == before, format!("a link fell: {before:?}, {now:?}"))
}

/// The datagrams of a row go, for its time.
fn row(
    cx: &mut Cx<'_>,
    stations: &[Station],
    number: usize,
    (roles, ways, router): Row,
) -> Result<Value, Failure> {
    let named = |what: &str| format!("row-{number}-{what}");
    let counts = match router {
        Router::Counts => Some(Network::counts_shared(cx, &named("shared"))?),
        Router::DoesNot => None,
    };
    let ear = Listens::to_headers(cx, &named("ear.pcap"))?;
    let of_row = || {
        stations
            .iter()
            .filter(|station| roles.contains(&station.role))
    };
    let mut before = Vec::new();
    for Station { role, joined } in of_row() {
        before.push(Network::link(
            cx,
            &named(&format!("{role}-begins")),
            joined.own,
        )?);
    }
    let mut ends = Vec::new();
    for station in of_row() {
        ends.push(match ways {
            Ways::To => None,
            Ways::From | Ways::Both => Some(opens(&station.joined.socket)?),
        });
    }
    let mut posted = Vec::new();
    for (Station { role, .. }, own) in of_row().zip(ends) {
        let asked = match (ways, own) {
            (Ways::To, _) | (_, None) => moves(Way::FromTheHost),
            (Ways::From, Some(own)) => way_to(own, Goes::One),
            (Ways::Both, Some(own)) => way_to(own, Goes::Both(None)),
        };
        posted.push(cx.device(role)?.post(asked)?);
    }
    let went: Vec<_> = std::thread::scope(|scope| {
        let senders: Vec<_> = of_row()
            .map(|station| scope.spawn(move || this_host(&station.joined.socket, ways)))
            .collect();
        senders.into_iter().map(|sender| sender.join()).collect()
    });
    let mut each = serde_json::Map::new();
    for (((Station { role, joined }, posted), went), before) in
        of_row().zip(posted).zip(went).zip(before)
    {
        let ((went, unsent), (came, octets, us)) =
            went.map_err(|_| Failure::Defect("the sender of this host ended".to_owned()))?;
        let moved = moved(cx.device(role)?.wait(posted, BEHIND)?)?;
        let behind = Network::link(cx, &named(&format!("{role}-ends")), joined.own)?;
        each.insert(
            (*role).to_owned(),
            json!({
                "device": told(&moved),
                "mbit_per_s": mbit(moved.octets.into(), moved.us.into()),
                "came_here": came,
                "mbit_per_s_here": mbit(octets, us),
                "at_it_meanwhile": moved.meanwhile,
                "went": went,
                "unsent": unsent,
                "sent_again": behind.tx_retries.saturating_sub(before.tx_retries),
                "failed": behind.tx_failed.saturating_sub(before.tx_failed),
                "last_rate": behind.tx_bitrate.as_ref().map(|rate| &rate.text),
                "the_router_hears_dbm": behind.signal_avg_dbm,
                "channel": channel(&before, &behind),
                "refused": moved.refused.map(|refused| format!("{refused:?}")),
            }),
        );
    }
    let own: Vec<_> = stations.iter().map(|station| station.joined.own).collect();
    let heard = ear.ends_with_levels_of(&own)?;
    let shared = counts
        .map(|counts| {
            serde_json::from_value::<SharedPpdus>(counts.end(END)?.result).map_err(|error| {
                Failure::NotJudged(
                    Cause::Stand,
                    format!("the router's count of its PPDUs: {error}"),
                )
            })
        })
        .transpose()?;
    let heard: serde_json::Map<_, _> = stations
        .iter()
        .zip(heard)
        .map(|(station, levels)| (station.role.to_owned(), json!(levels)))
        .collect();
    Ok(json!({
        "to": roles,
        "ways": match ways {
            Ways::To => "to them",
            Ways::From => "from them",
            Ways::Both => "both ways",
        },
        "stations": each,
        "the_routers_he_ppdus": shared,
        "the_ear": heard,
    }))
}

/// This host's part of a row: how many datagrams went and how many of them it refused, and what came to it.
fn this_host(socket: &UdpSocket, ways: Ways) -> ((u32, u32), (u64, u64, u128)) {
    let sends = |whole| paced(socket, (FLOOD, OCTETS), whole);
    match ways {
        Ways::To => (
            sends(LASTS.saturating_add(Duration::from_millis(500))),
            (0, 0, 0),
        ),
        Ways::From => ((0, 0), counted(socket)),
        Ways::Both => std::thread::scope(|scope| {
            // The device begins behind the first echo, which its question follows.
            let went = scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                sends(NINE)
            });
            let came = counted(socket);
            (went.join().unwrap_or((0, 0)), came)
        }),
    }
}

/// How long a device may take to answer behind its time, and the router to end its count.
const BEHIND: Duration = Duration::from_secs(10);
const END: Duration = Duration::from_secs(40);
