//! What the station receives where the router's rate and its power are held: so a loss at a rate is told from the
//! router's choice of it. One join a case, so that every row of it has one place and one calibration; the rows go forth
//! and back, by which a change of the air shows itself.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_station::{Request, Security};
use oer_lab_records::router::{
    HeBasicSet, HeGuard, HeldRate, RouterChannelWidth, RouterFormat, RouterSecurity,
};
use oer_protocols_host_link_wire::Service as _;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::he::demanding;
use crate::measured::{Joined, flooded};
use crate::network::{Listens, NEEDS, Network};
use crate::station::{joins, leases, names, stands};
use crate::{LINK, leaves};

/// The rows that are told and not judged, for the question what the router's rates are to the station.
const CASES: [Case; 4] = [
    Case {
        name: "lone-lengths",
        within: Duration::from_secs(300),
        run: lone_lengths,
    },
    Case {
        name: "he-held",
        within: Duration::from_secs(600),
        run: he,
    },
    Case {
        name: "ht-held",
        within: Duration::from_secs(240),
        run: ht,
    },
    Case {
        name: "he-less-power",
        within: Duration::from_secs(720),
        run: he_less_power,
    },
];

pub fn main() -> Main {
    let scenario = Scenario::new("station-he-held", "hil-station-he", &[Request::KEYS])
        .using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[("dut", &["speed"])], &CASES).leasing(&NEEDS)],
    )
}

/// What the router is held to, each unless its own choice.
#[derive(Clone, Copy)]
pub struct Row {
    rate: Option<HeldRate>,
    dbm: Option<u8>,
}

pub const OWN: Row = Row {
    rate: None,
    dbm: None,
};

pub const fn at(mcs: u8, guard: HeGuard) -> Row {
    Row {
        rate: Some(HeldRate::He { mcs, guard }),
        dbm: None,
    }
}

pub const fn below(row: Row, dbm: u8) -> Row {
    Row {
        rate: row.rate,
        dbm: Some(dbm),
    }
}

pub fn he(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let rows = [
        OWN,
        at(5, HeGuard::Ns800),
        at(7, HeGuard::Ns800),
        at(8, HeGuard::Ns800),
        at(9, HeGuard::Ns800),
        at(9, HeGuard::Ns1600),
        at(9, HeGuard::Ns3200),
    ];
    forth_and_back(cx, demanding(HeBasicSet::To7), &rows)
}

pub fn ht(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let held = Row {
        rate: Some(HeldRate::Ht { mcs: 7 }),
        dbm: None,
    };
    forth_and_back(
        cx,
        RouterFormat::Ht(RouterChannelWidth::Mhz20),
        &[OWN, held],
    )
}

/// The router's most is some 17 dBm: these are 8 and 16 dB less. That it obeys is the ear's to say.
pub fn he_less_power(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (seven, nine) = (at(7, HeGuard::Ns800), at(9, HeGuard::Ns800));
    let rows = [
        OWN,
        seven,
        nine,
        below(OWN, 9),
        below(seven, 9),
        below(nine, 9),
        below(OWN, 1),
        below(seven, 1),
        below(nine, 1),
    ];
    forth_and_back(cx, demanding(HeBasicSet::To7), &rows)
}

fn forth_and_back(cx: &mut Cx<'_>, format: RouterFormat, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let joined = Joined::at(cx, "", address, 20)?;
    let before = stands(cx)?;
    go(&mut Device { cx, joined }, "", rows)?;
    let now = stands(cx)?;
    leaves(cx)?;
    check(
        now.interrupted == before.interrupted,
        format!("the link fell: {now:?}"),
    )
}

/// Who receives in the rows.
pub trait Receives<'a> {
    fn station(&self) -> Eui48;
    /// The case it is in.
    fn case(&mut self) -> &mut Cx<'a>;
    /// This host's datagrams go to it for the time of the row that `row` names: what came of them.
    fn takes(&mut self, row: &str) -> Result<serde_json::Value, Failure>;
}

/// The device under test, which has joined.
pub struct Device<'c, 'a> {
    pub cx: &'c mut Cx<'a>,
    pub joined: Joined,
}

impl<'a> Receives<'a> for Device<'_, 'a> {
    fn station(&self) -> Eui48 {
        self.joined.own
    }

    fn case(&mut self) -> &mut Cx<'a> {
        self.cx
    }

    fn takes(&mut self, row: &str) -> Result<serde_json::Value, Failure> {
        flooded(self.cx, &self.joined, row)
    }
}

/// The rows forth and back, each measured under its number, and what was told of each in that order. `turn` begins the
/// names of all of them.
pub fn go<'a>(
    to: &mut impl Receives<'a>,
    turn: &str,
    rows: &[Row],
) -> Result<Vec<serde_json::Value>, Failure> {
    let mut all = Vec::new();
    for (number, row) in rows.iter().chain(rows.iter().rev()).enumerate() {
        let told = held_to(to, turn, number, *row)?;
        to.case()
            .measure(format!("{turn}row-{number}"), told.clone());
        all.push(told);
    }
    Ok(all)
}

fn held_to<'a>(
    to: &mut impl Receives<'a>,
    turn: &str,
    number: usize,
    row: Row,
) -> Result<serde_json::Value, Failure> {
    let rate = row
        .rate
        .map(|rate| Network::holds(to.case(), &format!("{turn}rate-{number}"), rate))
        .transpose()?;
    let power = row
        .dbm
        .map(|dbm| Network::limits(to.case(), &format!("{turn}power-{number}"), dbm))
        .transpose()?;
    let ear = Listens::to_headers(to.case(), &format!("{turn}ear-{number}.pcap"))?;
    let mut told = to.takes(&format!("{turn}row-{number}"))?;
    let (heard, of_it) = ear.ends_with_levels(to.station())?;
    for operation in [power, rate].into_iter().flatten() {
        operation.end(END)?;
    }
    if let Some(told) = told.as_object_mut() {
        told.insert(
            "held".to_owned(),
            json!({ "rate": row.rate, "dbm": row.dbm }),
        );
        told.insert("the_ear".to_owned(), json!(heard));
        told.insert("the_ear_of_its_own".to_owned(), json!(of_it));
    }
    Ok(told)
}

/// How long the router may take to give back what it held.
const END: Duration = Duration::from_secs(40);

/// MEASURE (tasks/772, 25): datagrams one by one at HE-MCS 0, a hundred of each length; the ear tells which the station
/// answers.
fn lone_lengths(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let joined = Joined::at(cx, "", address, 20)?;
    for (number, mcs) in [9_u8, 9].into_iter().enumerate() {
        let rate = HeldRate::He {
            mcs,
            guard: HeGuard::Ns800,
        };
        let held = Network::holds(cx, &format!("rate-{number}"), rate)?;
        let ear = Listens::to_headers(cx, &format!("lengths-{number}-mcs{mcs}.pcap"))?;
        let lengths = (101_usize..109)
            .chain(160..184)
            .chain(201..209)
            .chain(541..549);
        for octets in lengths {
            let datagram = vec![0x5a_u8; octets];
            for _ in 0..100 {
                let _sent = joined.socket.send(&datagram);
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        let _heard = ear.ends_with_levels(joined.own)?;
        held.end(END)?;
    }
    leaves(cx)
}
