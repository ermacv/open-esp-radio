//! What the station receives where the router's rate and its power are held: so a loss at a rate is told from the
//! router's choice of it. One join a case, so that every row of it has one place and one calibration; the rows go forth
//! and back, by which a change of the air shows itself.

use oer_hil_host_harness::{Cx, Failure, check};
use oer_hil_services_station::Security;
use oer_lab_records::router::{
    CaptureWidth, HeBasicSet, HeGuard, HeldRate, RouterChannelWidth, RouterFormat, RouterSecurity,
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
    let nine = at(9, HeGuard::Ns800);
    let rows = [OWN, nine, below(OWN, 9), below(nine, 9)];
    forth_and_back(cx, demanding(HeBasicSet::To7), &rows)
}

/// The router's radio has one antenna, both ways, from its next start on until this ends.
struct OneAntenna;

impl OneAntenna {
    const NONE: &str = "uci -q delete wireless.radio0.txantenna; uci -q delete wireless.radio0.rxantenna; uci commit wireless";

    fn tells(script: &str) -> Result<String, Failure> {
        let said = std::process::Command::new("ssh")
            .args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                "open-radio-ap",
                script,
            ])
            .output()
            .map_err(|error| Failure::Incomplete(format!("ssh: {error}")))?;
        Ok(String::from_utf8_lossy(&said.stdout).trim().to_owned())
    }

    fn set() -> Result<Self, Failure> {
        let one = Self;
        Self::tells(
            "uci set wireless.radio0.txantenna=1; uci set wireless.radio0.rxantenna=1; uci commit wireless",
        )?;
        Ok(one)
    }
}

impl Drop for OneAntenna {
    fn drop(&mut self) {
        let _ = Self::tells(Self::NONE).is_ok();
    }
}

/// The same rows with one antenna of the router's.
pub fn he_one(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let _one = OneAntenna::set()?;
    he(cx)
}

pub fn ht(cx: &mut Cx<'_>) -> Result<(), Failure> {
    of_ht(cx, RouterChannelWidth::Mhz20)
}

pub fn ht40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    of_ht(cx, RouterChannelWidth::Mhz40Below)
}

fn of_ht(cx: &mut Cx<'_>, width: RouterChannelWidth) -> Result<(), Failure> {
    let seven = Row {
        rate: Some(HeldRate::Ht { mcs: 7 }),
        dbm: None,
    };
    let rows = [OWN, seven, below(OWN, 9), below(seven, 9)];
    forth_and_back(cx, RouterFormat::Ht(width), &rows)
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

fn wide(format: RouterFormat) -> bool {
    matches!(format, RouterFormat::Ht(RouterChannelWidth::Mhz40Below))
}

fn forth_and_back(cx: &mut Cx<'_>, format: RouterFormat, rows: &[Row]) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    joins(cx, LINK)?;
    let address = leases(cx, LINK)?;
    let joined = Joined::at(cx, network, address, if wide(format) { 40 } else { 20 })?;
    cx.measure(
        "antennas",
        json!(OneAntenna::tells("iw phy phy0 info | grep Configured")?),
    );
    let before = stands(cx)?;
    for (number, row) in rows.iter().chain(rows.iter().rev()).enumerate() {
        let told = held_to(cx, &joined, number, *row, wide(format))?;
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
    wide: bool,
) -> Result<serde_json::Value, Failure> {
    let rate = row
        .rate
        .map(|rate| Network::holds(cx, &format!("rate-{number}"), rate))
        .transpose()?;
    let power = row
        .dbm
        .map(|dbm| Network::limits(cx, &format!("power-{number}"), dbm))
        .transpose()?;
    let ear = Listens::to_headers(
        cx,
        &format!("ear-{number}.pcap"),
        if wide {
            CaptureWidth::Ht40Below
        } else {
            CaptureWidth::Ht20
        },
    )?;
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
