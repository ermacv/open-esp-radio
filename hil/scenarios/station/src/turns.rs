//! The vendor's receiver beside ours: the same board in the same place and the same network of the router, by turns, each
//! turn one image and one join, over the same rows ([`crate::held`]).

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Guest, Main, Report, Scenario, check};
use oer_hil_services_station::{Request, Security};
use oer_lab_records::router::{HeBasicSet, HeGuard, RouterSecurity};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::{Value, json};

use crate::he::demanding;
use crate::held::{self, OWN, Receives, Row, at, below};
use crate::measured::{FLOOD, Joined, LASTS, OCTETS, RouterBeside, io, mbit, paced_with};
use crate::network::{CHANNEL, Listens, NEEDS, Network};
use crate::station::{DUT, joins, leases, names, stands};
use crate::{LINK, leaves};

/// The vendor's receiver of the laboratory (`lab/peers/esp32s31-wifi-udp-rx`), and the protocol that it speaks.
pub const VENDORS: &str = "wifi-udp-rx-fast-peer";
pub const PROTOCOL: u32 = 5;

/// The most that the vendor's sends, in quarters of a dBm: 16.5 dBm, the step of its table below the 17 that ours keeps to.
/// The next is 18, which with the antenna's gain goes over the rule.
const POWER: u8 = 66;

const CASES: [Case; 5] = [
    Case {
        name: "the-vendors-lone-lengths",
        within: Duration::from_secs(400),
        run: lone_lengths,
    },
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
        name: "the-level-sent",
        within: Duration::from_secs(900),
        run: the_level_sent,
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

/// MEASURE (tasks/772, 25): the vendor's answers to pings of 100 to 339 octets, twenty of each: by the ear, which of its
/// lone frames the router takes.
fn lone_lengths(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let mut guest = cx.guest(DUT, PROTOCOL)?;
    let joined = comes(&mut guest, "vendors-", &network, "he20")?;
    let ear = Listens::to_headers(guest.case(), "vendors-lengths.pcap")?;
    for octets in 100..340 {
        let _said = std::process::Command::new("ping")
            .args(["-n", "-q", "-i", "0.01", "-c", "20", "-W", "1", "-s"])
            .arg(octets.to_string())
            .arg(joined.address.to_string())
            .output();
    }
    let _heard = ear.ends_with_levels(joined.own)?;
    guest.ends()
}

/// Which frames of the two are compared: both answer the router's chains by them, some 350 a second.
const ANSWER: &str = "BlockAck Ofdm24M";

/// The most that each sends, in dBm, by its own word: the request of ours, and [`POWER`].
const CEILINGS: [f64; 2] = [17.0, 16.5];

/// How far apart, in decibels, the two may send under one ceiling, and two turns of one for the two to be compared.
const WITHIN: f64 = 1.0;

/// At what level the laptop hears the two answer the router, by turns.
fn the_level_sent(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let told = turns_in(cx, &network, &[OWN])?;
    let levels = told
        .each_ref()
        .map(|turns| turns.each_ref().map(|rows| answered_at(rows)));
    let over = over(levels, CEILINGS);
    cx.measure(
        "the-level-sent",
        json!({ "ours_dbm": levels[0], "vendors_dbm": levels[1], "ours_over_db": over }),
    );
    let Some(over) = over else {
        let why = format!("no level of an answer in a turn, or two of one differ: {levels:?}");
        return Err(Failure::NotJudged(Cause::Evidence, why));
    };
    check(
        over.abs() <= WITHIN,
        format!("ours answers {over:+.1} dB against the vendor's under one ceiling"),
    )
}

/// The mean level of the answers in all of `rows`; none where one has none.
fn answered_at(rows: &[Value]) -> Option<f64> {
    let mut frames = 0.0;
    let mut sum = 0.0;
    for row in rows {
        let sent = row.get("the_ear_of_its_own")?.get(ANSWER)?;
        let of_it = sent.get("frames")?.as_f64()?;
        frames += of_it;
        sum += of_it * sent.get("mean_dbm")?.as_f64()?;
    }
    (frames > 0.0).then_some(sum / frames)
}

/// By how much the first of two was heard over the second, each against its own ceiling, by the means of two turns each;
/// none where a turn has no level, or the two of one do not repeat.
fn over(levels: [[Option<f64>; 2]; 2], ceilings: [f64; 2]) -> Option<f64> {
    let mean = |turns: [Option<f64>; 2]| {
        let [Some(one), Some(other)] = turns else {
            return None;
        };
        ((one - other).abs() <= WITHIN).then_some(f64::midpoint(one, other))
    };
    let [first, second] = levels.map(mean);
    let [its, other] = ceilings;
    Some((first? - its) - (second? - other))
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
    let mut guest = cx.guest(DUT, PROTOCOL)?;
    let joined = comes(&mut guest, turn, network, format)?;
    let own = joined.own;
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
    let told = held::go(&mut vendors, turn, rows)?;
    vendors.guest.ends()?;
    Ok(told)
}

/// The vendor's joins `network` by `format`.
pub fn comes(
    guest: &mut Guest<'_, '_>,
    turn: &str,
    network: &Network,
    format: &str,
) -> Result<Joined, Failure> {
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
    Joined::of(guest.case(), turn, own, at, 20)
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
    fn the_level_of_a_turn_is_that_of_its_answers_alone() {
        let row = |frames: u64, mean: f64| json!({ "the_ear_of_its_own": { ANSWER: { "frames": frames, "mean_dbm": mean }, "Data Ofdm6M": { "frames": 9, "mean_dbm": 0.0 } } });
        assert_eq!(
            answered_at(&[row(100, -30.0), row(300, -32.0)]),
            Some(-31.5)
        );
        assert_eq!(answered_at(&[row(100, -30.0), json!({})]), None);
        assert_eq!(answered_at(&[]), None);
    }

    #[test]
    fn two_that_send_alike_are_alike_whatever_their_ceilings() {
        let twice = |level| [Some(level); 2];
        let over = |levels| over(levels, CEILINGS);
        assert_eq!(over([twice(-30.0), twice(-30.5)]), Some(0.0));
        assert_eq!(over([twice(-32.0), twice(-30.0)]), Some(-2.5));
        assert_eq!(over([[Some(-30.0), Some(-31.5)], twice(-30.0)]), None);
        assert_eq!(over([twice(-30.0), [Some(-30.0), None]]), None);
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
