//! Two stations of HE in one network of the router's, on two boards: whether the router sends both in one PPDU, whether it
//! asks them for an uplink by a Trigger, and what each receives then. One join a case; the rows go forth and back, by
//! which a change of the air shows itself. The second may be a person's phone, a station that is not ours.

use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use oer_hil_host_harness::{
    Case, Cause, Cx, Failure, Group, Main, Need, Operating, Role, Scenario, check,
};
use oer_hil_services_station::{Request, Security, Way};
use oer_lab_records::{
    readiness::PHONE,
    router::{HeBasicSet, RouterSecurity, SharedPpdus},
};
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
use crate::turns::{PROTOCOL, VENDORS, comes};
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

/// The cases with a phone as the second station, and one board.
const WITH_A_PHONE: [Case; 1] = [Case {
    name: "the-router-to-a-phone-too",
    within: Duration::from_secs(480),
    run: to_a_phone_too,
}];

/// MEASURE: the phone's lease.
pub const THE_PHONE: &str = PHONE;

/// MEASURE: the case of the phone's own network.
const OF_A_PHONE: [Case; 1] = [Case {
    name: "a-phone-is-the-access-point",
    within: Duration::from_secs(150),
    run: of_a_phone,
}];

const PHONE_NEEDS: [Need; 4] = {
    let [router, laptop, air] = NEEDS;
    [router, laptop, air, Need::Exclusive(PHONE)]
};

pub fn with_a_phone() -> Main {
    oer_hil_host_harness::main(
        &Scenario::new("station-he-phone", IMAGE, &[Request::KEYS]).using_air_exclusively(),
        &[
            Group::built(&[(DUT, &["speed"])], &WITH_A_PHONE).leasing(&PHONE_NEEDS),
            Group::built(&[(DUT, &["speed"])], &OF_A_PHONE)
                .leasing(crate::network::needs_the_phones_air()),
        ],
    )
}

/// The case with the vendor's receiver on both boards.
const THE_VENDORS: [Case; 1] = [Case {
    name: "the-router-to-two-of-the-vendors",
    within: Duration::from_secs(600),
    run: to_two_of_the_vendors,
}];

pub fn of_the_vendors() -> Main {
    oer_hil_host_harness::main(
        &Scenario::with_roles("station-he-two-vendors", ROLES)
            .using_air_exclusively()
            .visited_by(VENDORS),
        &[Group::built(&[(DUT, &["speed"]), (OTHER, &["speed"])], &THE_VENDORS).leasing(&NEEDS)],
    )
}

/// Both boards have the vendor's receiver, each as it is left to itself but for its HE-MCSs. Nothing is asked of either
/// while the other is there: the router's counts say what it sent and what of it was not acknowledged.
fn to_two_of_the_vendors(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ROWS: [&[&str]; 6] = [
        &[DUT],
        &[OTHER],
        &[DUT, OTHER],
        &[DUT, OTHER],
        &[OTHER],
        &[DUT],
    ];
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let mut one = cx.guest(DUT, PROTOCOL)?;
    let first = comes(&mut one, "dut-", &network, LEFT_ALONE)?;
    let mut another = one.case().guest(OTHER, PROTOCOL)?;
    let second = comes(&mut another, "other-", &network, LEFT_ALONE)?;
    let stations = [(DUT, first), (OTHER, second)].map(|(role, joined)| Station { role, joined });
    for (number, roles) in ROWS.into_iter().enumerate() {
        let told = row_of_the_vendors(another.case(), &stations, number, roles)?;
        another.case().measure(format!("row-{number}"), told);
    }
    another.ends()?;
    one.ends()
}

/// The vendor's own abilities, the reception of STBC among them.
const LEFT_ALONE: &str = "he20-stbc";

fn row_of_the_vendors(
    cx: &mut Cx<'_>,
    stations: &[Station],
    number: usize,
    roles: &[&str],
) -> Result<Value, Failure> {
    let named = |what: &str| format!("row-{number}-{what}");
    let counts = Network::counts_shared(cx, &named("shared"))?;
    let ear = Listens::to_headers(cx, &named("ear.pcap"))?;
    let of_row = || {
        stations
            .iter()
            .filter(|station| roles.contains(&station.role))
    };
    let mut before = Vec::new();
    for Station { role, joined } in of_row() {
        let name = named(&format!("{role}-begins"));
        before.push(Network::link(cx, &name, joined.own)?);
    }
    std::thread::scope(|scope| {
        for Station { joined, .. } in of_row() {
            scope.spawn(|| paced(&joined.socket, (FLOOD, OCTETS), LASTS));
        }
    });
    let mut each = serde_json::Map::new();
    for (Station { role, joined }, before) in of_row().zip(before) {
        let behind = Network::link(cx, &named(&format!("{role}-ends")), joined.own)?;
        each.insert(
            (*role).to_owned(),
            json!({
                "sent_again": behind.tx_retries.saturating_sub(before.tx_retries),
                "failed": behind.tx_failed.saturating_sub(before.tx_failed),
                "last_rate": behind.tx_bitrate.as_ref().map(|rate| &rate.text),
                "the_router_hears_dbm": behind.signal_avg_dbm,
                "channel": channel(&before, &behind),
            }),
        );
    }
    let own: Vec<_> = stations.iter().map(|station| station.joined.own).collect();
    let heard = ear.ends_with_levels_of(&own)?;
    let heard: serde_json::Map<_, _> = stations
        .iter()
        .zip(heard)
        .map(|(station, levels)| (station.role.to_owned(), json!(levels)))
        .collect();
    Ok(json!({
        "to": roles,
        "stations": each,
        "the_routers_he_ppdus": shared(counts)?,
        "the_ear": heard,
    }))
}

/// The end of the router's count.
fn shared(counts: Operating) -> Result<SharedPpdus, Failure> {
    serde_json::from_value(counts.end(END)?.result).map_err(|error| {
        let why = format!("the router's count of its PPDUs: {error}");
        Failure::NotJudged(Cause::Stand, why)
    })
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

/// The port of the phone to which this host sends. Nothing on it listens there: what counts is the air.
const DISCARD: u16 = 9;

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

/// The phone is there for the rows alone, in which this host sends to it. It says nothing of what came to it, so the
/// router's count is what tells of it: that it takes HE, by the row in which it is alone.
fn to_a_phone_too(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ROWS: [(&[&str], bool); 6] = [
        (&[DUT], false),
        (&[], true),
        (&[DUT], true),
        (&[DUT], true),
        (&[], true),
        (&[DUT], false),
    ];
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let stations = [joins(cx, DUT, &network)?];
    let address = network.joined_by_the_phone(cx)?;
    let phone = sends_to(address)?;
    let before = stands_at(cx, DUT)?.interrupted;
    for (number, (roles, with_it)) in ROWS.into_iter().enumerate() {
        let of = (roles, Ways::To, Router::Counts);
        let told = row(cx, &stations, number, of, with_it.then_some(&phone))?;
        cx.measure(format!("row-{number}"), told);
    }
    network.forgotten_by_the_phone(cx)?;
    let now = stands_at(cx, DUT)?.interrupted;
    leaves_at(cx, DUT)?;
    check(now == before, format!("the link fell: {before}, {now}"))
}

/// A socket of this host's towards `address`.
fn sends_to(address: Ipv4Addr) -> Result<UdpSocket, Failure> {
    let opened = || {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.connect((address, DISCARD))?;
        Ok(socket)
    };
    opened().map_err(|error: std::io::Error| {
        Failure::NotJudged(Cause::Stand, format!("a socket towards the phone: {error}"))
    })
}

fn joins(cx: &mut Cx<'_>, role: &'static str, network: &Network) -> Result<Station, Failure> {
    names_to(cx, role, network, Security::Wpa3, network.passphrase())?;
    joins_at(cx, role, LINK)?;
    let address = leases_at(cx, role, LINK)?;
    let own = Eui48::new(stands_at(cx, role)?.own);
    let joined = Joined::of(cx, &format!("{role}-"), own, address, 20)?;
    Ok(Station { role, joined })
}

fn forth_and_back(cx: &mut Cx<'_>, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let mut stations = Vec::new();
    for role in [DUT, OTHER] {
        stations.push(joins(cx, role, &network)?);
    }
    let fell = |cx: &mut Cx<'_>| -> Result<Vec<u32>, Failure> {
        [DUT, OTHER]
            .into_iter()
            .map(|role| stands_at(cx, role).map(|stands| stands.interrupted))
            .collect()
    };
    let before = fell(cx)?;
    for (number, of) in rows.iter().chain(rows.iter().rev()).enumerate() {
        let told = row(cx, &stations, number, *of, None)?;
        cx.measure(format!("row-{number}"), told);
    }
    let now = fell(cx)?;
    for role in [DUT, OTHER] {
        leaves_at(cx, role)?;
    }
    check(now == before, format!("a link fell: {before:?}, {now:?}"))
}

/// The datagrams of a row go, for its time; to `phone` too, where there is one.
fn row(
    cx: &mut Cx<'_>,
    stations: &[Station],
    number: usize,
    (roles, ways, router): Row,
    phone: Option<&UdpSocket>,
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
    let (went, to_the_phone) = std::thread::scope(|scope| {
        let senders: Vec<_> = of_row()
            .map(|station| scope.spawn(move || this_host(&station.joined.socket, ways)))
            .collect();
        let to_it =
            phone.map(|socket| scope.spawn(move || paced(socket, (FLOOD, OCTETS), TO_THEM)));
        let went: Vec<_> = senders.into_iter().map(|sender| sender.join()).collect();
        (went, to_it.map(|sender| sender.join()))
    });
    let to_the_phone = to_the_phone
        .transpose()
        .map_err(|_| Failure::Defect("the phone's sender of this host ended".to_owned()))?;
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
    let shared = counts.map(shared).transpose()?;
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
        "phone": to_the_phone.map(|(went, unsent)| json!({"went": went, "unsent": unsent})),
        "the_routers_he_ppdus": shared,
        "the_ear": heard,
    }))
}

/// This host's part of a row: how many datagrams went and how many of them it refused, and what came to it.
fn this_host(socket: &UdpSocket, ways: Ways) -> ((u32, u32), (u64, u64, u128)) {
    let sends = |whole| paced(socket, (FLOOD, OCTETS), whole);
    match ways {
        Ways::To => (sends(TO_THEM), (0, 0, 0)),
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

/// How long this host sends to them: past the end of the devices' own time.
const TO_THEM: Duration = LASTS.saturating_add(Duration::from_millis(500));
/// How long a device may take to answer behind its time, and the router to end its count.
const BEHIND: Duration = Duration::from_secs(10);
const END: Duration = Duration::from_secs(40);

/// MEASURE (tasks/772, 7): a script for the phone, over `adb`'s standard input, and what it printed.
fn the_phone(script: &str) -> Result<String, Failure> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    let wrong = |why: String| Failure::NotJudged(Cause::Stand, why);
    let mut shell = Command::new("adb")
        .arg("shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| wrong(format!("adb: {error}")))?;
    if let Some(mut input) = shell.stdin.take() {
        input
            .write_all(script.as_bytes())
            .map_err(|error| wrong(format!("adb: {error}")))?;
    }
    let said = shell
        .wait_with_output()
        .map_err(|error| wrong(format!("adb: {error}")))?;
    Ok(String::from_utf8_lossy(&said.stdout).into_owned())
}

/// MEASURE: the phone's address in the network of `own`, told nowhere.
fn phones_address([a, b, c, _]: [u8; 4]) -> Result<Option<[u8; 4]>, Failure> {
    let said = the_phone("ip -o -4 addr show </dev/null\n")?;
    Ok(said
        .split_whitespace()
        .filter_map(|word| word.split('/').next()?.parse::<Ipv4Addr>().ok())
        .map(|address| address.octets())
        .find(|[x, y, z, last]| [x, y, z] == [&a, &b, &c] && *last != 255))
}

/// MEASURE: a network of a phone's own, and what it does with a station that says it is an SU beamformee. No address and no
/// name of the phone's is told.
fn of_a_phone(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_station::{
        Connect, DatagramsMoved, MoveDatagrams, NameNetwork, Named, Read, ReadRefused, Way,
    };
    // The name and the password are the phone's owner's: they come by the environment and are told nowhere.
    let given = |name: &str| {
        std::env::var(name)
            .map_err(|_| Failure::NotJudged(Cause::Stand, format!("{name} is not given")))
    };
    let (name, password) = (given("OER_PHONE_NAME")?, given("OER_PHONE_PASSWORD")?);
    let ear = Listens::on(cx, "phone.pcap", crate::network::phone_channel())?;
    let long = |_| Failure::Defect("a name is too long".to_owned());
    let named = NameNetwork {
        name: heapless::Vec::from_slice(name.as_bytes()).map_err(long)?,
        password: heapless::Vec::from_slice(password.as_bytes()).map_err(long)?,
        security: Security::Wpa2,
    };
    let taken = cx.device(DUT)?.call(named, Duration::from_secs(20))?;
    check(matches!(taken, Named::Taken { .. }), format!("{taken:?}"))?;
    let connected = cx.device(DUT)?.call(Connect, Duration::from_secs(40))?;
    cx.measure("connected", json!(format!("{connected:?}")));
    for second in 0..3 {
        // The board asks the phone for echoes, where it has an address, and the phone's answers come to it.
        let own = cx.device(DUT)?.call(Read, Duration::from_secs(5))?.address;
        let gateway = own.map(phones_address).transpose()?.flatten();
        if let Some(address) = gateway {
            let asked = MoveDatagrams {
                way: Way::ToTheHost { address, port: 7 },
                octets: 1_400,
                ms: 12_000,
                kbit_per_s: Some(4_000),
            };
            let moved = cx.device(DUT)?.call(asked, Duration::from_secs(20))?;
            let told = match moved {
                DatagramsMoved::Moved(moved) => json!(moved.datagrams),
                other => json!(format!("{other:?}")),
            };
            cx.measure(format!("asked-{second}"), told);
        } else {
            std::thread::sleep(Duration::from_secs(12));
        }
        let refused = cx.device(DUT)?.call(ReadRefused, Duration::from_secs(5))?;
        let stands = cx.device(DUT)?.call(Read, Duration::from_secs(5))?;
        cx.measure(
            format!("behind-{second}"),
            json!({ "words": format!("{refused:?}"), "link": format!("{:?}", stands.link),
                "address": stands.address.is_some(), "interrupted": stands.interrupted }),
        );
    }
    let _file = ear.octets()?;
    Ok(())
}
