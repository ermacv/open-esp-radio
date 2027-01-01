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

fn told(cx: &mut Cx<'_>, set: Option<ToldSet>) -> Result<[u32; 8], Failure> {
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
    (transmitting, index, size): (u8, u8, u8),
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
            transmitting,
            index,
            size,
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
            "told {tell}: in 5 s [beacons, group, own, other, strangers] {quiet:x?}; with 200 to the group {by_group:?} ({group:?}); with 200 to us {by_one:?} ({one:?}); to the network: group {:?}, peer {:?}",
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
    let with = |last: u8| [ap[0], ap[1], ap[2], ap[3], ap[4], last];
    let a = ap[5];
    let eight = (a & !7) | (a.wrapping_add(5) & 7);
    part(cx, "control", ap, ap, (a ^ 1, 1, 0), &[0, 0])?;
    part(cx, "I", ap, with(a ^ 1), (a, 1, 0), &[1, 3, 0])?;
    part(cx, "III", ap, with(a ^ 2), (a ^ 3, 1, 0), &[3])?;
    part(cx, "IV", ap, with(eight), (a, 5, 2), &[3])?;
    part(cx, "control-again", ap, ap, (a ^ 1, 1, 0), &[0])
}

/// A station joined by HT, told nothing more or the words of HE and of a set.
pub(crate) fn a_station_of_ht(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use crate::{
        ear,
        he::{CHANNEL, joined},
    };
    use oer_hil_services_wifi_port::{Agree, Agreed, Rate, RateSet, SetRate, Width};
    let [station, _] = STATIONS;
    for (row, tell) in [("plain-1", 0), ("told-1", 3), ("plain-2", 0), ("told-2", 3)] {
        let (ap, own) = joined(cx, Protection::Open, Reserves::Nothing)?;
        let a = ap.octets();
        told(
            cx,
            Some(ToldSet {
                tell,
                transmitting: a[5] ^ 1,
                index: 1,
                size: 0,
                watched: [a[2], a[3], a[4], a[5]],
            }),
        )?;
        let listens = cx
            .device(station)?
            .call(Listen { to: Hears::Network }, STEP)?;
        check(listens == Listening::Listens, format!("{listens:?}"))?;
        let listening = ear::the_laptop_listens(cx, &format!("{row}.pcap"), CHANNEL)?;
        let ht = |mcs| Rate::Ht {
            mcs,
            width: Width::Mhz20,
        };
        let mut sent = Vec::new();
        for aggregates in [false, true] {
            if aggregates {
                for role in [station, AP] {
                    let agreed = cx.device(role)?.call(
                        Agree {
                            at: 0,
                            category: Category::BestEffort,
                        },
                        STEP,
                    )?;
                    check(
                        matches!(agreed, Agreed::Agreed { window } if window > 1),
                        format!("{agreed:?}"),
                    )?;
                }
            }
            let rates = match aggregates {
                false => vec![ht(7), ht(0), Rate::Ofdm24M, Rate::Dsss1M],
                true => vec![ht(7), ht(7), ht(0)],
            };
            let mut first = 0;
            for rate in rates {
                for from in [AP, station] {
                    let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
                    check(set == RateSet::Set, format!("{set:?}"))?;
                    let frames = if rate == Rate::Dsss1M { 100 } else { 200 };
                    let went = cx.device(from)?.call(
                        Send {
                            to: 0,
                            first,
                            frames,
                            long: Long::Short,
                            pace: Pace::AtOnce,
                            category: Category::BestEffort,
                        },
                        STEP,
                    )?;
                    let oer_hil_services_wifi_port::Sent::Sent(went) = went else {
                        return Err(Failure::Fail(format!("{row}: {from}: {went:?}")));
                    };
                    sent.push(format!(
                        "{from} {rate:?} {} {}/{frames} unanswered {} aggregates {}",
                        if aggregates { "agreed" } else { "lone" },
                        went.acknowledged,
                        went.unanswered,
                        went.aggregates
                    ));
                }
                first += 200;
            }
        }
        let (file, _) = ear::heard(listening)?;
        println!("ROW {row} sent {sent:#?}");
        let heard = answers(&file, ap.octets(), own.octets());
        println!("ROW {row} heard {heard:#?}");
        keep(cx, station, &format!("{row}/sent"), &sent);
        keep(cx, station, &format!("{row}/heard"), &heard);
    }
    Ok(())
}

/// What the station put on the air: each answer behind a frame to it, by the rates of both, and its own frames.
fn answers(file: &[u8], ap: [u8; 6], own: [u8; 6]) -> std::collections::BTreeMap<String, u32> {
    let mut told = std::collections::BTreeMap::new();
    let mut before: Option<String> = None;
    let Ok(records) = oer_hil_host_air::Records::new(file) else {
        return [("no records".to_owned(), 1)].into();
    };
    for record in records.flatten() {
        let Some(read) = oer_hil_host_air::radiotap::read(record.octets) else {
            continue;
        };
        let frame = read.frame;
        let (Some(&control), Some(to)) = (frame.first(), frame.get(4..10)) else {
            continue;
        };
        let rate = format!(
            "{:?}{}",
            read.rate,
            if read.he.is_some() { " HE" } else { "" }
        );
        let from = frame.get(10..16);
        if control & 0x0c == 0x04 {
            let kind = match control >> 4 {
                13 => "ACK",
                9 => "BlockAck",
                12 => "CTS",
                8 => "BlockAckReq",
                _ => "control",
            };
            let of_us =
                to == ap && (control >> 4 == 13 || control >> 4 == 12 || from == Some(&own[..]));
            if of_us && let Some(before) = before.take() {
                *told
                    .entry(format!("answers {before} by {kind} at {rate}"))
                    .or_insert(0) += 1;
            } else if from == Some(&own[..]) {
                *told.entry(format!("own {kind} at {rate}")).or_insert(0) += 1;
            }
            if from == Some(&ap[..]) && to == own && control >> 4 == 8 {
                before = Some(format!("BlockAckReq at {rate}"));
            }
            continue;
        }
        if from == Some(&own[..]) {
            *told
                .entry(format!("own frame {:#04x} at {rate}", control))
                .or_insert(0) += 1;
            before = None;
        } else if to == own && from == Some(&ap[..]) {
            before = Some(format!("{:#04x} at {rate}", control));
        } else {
            before = None;
        }
    }
    told
}
