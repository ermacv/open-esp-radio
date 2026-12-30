//! What the station receives where the router's rate and its power are held: so a loss at a rate is told from the
//! router's choice of it. One join a case, so that every row of it has one place and one calibration; the rows go forth
//! and back, by which a change of the air shows itself.

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_station::Security;
use oer_lab_records::router::{
    HeBasicSet, HeGuard, HeldRate, RouterChannelWidth, RouterFormat, RouterSecurity,
};
use serde_json::json;

use crate::he::demanding;
use crate::measured::{Joined, flooded};
use crate::network::{Listens, Network};
use crate::station::{joins, leases, names, stands};
use crate::{LINK, leaves};

/// What the router is held to, each unless its own choice.
#[derive(Clone, Copy)]
struct Row {
    rate: Option<HeldRate>,
    dbm: Option<u8>,
}

const OWN: Row = Row {
    rate: None,
    dbm: None,
};

const fn at(mcs: u8, guard: HeGuard) -> Row {
    Row {
        rate: Some(HeldRate::He { mcs, guard }),
        dbm: None,
    }
}

const fn below(row: Row, dbm: u8) -> Row {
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
        below(OWN, 5),
        below(seven, 5),
        below(nine, 5),
        below(OWN, 1),
        below(seven, 1),
        below(nine, 1),
        below(at(9, HeGuard::Ns1600), 1),
        below(at(8, HeGuard::Ns800), 1),
    ];
    forth_and_back(cx, demanding(HeBasicSet::To7), &rows)
}

fn forth_and_back(cx: &mut Cx<'_>, format: RouterFormat, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let joined = Joined::at(cx, network, address, 20)?;
    let before = stands(cx)?;
    for (number, row) in rows.iter().chain(rows.iter().rev()).enumerate() {
        let told = held_to(cx, &joined, number, *row)?;
        cx.measure(format!("row-{number}"), told);
    }
    let now = stands(cx)?;
    leaves(cx)?;
    check(
        now.interrupted == before.interrupted,
        format!("the link fell: {now:?}"),
    )
}

fn held_to(
    cx: &mut Cx<'_>,
    joined: &Joined,
    number: usize,
    row: Row,
) -> Result<serde_json::Value, Failure> {
    let rate = row
        .rate
        .map(|rate| Network::holds(cx, &format!("rate-{number}"), rate))
        .transpose()?;
    let power = row
        .dbm
        .map(|dbm| Network::limits(cx, &format!("power-{number}"), dbm))
        .transpose()?;
    let ear = Listens::to_headers(cx, &format!("ear-{number}.pcap"))?;
    seen(cx, 4)?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    let before = seen(cx, 4)?;
    seen(cx, 0)?;
    let mut told = flooded(cx, joined, &format!("row-{number}"))?;
    let heard = ear.ends_with_levels(joined.own)?;
    for operation in [power, rate].into_iter().flatten() {
        operation.end(END)?;
    }
    let (least, most) = (seen(cx, 1)?, seen(cx, 2)?);
    let (levels, last) = (seen(cx, 0)?, seen(cx, 3)?);
    seen(cx, 4)?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    let behind = seen(cx, 4)?;
    let phy = [seen(cx, 5)?, seen(cx, 6)?, seen(cx, 7)?];
    let boards = json!({
        "least": least, "most": most, "levels": levels, "last": last,
        "before": before, "behind": behind, "phy": phy,
    });
    if let Some(told) = told.as_object_mut() {
        told.insert("the_board".to_owned(), boards);
        told.insert(
            "held".to_owned(),
            json!({ "rate": row.rate, "dbm": row.dbm }),
        );
        told.insert("the_ear".to_owned(), json!(heard));
    }
    Ok(told)
}

fn seen(cx: &mut Cx<'_>, part: u8) -> Result<Vec<u32>, Failure> {
    let asked = oer_hil_services_station::ReadSeen { part };
    Ok(cx
        .device(crate::station::DUT)?
        .call(asked, crate::station::ANSWER)?
        .words
        .to_vec())
}

/// How long the router may take to give back what it held.
const END: std::time::Duration = std::time::Duration::from_secs(40);
