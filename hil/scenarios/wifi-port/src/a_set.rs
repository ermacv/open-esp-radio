//! MEASURE, 763/H3.
use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_wifi_port::{
    AskLines, Category, Hears, Join, LinesTaken, Listen, Listening, Long, Pace, Protection,
    Reserves, Send, SendGroup, Stop, ToldSet, Traffic,
};

use crate::{AP, STATIONS, STEP, check, join, keep, start, start_bss, take};

fn link(at: u8, peer: [u8; 6]) -> Join {
    Join {
        at,
        peer,
        protection: Protection::Open,
        traffic: Traffic::Plain,
        reserves: Reserves::Nothing,
    }
}

fn told(cx: &mut Cx<'_>, set: Option<ToldSet>) -> Result<[u32; 5], Failure> {
    let [station, _] = STATIONS;
    match cx.device(station)?.call(AskLines { set }, STEP)? {
        LinesTaken::Taken(lines) => Ok(lines.passed),
        other => Err(Failure::Fail(format!("{other:?}"))),
    }
}

/// The station's network is `network`; the MAC is told each of four things.
fn part(
    cx: &mut Cx<'_>,
    name: &str,
    ap: [u8; 6],
    network: [u8; 6],
    tells: &[u8],
) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    cx.device(AP)?.reset()?;
    cx.device(station)?.reset()?;
    start(cx, AP)?;
    let own = start(cx, station)?.station;
    start_bss(cx, AP, Protection::Open)?;
    join(cx, AP, link(0, own))?;
    join(cx, station, link(0, network))?;
    for &tell in tells {
        let set = ToldSet {
            tell,
            transmitting: network[5] ^ 1,
            index: 1,
            watched: [ap[2], ap[3], ap[4], ap[5]],
        };
        told(cx, Some(set))?;
        let listens = cx
            .device(station)?
            .call(Listen { to: Hears::Network }, STEP)?;
        check(listens == Listening::Listens, format!("{listens:?}"))?;
        told(cx, None)?;
        std::thread::sleep(Duration::from_secs(5));
        let quiet = told(cx, None)?;
        take(cx, station)?;
        let group = cx.device(AP)?.call(
            SendGroup {
                first: 0,
                frames: 200,
                pace: Pace::AtOnce,
                beside: None,
            },
            STEP,
        )?;
        let by_group = told(cx, None)?;
        let one = cx.device(AP)?.call(
            Send {
                to: 0,
                first: 0,
                frames: 200,
                long: Long::Short,
                pace: Pace::AtOnce,
                category: Category::BestEffort,
            },
            STEP,
        )?;
        let by_one = told(cx, None)?;
        let network = take(cx, station)?;
        let row = format!(
            "told {tell}: in 5 s [beacons, group, own, other, strangers] {quiet:?}; with 200 to the group {by_group:?} ({group:?}); with 200 to us {by_one:?} ({one:?}); to the network: group {:?}, peer {:?}",
            network.group.whole, network.from[0].whole
        );
        println!("ROW {name} {row}");
        keep(cx, station, &format!("{name}/told-{tell}"), &row);
    }
    cx.device(AP)?.call(Stop {}, STEP)?;
    cx.device(station)?.call(Stop {}, STEP)?;
    Ok(())
}

pub(crate) fn a_set_of_two(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    cx.device(AP)?.reset()?;
    let ap = start(cx, AP)?.access_point;
    cx.device(AP)?.call(Stop {}, STEP)?;
    let _ = station;
    let mut turned = ap;
    turned[5] ^= 1;
    part(cx, "control", ap, ap, &[0])?;
    part(cx, "I", ap, turned, &[0, 1, 2, 3])?;
    part(cx, "II", ap, ap, &[0, 1, 2, 3])?;
    part(cx, "control-again", ap, ap, &[0])
}
