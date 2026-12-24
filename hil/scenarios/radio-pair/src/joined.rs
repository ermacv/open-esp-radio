//! MEASURE: the second session of `tasks/750`, T, H and L: Triggers to the broadcast address, a
//! station joined by HT, and the leave. Both boards run the image that sends.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::HeAsk;

use crate::relay::both;
use crate::trigger::{AID, HALVES, Kind, Sense, WHOLE, he, row, state, trigger_for};
use crate::{RECEIVER, keep};

type Table = Vec<serde_json::Value>;

const EVERYBODY: [u8; 6] = [0xff; 6];
/// The identifier that a station without one answers to in a random-access unit.
const UNASSOCIATED: u16 = 2045;

/// Rows of Triggers from the board `b`.
struct Asks {
    b: [u8; 6],
}

impl Asks {
    fn to(
        &self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        name: &str,
        to: [u8; 6],
        kind: Kind,
        users: &[(u16, u64)],
    ) -> Result<(), Failure> {
        // An access point asks for the carrier sense with an MU-RTS.
        let sense = match kind {
            Kind::MuRts => Sense::Required,
            Kind::Basic | Kind::MuBar | Kind::Bsrp => Sense::No,
        };
        let octets = trigger_for(kind, users, sense, to, self.b);
        row(cx, table, name, &octets, &[])
    }

    /// To the broadcast address, for one identifier.
    fn one(
        &self,
        cx: &mut Cx<'_>,
        table: &mut Table,
        when: &str,
        kind: Kind,
        aid: u16,
    ) -> Result<(), Failure> {
        let name = format!("{when} {kind:?} {aid:#x}");
        let users = [(aid, WHOLE)];
        self.to(cx, table, &name, EVERYBODY, kind, &users)
    }

    /// The two random-access identifiers.
    fn random(&self, cx: &mut Cx<'_>, table: &mut Table, when: &str) -> Result<(), Failure> {
        self.one(cx, table, when, Kind::Basic, 0)?;
        self.one(cx, table, when, Kind::Basic, UNASSOCIATED)
    }

    /// The kinds that an association answers.
    fn own(&self, cx: &mut Cx<'_>, table: &mut Table, when: &str) -> Result<(), Failure> {
        for kind in [Kind::Basic, Kind::Bsrp, Kind::MuRts] {
            self.one(cx, table, when, kind, AID)?;
        }
        Ok(())
    }
}

fn asked(cx: &mut Cx<'_>, table: &mut Table, name: &str, ask: HeAsk) -> Result<(), Failure> {
    let words = he(cx, ask)?;
    state(table, name, words);
    Ok(())
}

/// H: joined by HT, HE never installed.
fn by_ht(cx: &mut Cx<'_>, table: &mut Table) -> Result<(), Failure> {
    let (_, b) = both(cx)?;
    let asks = Asks { b };
    asked(cx, table, "H as started", HeAsk::Read)?;
    asked(cx, table, "H joined", HeAsk::Join { bssid: b })?;
    asks.random(cx, table, "H1")?;
    asks.own(cx, table, "H2")?;
    // The control, in the same boot: the frames of the rows above were heard.
    let install = HeAsk::Install { aid: AID, bssid: b };
    asked(cx, table, "H installed", install)?;
    asks.own(cx, table, "H control")?;
    asks.random(cx, table, "H control")
}

/// T, then L out of its association.
fn by_he(cx: &mut Cx<'_>, table: &mut Table) -> Result<(), Failure> {
    let (a, b) = both(cx)?;
    let asks = Asks { b };
    let install = HeAsk::Install { aid: AID, bssid: b };
    asked(cx, table, "T installed", install)?;
    let own = [(AID, WHOLE)];
    let other = [(AID + 1, WHOLE)];
    for (name, to, users) in [
        ("T1", EVERYBODY, &own),
        ("T2", EVERYBODY, &other),
        ("T6", a, &own),
    ] {
        let name = format!("{name} MuRts");
        asks.to(cx, table, &name, to, Kind::MuRts, users)?;
    }
    let second = [(AID + 1, HALVES[0]), (AID, HALVES[1])];
    let first = [(AID, HALVES[0]), (AID + 1, HALVES[1])];
    let nobody = [(AID + 1, HALVES[0]), (AID + 2, HALVES[1])];
    for (row, kind) in [("T3", Kind::Basic), ("T4", Kind::Bsrp)] {
        for (place, users) in [
            ("second", &second),
            ("first", &first),
            ("not named", &nobody),
        ] {
            let name = format!("{row} {kind:?}, {place}");
            asks.to(cx, table, &name, EVERYBODY, kind, users)?;
        }
    }
    asks.random(cx, table, "T5")?;

    asked(cx, table, "L0 removed", HeAsk::Remove)?;
    asks.own(cx, table, "L0")?;
    asked(cx, table, "L1 forgotten", HeAsk::Forget)?;
    asks.own(cx, table, "L1")?;
    asks.random(cx, table, "L1")?;
    asked(cx, table, "L2 known values", HeAsk::Known)?;
    asks.own(cx, table, "L2")?;
    asked(cx, table, "L3 joined again", HeAsk::Join { bssid: b })?;
    asks.own(cx, table, "L3")?;
    asks.random(cx, table, "L3")?;
    // The whole leave as decided, out of an association: what the start leaves in each word.
    asked(cx, table, "L5 installed", install)?;
    asked(cx, table, "L5 left", HeAsk::Started)?;
    asks.own(cx, table, "L5")?;
    asks.random(cx, table, "L5")?;
    // The leave took nothing that the next association needs.
    asked(cx, table, "L4 installed again", install)?;
    asks.own(cx, table, "L4")
}

pub(crate) fn joined(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut table = Vec::new();
    let mut run = || {
        for _boot in 0..2 {
            by_ht(cx, &mut table)?;
            by_he(cx, &mut table)?;
        }
        Ok(())
    };
    let ended = run();
    keep(cx, RECEIVER, "joined", &table);
    ended
}
