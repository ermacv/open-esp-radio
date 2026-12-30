//! The vendor's receiver beside ours: the same board in the same place and the same network of the router, by turns, each
//! turn one image and one join, over the same rows ([`crate::held`]).

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::ops::RangeInclusive;
use std::time::Duration;

use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Guest, Main, Report, Scenario, check};
use oer_hil_services_station::{Request, Security};
use oer_lab_records::router::{HeBasicSet, HeGuard, RouterSecurity};
use oer_portable_values_power::Dbm;
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::he::demanding;
use crate::held::{self, OWN, Receives, Row, at, below};
use crate::limit::{self, LIMITS};
use crate::measured::{FLOOD, Joined, LASTS, OCTETS, RouterBeside, io, mbit, paced_with};
use crate::network::{CHANNEL, Listens, NEEDS, Network};
use crate::station::{DUT, joins, leases, names, stands};
use crate::{LINK, leaves};

/// The vendor's receiver of the laboratory (`lab/peers/esp32s31-wifi-udp-rx`), and the protocol that it speaks.
const VENDORS: &str = "wifi-udp-rx-fast-peer";
const PROTOCOL: u32 = 5;

/// The most that the vendor's sends, in quarters of a dBm: 16.5 dBm, the step of its table below the 17 that ours keeps to.
/// The next is 18, which with the antenna's gain goes over the rule.
const POWER: u8 = 66;

const CASES: [Case; 5] = [
    Case {
        name: "by-turns",
        within: Duration::from_secs(1_800),
        run: by_turns,
    },
    Case {
        name: "by-turns-weaker",
        within: Duration::from_secs(2_400),
        run: by_turns_weaker,
    },
    Case {
        name: "a-place-for-the-limit",
        within: Duration::from_secs(1_200),
        run: a_place_for_the_limit,
    },
    Case {
        name: "by-turns-to-the-limit",
        within: Duration::from_secs(3_600),
        run: by_turns_to_the_limit,
    },
    Case {
        name: "the-vendors-with-stbc",
        within: Duration::from_secs(600),
        run: with_stbc,
    },
];

pub fn main() -> Main {
    let scenario = Scenario::new("station-he-by-turns", "hil-station-he", &[Request::KEYS])
        .using_air_exclusively()
        .visited_by(VENDORS);
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[("dut", &["speed"])], &CASES).leasing(&NEEDS)],
    )
}

fn by_turns(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let nine = at(9, HeGuard::Ns800);
    turns_of(cx, &[OWN, nine, below(OWN, 9), below(nine, 9)])
}

/// The two receivers at the weakest that the router's power makes of the signal. Held rates alone: what the router
/// loses in its own way changes from one join to the next.
fn by_turns_weaker(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (seven, nine) = (at(7, HeGuard::Ns800), at(9, HeGuard::Ns800));
    let rows = [5, 3, 1].map(|dbm| [below(seven, dbm), below(nine, dbm)]);
    turns_of(cx, rows.as_flattened())
}

/// The two of `rows` in a network of their own.
fn turns_of(cx: &mut Cx<'_>, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    turns_in(cx, &network, rows).map(drop)
}

/// Ours and the vendor's, twice, where the vendor's says of itself what ours says: what each told in its two turns.
fn turns_in(
    cx: &mut Cx<'_>,
    network: &Network,
    rows: &[Row],
) -> Result<[[Vec<Value>; 2]; 2], Failure> {
    let mut turn = |turn: u8| {
        let ours = ours(cx, &format!("ours-{turn}-"), network, rows)?;
        let vendors = the_vendors(cx, &format!("vendors-{turn}-"), network, ("he20", rows))?;
        Ok::<_, Failure>((ours, vendors))
    };
    let (ours_1, vendors_1) = turn(1)?;
    let (ours_2, vendors_2) = turn(2)?;
    Ok([[ours_1, ours_2], [vendors_1, vendors_2]])
}

/// The vendor's as it is left to itself but for its HE-MCSs: it says that it receives STBC.
fn with_stbc(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let rows = [OWN, below(OWN, 9)];
    the_vendors(cx, "vendors-", &network, ("he20-stbc", &rows)).map(drop)
}

/// The levels, in dBm, at which the router's beacons come to a board that is placed for its limit, while the router sends
/// by its own power: its frames of a held rate come some 5 dB weaker, at -62 to -66.
const PLACED: RangeInclusive<i32> = -61..=-57;
/// It is placed once the level has stood there so many readings in a row, a second apart; and how many there are at most.
const STANDS: u32 = 15;
const READINGS: u32 = 900;

/// A person moves the board, or the metal about it, and reads the level here, a line a second.
fn a_place_for_the_limit(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    visits(cx, "place-", &network, "he20", |vendors| {
        let mut stood = 0_u32;
        for _ in 0..READINGS {
            let reports = vendors.guest.ask("LEVEL", ANSWERS)?;
            let level: i32 = one(&reports, "LEVEL")?
                .parsed("rssi")
                .ok_or_else(|| lacks("LEVEL"))?;
            let (says, now) = placed(level);
            stood = if now { stood.saturating_add(1) } else { 0 };
            println!("  {level} dBm: {says}");
            if stood >= STANDS {
                vendors.case().measure("beacons-dbm", json!(level));
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let why = format!("the level never stood at {PLACED:?} dBm");
        Err(Failure::NotJudged(Cause::Stand, why))
    })
}

/// What a person does at `level`, and whether it is right.
fn placed(level: i32) -> (&'static str, bool) {
    if level > *PLACED.end() {
        ("too strong, close it more", false)
    } else if level < *PLACED.start() {
        ("too weak, open it a little", false)
    } else {
        ("right, leave it so", true)
    }
}

/// By how many decibels of the router's power our limit may lie over the vendor's, and how far two turns of one receiver
/// may lie apart for the two to be compared.
const WITHIN: f64 = 2.0;
const REPEATS: f64 = 1.0;

/// The power of the router at which each receiver loses one frame in ten, at three rates: the difference is that of the
/// two sensitivities, since both are the same board in the same place.
fn by_turns_to_the_limit(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let heard = visits(cx, "place-", &network, "he20", |vendors| {
        let mut heard = Vec::new();
        for (number, (mcs, _)) in LIMITS.iter().enumerate() {
            let told = held::held_to(vendors, "place-", number, at(*mcs, HeGuard::Ns800))?;
            vendors
                .case()
                .measure(format!("place-row-{number}"), told.clone());
            heard.push(level_of(&told)?);
        }
        Ok(heard)
    })?;
    let mut rows = Vec::new();
    for ((mcs, limit), heard) in LIMITS.into_iter().zip(heard) {
        let powers = limit::powers(limit, heard);
        if powers.len() < 3 {
            let why = format!(
                "HE-MCS {mcs} comes at {heard:?}, from which the router's power reaches its limit by {} rows of four",
                powers.len()
            );
            return Err(Failure::NotJudged(Cause::Stand, why));
        }
        rows.extend(powers.into_iter().map(|power| (mcs, power)));
    }
    let held: Vec<Row> = rows
        .iter()
        .map(|(mcs, power)| below(at(*mcs, HeGuard::Ns800), *power))
        .collect();
    let told = turns_in(cx, &network, &held)?;
    let mut over = Vec::new();
    for (mcs, _) in LIMITS {
        let [ours, vendors] = told.each_ref().map(|turns| {
            turns.each_ref().map(|told| {
                let forth_and_back = rows.iter().chain(rows.iter().rev());
                let of_it = forth_and_back.zip(told).filter(|((of, _), _)| *of == mcs);
                let counted = of_it.filter_map(|((_, power), told)| counted(*power, told));
                limit::limit(&counted.collect::<Vec<_>>())
            })
        });
        let compared = compared(ours, vendors);
        cx.measure(
            format!("limit-he-mcs-{mcs}"),
            json!({ "ours_dbm": ours, "vendors_dbm": vendors, "ours_over_db": compared }),
        );
        over.push((mcs, compared));
    }
    for (mcs, compared) in over {
        let Some(over) = compared else {
            let why = format!("HE-MCS {mcs}: a turn found no limit, or two of one receiver differ");
            return Err(Failure::NotJudged(Cause::Evidence, why));
        };
        check(
            over <= WITHIN,
            format!("HE-MCS {mcs}: ours needs {over:.1} dB more than the vendor's"),
        )?;
    }
    Ok(())
}

/// How many decibels more ours needs than the vendor's, by the means of two turns each; none where a turn has no limit
/// or the two of one receiver do not repeat.
fn compared(ours: [Option<f64>; 2], vendors: [Option<f64>; 2]) -> Option<f64> {
    let mean = |turns: [Option<f64>; 2]| {
        let [Some(one), Some(other)] = turns else {
            return None;
        };
        ((one - other).abs() <= REPEATS).then_some(f64::midpoint(one, other))
    };
    Some(mean(ours)? - mean(vendors)?)
}

/// The counts of a row at `power`, as `told`.
fn counted(power: u8, told: &Value) -> Option<limit::Row> {
    Some(limit::Row {
        power,
        again: told.get("sent_again")?.as_u64()?,
        came: told.get("came")?.as_u64()?,
    })
}

/// The mean level of the frames of a row, by the vendor's own statistics: tenths of a dBm, whole ones down.
fn level_of(told: &Value) -> Result<Dbm, Failure> {
    let reports = told.get("reports").and_then(Value::as_array);
    let tenths = reports
        .into_iter()
        .flatten()
        .find_map(|report| report.get("mean0")?.as_i64());
    tenths
        .and_then(|tenths| i8::try_from(tenths.div_euclid(10)).ok())
        .map(Dbm::new)
        .ok_or_else(|| lacks("level"))
}

/// What a turn of ours told, row by row, forth and back.
fn ours(
    cx: &mut Cx<'_>,
    turn: &str,
    network: &Network,
    rows: &[Row],
) -> Result<Vec<Value>, Failure> {
    names(cx, network, Security::Wpa3, network.passphrase())?;
    let ear = Listens::to_a_joining(cx, &format!("{turn}air.pcap"))?;
    joins(cx, LINK)?;
    let own = Eui48::new(stands(cx)?.own);
    let heard = ear.ends(own)?;
    cx.measure(format!("{turn}said"), json!(heard.request));
    let address = leases(cx, LINK)?;
    let joined = Joined::at(cx, turn, address, 20)?;
    let before = stands(cx)?;
    let told = held::go(&mut held::Device { cx, joined }, turn, rows)?;
    let now = stands(cx)?;
    leaves(cx)?;
    check(
        now.interrupted == before.interrupted,
        format!("the link fell: {now:?}"),
    )?;
    Ok(told)
}

/// How long the vendor's may take to answer, and to join.
const ANSWERS: Duration = Duration::from_secs(5);
const JOINS: Duration = Duration::from_secs(40);

/// The same of the vendor's, which joins by `format`.
fn the_vendors(
    cx: &mut Cx<'_>,
    turn: &str,
    network: &Network,
    (format, rows): (&str, &[Row]),
) -> Result<Vec<Value>, Failure> {
    visits(cx, turn, network, format, |vendors| {
        held::go(vendors, turn, rows)
    })
}

/// The vendor's is on the board and in the network while it `does`, and goes.
fn visits<T>(
    cx: &mut Cx<'_>,
    turn: &str,
    network: &Network,
    format: &str,
    does: impl FnOnce(&mut Vendors<'_, '_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let mut guest = cx.guest(DUT, PROTOCOL)?;
    let own = address(&guest.ask("SYNC", ANSWERS)?)?;
    let ear = Listens::to_a_joining(guest.case(), &format!("{turn}air.pcap"))?;
    let (name, passphrase) = (network.name(), network.passphrase());
    let joined = guest.ask(
        &format!("JOIN {CHANNEL} {format} {POWER} {name} {passphrase}"),
        JOINS,
    )?;
    let heard = ear.ends(own)?;
    guest
        .case()
        .measure(format!("{turn}said"), json!(heard.request));
    let at: Ipv4Addr = one(&joined, "JOINED")?
        .parsed("ip")
        .ok_or_else(|| lacks("JOINED"))?;
    guest
        .case()
        .measure(format!("{turn}joined"), fields(one(&joined, "JOINED")?));
    let joined = Joined::of(guest.case(), turn, own, at, 20)?;
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
    socket
        .connect(SocketAddrV4::new(joined.address, PORT))
        .map_err(io("a socket"))?;
    let mut vendors = Vendors {
        guest,
        own,
        socket,
        run: 0,
    };
    let told = does(&mut vendors)?;
    vendors.guest.ends()?;
    Ok(told)
}

/// Where the vendor's listens, and what its window has before it and behind it, in milliseconds: the datagrams of this
/// host go through all of it.
const PORT: u16 = 5_001;
const BEFORE: Duration = Duration::from_millis(300);
const BEHIND: Duration = Duration::from_millis(700);

/// The vendor's receiver, which has joined.
struct Vendors<'c, 'a> {
    guest: Guest<'c, 'a>,
    own: Eui48,
    socket: UdpSocket,
    /// The number of its last row, which its datagrams have.
    run: u32,
}

impl<'a> Receives<'a> for Vendors<'_, 'a> {
    fn station(&self) -> Eui48 {
        self.own
    }

    fn case(&mut self) -> &mut Cx<'a> {
        self.guest.case()
    }

    fn takes(&mut self, row: &str) -> Result<Value, Failure> {
        let router = RouterBeside::begins(self.guest.case(), self.own, row)?;
        self.run = self.run.saturating_add(1);
        let run = self.run;
        let [before, window, behind] = [BEFORE, LASTS, BEHIND].map(|span| span.as_millis());
        self.guest.ask(
            &format!("RX {run} {PORT} {before} {window} {behind}"),
            ANSWERS,
        )?;
        // Its window has begun and ends while they go.
        let whole = LASTS.saturating_add(BEFORE.saturating_mul(2));
        let (went, unsent) = paced_with(&self.socket, (FLOOD, OCTETS), whole, |number, text| {
            if let Some(front) = text.first_chunk_mut() {
                *front = header(run, number);
            }
        });
        let reports = self.guest.ask(&format!("REPORT {run}"), ANSWERS)?;
        let received = one(&reports, "RX")?;
        let count = |key: &str| received.parsed::<u64>(key).ok_or_else(|| lacks("RX"));
        let link = one(&reports, "LINK")?;
        check(
            link.field("state") == Some("up") && link.field("disconnects") == Some("0"),
            format!("the vendor's link: {:?}", link.fields),
        )?;
        let reported: Vec<Value> = reports.iter().map(fields).collect();
        let told = json!({
            "mbit_per_s": mbit(count("window_bytes")?, count("window_us")?.into()),
            "went": went,
            "unsent": unsent,
            "lost": count("lost")?,
            "reports": reported,
        });
        router.ends(self.guest.case(), count("datagrams")?, told)
    }
}

/// The octets by which a datagram of `run` with this `number` begins: `OERL`, no flag, the run, the number, and no time.
fn header(run: u32, number: u32) -> [u8; 28] {
    let mut header = [0; 28];
    let fields: [(usize, &[u8]); 3] = [
        (0, b"OERL"),
        (8, &run.to_be_bytes()),
        (12, &u64::from(number).to_be_bytes()),
    ];
    for (from, octets) in fields {
        for (to, octet) in header.iter_mut().skip(from).zip(octets) {
            *to = *octet;
        }
    }
    header
}

/// The report `name` of `reports`.
fn one<'r>(reports: &'r [Report], name: &str) -> Result<&'r Report, Failure> {
    let mut named = reports.iter().filter(|report| report.name == name);
    named.next().ok_or_else(|| lacks(name))
}

fn lacks(name: &str) -> Failure {
    let why = format!("the vendor's receiver told no {name}, or not all of it");
    Failure::NotJudged(Cause::Evidence, why)
}

/// The station address of the report `ADDR`.
fn address(reports: &[Report]) -> Result<Eui48, Failure> {
    let text = one(reports, "ADDR")?.positional(0);
    let octets: Option<Vec<u8>> = text
        .unwrap_or_default()
        .split(':')
        .map(|octet| u8::from_str_radix(octet, 16).ok())
        .collect();
    octets
        .and_then(|octets| octets.try_into().ok())
        .map(Eui48::new)
        .ok_or_else(|| lacks("ADDR"))
}

/// `report` as an object: its numbers as numbers, and its name.
fn fields(report: &Report) -> Value {
    let told = report.fields.iter().filter_map(|field| {
        let (key, value) = field.split_once('=')?;
        let value = value
            .parse::<i64>()
            .map_or_else(|_| json!(value), |number| json!(number));
        Some((key.to_owned(), value))
    });
    let named = [("report".to_owned(), json!(report.name))];
    Value::Object(named.into_iter().chain(told).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_is_placed_where_the_beacons_come_in_the_range_alone() {
        assert_eq!(
            [-56, -57, -61, -62].map(|level| placed(level).1),
            [false, true, true, false]
        );
        assert_ne!(placed(-40).0, placed(-80).0);
    }

    #[test]
    fn two_receivers_are_compared_where_each_repeats_itself() {
        let over = compared([Some(15.0), Some(16.0)], [Some(13.0), Some(13.0)]);
        assert_eq!(over, Some(2.5));
        assert_eq!(compared([Some(15.0), Some(16.5)], [Some(13.0); 2]), None);
        assert_eq!(compared([Some(15.0); 2], [Some(13.0), None]), None);
    }

    #[test]
    fn a_row_has_its_level_from_the_report_that_tells_one() {
        let told = json!({ "reports": [{ "report": "RX" }, { "report": "HWRX", "mean0": -641 }] });
        assert_eq!(level_of(&told).ok(), Some(Dbm::new(-65)));
        assert!(level_of(&json!({ "reports": [] })).is_err());
    }

    fn report(name: &str, fields: &[&str]) -> Report {
        Report {
            name: name.to_owned(),
            fields: fields.iter().map(|field| (*field).to_owned()).collect(),
        }
    }

    #[test]
    fn a_datagram_begins_with_its_run_and_its_number() {
        let mut expected = *b"OERL\0\0\0\0\0\0\x01\x02\0\0\0\0\0\x01\x02\x03\0\0\0\0\0\0\0\0";
        assert_eq!(header(0x0102, 0x01_0203), expected);
        expected[19] = 4;
        assert_eq!(header(0x0102, 0x01_0204), expected);
    }

    #[test]
    fn an_address_is_whole_or_is_told_as_missing() {
        let of = |text: &str| address(&[report("ADDR", &[text])]).ok();
        let whole = Eui48::new([0x02, 0, 0, 0, 0xab, 0x01]);
        assert_eq!(of("02:00:00:00:ab:01"), Some(whole));
        assert_eq!(of("02:00:00:00:ab"), None);
        assert_eq!(of("02:00:00:00:ab:xx"), None);
        assert!(address(&[]).is_err());
    }

    #[test]
    fn a_report_is_told_with_its_numbers_as_numbers() {
        let told = fields(&report("LINK", &["state=up", "rssi=-31", "noise"]));
        assert_eq!(
            told,
            json!({ "report": "LINK", "state": "up", "rssi": -31 })
        );
    }
}
