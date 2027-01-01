//! Stations of ours on an access point of ours: one of HE, and one of HT alone beside it.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{BEHIND, LASTS, mbit, moved, moves, told};
use oer_hil_host_echo::traffic::ECHO;
use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Role, Scenario, check};
use oer_hil_services_access_point::Security;
use oer_hil_services_link::{Host, MoveDatagrams, Moved, Others, Way as Goes};
use oer_hil_services_station::{
    Connect, Connected, Disconnect, Disconnected, Protection, Read, Stands,
};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::he::Air;
use crate::network::{ACCESS_POINT, KEPT_OF_A_STREAM, NEEDS, Network, heard, the_router_listens};
use crate::{ANSWER, DUT, LOOK, awaits, ends, halts, none_lost, refused, stands};

/// The board of the station that has HE, and that of the one of HT alone.
const HE: &str = "he";
const HT: &str = "ht";
const STATION: [&[oer_protocols_host_link_wire::Key]; 2] = [
    oer_hil_services_link::Request::KEYS,
    oer_hil_services_station::Request::KEYS,
];
const ROLES: &[Role] = &[
    Role::new(
        DUT,
        "hil-access-point-two-harts",
        &[
            oer_hil_services_link::Request::KEYS,
            oer_hil_services_access_point::Request::KEYS,
        ],
    ),
    Role::new(HE, "hil-station-he", &STATION),
    Role::new(HT, "hil-station", &STATION),
];
const CASES: [Case; 2] = [
    Case {
        name: "ours-by-he",
        within: Duration::from_secs(300),
        run: by_he,
    },
    Case {
        name: "one-of-ht-beside-one-of-he",
        within: Duration::from_secs(480),
        run: beside,
    },
];

/// The program of the scenario `name`.
pub fn main(name: &'static str) -> Main {
    let scenario = Scenario::with_roles(name, ROLES).using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[(DUT, &[]), (HE, &[]), (HT, &[])], &CASES).leasing(&NEEDS)],
    )
}

/// How long a link and a lease may take.
const COMES: Duration = Duration::from_secs(20);

/// The station with HE joins, and ten seconds of datagrams go each way, by HE.
fn by_he(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let station = Station::joins(cx, &network, HE)?;
    let row = Row::of(cx, "ours", &[&station])?;
    row.tells(cx);
    let lost = refused(cx)?;
    station.leaves(cx)?;
    halts(cx)?;
    ends(cx)?;
    none_lost(&lost)?;
    row.goes_by_its_format()
}

/// Both are on the network: each has its streams alone, then both at once, and alone again. Each goes by its own format, and
/// at once neither is left without its part.
fn beside(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (network, _) = Network::named(cx, Security::Wpa3)?;
    network.serves(cx)?;
    let he = Station::joins(cx, &network, HE)?;
    let ht = Station::joins(cx, &network, HT)?;
    awaits(cx, |now| now.iter().count() == 2)?;
    let mut rows = Vec::new();
    for (name, of) in [
        ("he", &[&he][..]),
        ("ht", &[&ht]),
        ("both", &[&he, &ht]),
        ("ht-again", &[&ht]),
        ("he-again", &[&he]),
    ] {
        let row = Row::of(cx, name, of)?;
        row.tells(cx);
        rows.push(row);
    }
    let lost = refused(cx)?;
    let now = crate::clients(cx)?;
    ht.leaves(cx)?;
    he.leaves(cx)?;
    halts(cx)?;
    ends(cx)?;
    none_lost(&lost)?;
    check(
        now.iter().count() == 2 && now.joined.wrapping_sub(now.left) == 2,
        format!("one of them went: {now:?}"),
    )?;
    rows.iter().try_for_each(Row::goes_by_its_format)
}

/// A station of ours on the network.
struct Station {
    role: &'static str,
    own: Eui48,
    address: Ipv4Addr,
}

impl Station {
    /// It joins as an application has it do, and leases its address of the access point.
    fn joins(cx: &mut Cx<'_>, network: &Network, role: &'static str) -> Result<Self, Failure> {
        // The link of a case that failed may stand yet; without one it is told so.
        let _stood: Disconnected = cx.device(role)?.call(Disconnect, ANSWER)?;
        network.names_to(cx, role)?;
        let begun = Instant::now();
        let connected = cx.device(role)?.call(Connect, COMES)?;
        let Connected::Linked(linked) = connected else {
            return Err(Failure::Fail(format!("{role} did not join: {connected:?}")));
        };
        let linked_ms = begun.elapsed().as_millis();
        let (stands, address) = Self::leases(cx, role)?;
        cx.measure(
            format!("{role}-joined"),
            json!({
                "linked_ms": linked_ms,
                "leased_us": stands.leased_us.saturating_sub(stands.linked_us),
                "link": format!("{linked:?}"),
                "failures": stands.failures,
            }),
        );
        check(
            matches!(linked.protection, Protection::Rsn { .. }),
            format!("{role}: {linked:?}"),
        )?;
        Ok(Self {
            role,
            own: Eui48::new(stands.own),
            address,
        })
    }

    fn leases(cx: &mut Cx<'_>, role: &str) -> Result<(Stands, Ipv4Addr), Failure> {
        let begun = Instant::now();
        let [a, b, c, _] = ACCESS_POINT.octets();
        loop {
            let now = cx.device(role)?.call(Read, ANSWER)?;
            if let Some(address) = now.address
                && address.starts_with(&[a, b, c])
            {
                return Ok((now, address.into()));
            }
            if begun.elapsed() > COMES {
                return Err(Failure::Fail(format!("{role} has no address: {now:?}")));
            }
            std::thread::sleep(LOOK);
        }
    }

    fn host(&self) -> Host {
        Host {
            address: self.address.octets(),
            port: ECHO,
        }
    }

    fn leaves(&self, cx: &mut Cx<'_>) -> Result<(), Failure> {
        let left = cx.device(self.role)?.call(Disconnect, ANSWER)?;
        check(
            left == Disconnected::Done,
            format!("{} left: {left:?}", self.role),
        )
    }
}

/// The one that takes does so for longer than the other sends: a datagram that came outside of its window would go back as an
/// echo, and so for ever.
fn takes(way: Goes) -> MoveDatagrams {
    let lasts = LASTS.saturating_add(Duration::from_secs(2));
    MoveDatagrams {
        ms: u32::try_from(lasts.as_millis()).unwrap_or(u32::MAX),
        ..moves(way)
    }
}

/// What came of `octets` in the time that the other sent, in Mbit/s.
fn speed(datagrams: u32) -> f64 {
    let octets = u64::from(datagrams).saturating_mul(oer_hil_host_echo::link::OCTETS.into());
    mbit(octets, LASTS.as_micros()).unwrap_or(0.0)
}

/// What one station had of ten seconds each way.
struct Had {
    role: &'static str,
    to_it: f64,
    from_it: f64,
    air: Air,
}

/// Ten seconds of datagrams to the stations of it, as fast as they go, then as many from them.
struct Row {
    name: &'static str,
    had: Vec<Had>,
    told: Value,
}

impl Row {
    fn of(cx: &mut Cx<'_>, name: &'static str, of: &[&Station]) -> Result<Self, Failure> {
        let own = Eui48::new(stands(cx)?.own);
        let listens = the_router_listens(cx, &format!("{name}.pcap"), KEPT_OF_A_STREAM)?;
        let (sent, to_them) = Self::to_them(cx, of)?;
        let (took, from_them) = Self::from_them(cx, of)?;
        let file = heard(listens)?;
        let mut had = Vec::new();
        for (station, (to_it, from_it)) in of.iter().zip(to_them.iter().zip(from_them)) {
            had.push(Had {
                role: station.role,
                to_it: speed(to_it.datagrams),
                from_it: speed(from_it),
                air: Air::of(&file, own, station.own)?,
            });
        }
        let told = json!({
            "the_access_point_sent": told(&sent),
            "the_stations_took": to_them.iter().map(told).collect::<Vec<_>>(),
            "the_access_point_took": told(&took),
        });
        Ok(Self { name, had, told })
    }

    /// What the access point sent, and what each took.
    fn to_them(cx: &mut Cx<'_>, of: &[&Station]) -> Result<(Moved, Vec<Moved>), Failure> {
        let way = match of {
            [one] => {
                let Host { address, port } = one.host();
                Goes::ToTheHost { address, port }
            }
            [one, other] => Goes::ToTwo {
                hosts: [one.host(), other.host()],
            },
            _ => return Err(Failure::Defect("a row has one station or two".to_owned())),
        };
        let mut posted = Vec::new();
        for station in of {
            posted.push(cx.device(station.role)?.post(takes(Goes::FromTheHost))?);
        }
        let sends = cx.device(DUT)?.post(moves(way))?;
        let within = LASTS.saturating_add(BEHIND);
        let sent = moved(cx.device(DUT)?.wait(sends, within)?)?;
        let mut took = Vec::new();
        for (station, posted) in of.iter().zip(posted) {
            took.push(moved(cx.device(station.role)?.wait(posted, within)?)?);
        }
        Ok((sent, took))
    }

    /// What the access point took, and how many datagrams of it were each one's.
    fn from_them(cx: &mut Cx<'_>, of: &[&Station]) -> Result<(Moved, Vec<u32>), Failure> {
        let way = match of {
            [_, other] => Goes::FromTwo {
                second: other.address.octets(),
            },
            _ => Goes::FromTheHost,
        };
        let took = cx.device(DUT)?.post(takes(way))?;
        let sends = moves(Goes::ToTheHost {
            address: ACCESS_POINT.octets(),
            port: ECHO,
        });
        let mut posted = Vec::new();
        for station in of {
            posted.push(cx.device(station.role)?.post(sends)?);
        }
        let within = LASTS.saturating_add(BEHIND);
        for (station, posted) in of.iter().zip(posted) {
            moved(cx.device(station.role)?.wait(posted, within)?)?;
        }
        let took = moved(cx.device(DUT)?.wait(took, within)?)?;
        let of_each = match took.others {
            Others::Second { datagrams, .. } => vec![took.datagrams, datagrams],
            Others::None | Others::Meanwhile(_) => vec![took.datagrams],
        };
        Ok((took, of_each))
    }

    fn tells(&self, cx: &mut Cx<'_>) {
        let of_each = self
            .had
            .iter()
            .map(|had| {
                let Had {
                    to_it,
                    from_it,
                    air,
                    ..
                } = had;
                let told = json!({ "to_it": to_it, "from_it": from_it, "air": format!("{air:?}") });
                (had.role.to_owned(), told)
            })
            .collect::<serde_json::Map<_, _>>();
        cx.measure(
            format!("row-{}", self.name),
            json!({ "mbit_per_s": of_each, "devices": self.told }),
        );
    }

    /// The station of HE has HE alone both ways, and the one of HT has none of it. Each had data both ways.
    fn goes_by_its_format(&self) -> Result<(), Failure> {
        self.had.iter().try_for_each(|had| {
            let by_its_own = if had.role == HE {
                had.air.is_he()
            } else {
                had.air.has_no_he()
            };
            check(
                by_its_own && had.to_it > 1.0 && had.from_it > 1.0,
                format!(
                    "{}, {}: {:.1} to it and {:.1} from it, {:?}",
                    self.name, had.role, had.to_it, had.from_it, had.air
                ),
            )
        })
    }
}
