//! RF closed and woken under a station's running MAC: what a sleep between beacons asks of the radio, without the sleep's
//! protocol. The access point is told nothing, and sends nothing but its beacons.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, check};
use oer_hil_services_wifi_port::{Away, Hears, Nap, Napped, Naps, Protection};

use crate::{AP, FIRST_BEACONS, STATIONS, boot, keep, link, listen, start, start_bss};

pub(crate) const CASES: Group = Group::built(
    &[(AP, &["access-point"]), ("b", &["naps"])],
    &[
        Case {
            name: "naps",
            within: Duration::from_secs(900),
            run: naps,
        },
        Case {
            name: "naps-beside-work",
            within: Duration::from_secs(600),
            run: naps_beside_work,
        },
    ],
);

/// The vendor's lead and his time to wake in, in microseconds.
///
/// SOURCE: complete pinned `libpp[pm.o]`, `g_pm_cfg` at 8 and at 16: 3 000 and 1 500.
const LEAD: u32 = 4_500;
/// The turns of a long row, each a beacon interval.
const TURNS: u16 = 1_000;
/// Those of a short one.
const FEW: u16 = 300;
const FRAMES: u16 = 2;

/// A row of them.
#[derive(Clone, Copy)]
struct Row {
    name: &'static str,
    away: Away,
    turns: u16,
    beats: u8,
    computes_micros: u32,
}

/// The station linked, the access point's beacons on the air.
fn linked(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, station)?.station;
    link(cx, (AP, 0, ap), (station, 0, own), Protection::Open)?;
    start_bss(cx, AP, Protection::Open)?;
    listen(cx, station, Hears::Both)?;
    std::thread::sleep(FIRST_BEACONS);
    Ok(())
}

fn row(cx: &mut Cx<'_>, first: u16, row: Row) -> Result<Naps, Failure> {
    let [station, _] = STATIONS;
    let asked = Nap {
        to: 0,
        first,
        frames: FRAMES,
        turns: row.turns,
        beats: row.beats,
        lead_micros: LEAD,
        away: row.away,
        computes_micros: row.computes_micros,
    };
    let napped = cx.device(station)?.call(asked, Duration::from_secs(180))?;
    keep(cx, station, &format!("naps/{}", row.name), &napped);
    match napped {
        Napped::Napped(naps) => Ok(naps),
        other => Err(Failure::Fail(format!("{}: {other:?}", row.name))),
    }
}

/// A radio that runs on, one whose MAC is quiet between the beacons, and one whose RF is closed too: the last hears the
/// beacons and is answered as the first is, and its MAC says nothing meanwhile.
fn naps(cx: &mut Cx<'_>) -> Result<(), Failure> {
    linked(cx)?;
    let long = |name, away| Row {
        name,
        away,
        turns: TURNS,
        beats: 1,
        computes_micros: 0,
    };
    let runs = row(cx, 0, long("runs", Away::Runs))?;
    let quiet = row(cx, 2_000, long("quiet", Away::Quiet))?;
    let closed = row(cx, 4_000, long("closed", Away::Closed))?;
    let third = Row {
        name: "closed-at-each-third",
        away: Away::Closed,
        turns: FEW,
        beats: 3,
        computes_micros: 0,
    };
    let third = row(cx, 6_000, third)?;
    for (name, naps) in [("quiet", quiet), ("closed", closed), ("third", third)] {
        as_well_as(name, &naps, &runs)?;
        check(
            naps.raised == 0,
            format!(
                "{name}: the MAC spoke {} times, {:#x}",
                naps.raised, naps.raised_bits
            ),
        )?;
    }
    Ok(())
}

/// Beacons missed and frames unanswered of a row are no more than one in a hundred above those of the radio that `runs`.
fn as_well_as(name: &str, naps: &Naps, runs: &Naps) -> Result<(), Failure> {
    let share = |part: u16, naps: &Naps| f64::from(part) * 1_000.0 / f64::from(naps.turns);
    let missed = (share(naps.missed, naps), share(runs.missed, runs));
    let unheard = (share(naps.unheard, naps), share(runs.unheard, runs));
    check(
        missed.0 <= missed.1 + 10.0 && unheard.0 <= unheard.1 + 10.0,
        format!("{name}: in a thousand, beacons missed {missed:?}, frames unanswered {unheard:?}"),
    )
}

/// The same beside an application that holds its level for a stretch: how late the way back begins. It judges only that each
/// turn ends; the lead is set by what it tells.
fn naps_beside_work(cx: &mut Cx<'_>) -> Result<(), Failure> {
    linked(cx)?;
    for (first, name, computes_micros) in [
        (0, "work-1", 1_000),
        (const { FEW * FRAMES }, "work-5", 5_000),
        (const { 2 * FEW * FRAMES }, "work-20", 20_000),
    ] {
        let naps = Row {
            name,
            away: Away::Closed,
            turns: FEW,
            beats: 1,
            computes_micros,
        };
        row(cx, first, naps)?;
    }
    Ok(())
}
