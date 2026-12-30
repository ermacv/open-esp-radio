//! Full frames alone at every rate of HT, 20 and 40 MHz wide, in both ways: how many are acknowledged at their one
//! attempt, and by the ear of the stand's router that each went at its rate.

use oer_hil_host_air::{Station, judge};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Need};
use oer_hil_services_wifi_port::{
    Category, Join, Key, Long, Move, Moved, Pace, Protection, Rate, RateSet, Send, SetRate, Stay,
    Traffic, Width,
};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::{
    channel::{ChannelWidth, Ghz2_4Channel},
    phy::{HtGuardInterval, HtMcs, HtRate, PhyRate, PpduBandwidth},
};

use crate::{AP, FRAMES, STATIONS, STEP, boot, check, ear, join, keep, settled, start, take};

/// The channel of the boards' start, and the same with 20 MHz below it.
const NARROW: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel is one of 2.4 GHz"),
};
const WIDE: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz40Below) {
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel has another below it"),
};
/// Those of the two halves of the case.
const CHANNELS: [(Width, Ghz2_4Channel); 2] = [(Width::Mhz20, NARROW), (Width::Mhz40, WIDE)];

/// The one case.
pub(crate) const CASES: Group = Group::for_role(
    AP,
    &["access-point"],
    &[
        Case {
            name: "he-causes",
            run: he_causes,
        },
        Case {
            name: "he",
            run: he,
        },
        Case {
            name: "every-ht-rate",
            run: every_ht_rate,
        },
    ],
)
.leasing(&NEEDS);

/// What the case leases: the wide channel holds the narrow one.
const NEEDS: [Need; 2] = ear::needs(WIDE);

/// The MCSs of one stream.
const MCS: core::ops::RangeInclusive<u8> = 0..=7;
/// The octets of a full frame on the air: its payload, a QoS header of 26, CCMP's 8 and 8, LLC/SNAP's 8 and the FCS.
const ON_AIR: u32 = 1_500 + 26 + 16 + 8 + 4;
/// The frames of a rate at the least that the ear has to hear.
const HEARD: u64 = 20;

fn every_ht_rate(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peer = start(cx, station)?.station;
    for (role, peer) in [(AP, peer), (station, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Sealed(Key::First),
            traffic: Traffic::Qos,
        };
        join(cx, role, link)?;
    }
    let mut wrong = Vec::new();
    for (width, on) in CHANNELS {
        for role in [AP, station] {
            let to = Move {
                to: on.primary(),
                width,
                stay: Stay::Home,
            };
            let moved = cx.device(role)?.call(to, STEP)?;
            check(
                matches!(moved, Moved::Moved { .. }),
                format!("{role}: to {width:?}: {moved:?}"),
            )?;
        }
        let name = match width {
            Width::Mhz20 => "ht20",
            Width::Mhz40 => "ht40",
        };
        let listening = ear::listens(cx, &format!("{name}.pcap"), on)?;
        for mcs in MCS {
            let rate = Rate::Ht { mcs, width };
            // The access point's first: a station that moved is silent until it hears it.
            for (from, to) in [(AP, station), (station, AP)] {
                let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
                check(set == RateSet::Set, format!("{from}: {rate:?}: {set:?}"))?;
                wrong.extend(at_a_rate(cx, (from, to), mcs, name)?);
            }
        }
        let (file, report) = ear::heard(listening)?;
        let stations = [(AP, ap), (station, peer)].map(|(name, address)| {
            IndividualAddress::new(Eui48::new(address)).map(|address| Station {
                name: name.to_owned(),
                address,
            })
        });
        let stations = stations
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Failure::Fail("a board's address is no individual one".to_owned()))?;
        let table = judge(&file, &stations)
            .map_err(|error| Failure::Incomplete(format!("the capture: {error}")))?;
        println!("{table}");
        keep(cx, "router", &format!("{name}/heard"), &table);
        for (sender, row) in &table.stations {
            for of in &row.lengths {
                if of.of != ON_AIR {
                    wrong.push(format!(
                        "{name}: {} frames of {sender} of {} octets",
                        of.frames, of.of
                    ));
                }
            }
            for mcs in MCS {
                let heard: u64 = row
                    .rates
                    .iter()
                    .filter(|heard| heard.of.0 == air(mcs, width))
                    .map(|heard| heard.frames)
                    .sum();
                if heard < HEARD {
                    return Err(Failure::Incomplete(format!(
                        "{name}: the ear heard {heard} frames of {sender} at MCS {mcs}, its kernel dropped {}",
                        report.counts.dropped
                    )));
                }
            }
            for other in &row.rates {
                if !{ MCS }.any(|mcs| other.of.0 == air(mcs, width)) {
                    wrong.push(format!(
                        "{name}: {} frames of {sender} at {}",
                        other.frames, other.of
                    ));
                }
            }
        }
    }
    check(wrong.is_empty(), wrong.join("; "))
}

/// MCS `mcs` on the air.
fn air(mcs: u8, width: Width) -> Option<PhyRate> {
    let bandwidth = match width {
        Width::Mhz20 => PpduBandwidth::Mhz20,
        Width::Mhz40 => PpduBandwidth::Mhz40,
    };
    HtRate::new(HtMcs::new(mcs)?, bandwidth, HtGuardInterval::Normal).map(PhyRate::Ht)
}

/// [`FRAMES`] full frames of one board to the other. How many are acknowledged is a measure; each that is came whole.
fn at_a_rate(
    cx: &mut Cx<'_>,
    (from, to): (&str, &str),
    mcs: u8,
    name: &str,
) -> Result<Option<String>, Failure> {
    take(cx, to)?;
    let send = Send {
        to: 0,
        first: 0,
        frames: FRAMES,
        long: Long::Full,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let sent = cx.device(from)?.call(send, STEP)?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/mcs{mcs}/sent"), &sent);
    keep(cx, to, &format!("{name}/mcs{mcs}/received"), &received);
    let settled = settled(from, sent)?;
    let [of, ..] = received.from;
    let holds = settled.acknowledged > 0
        && (settled.acknowledged..=FRAMES).contains(&of.whole)
        && of.mismatched == 0
        && !received.needs_stop;
    Ok((!holds)
        .then(|| format!("{name}: {from} at MCS {mcs} sent {settled:?}, {to} received {of:?}")))
}

/// A measure: HE SU between the two, alone and in aggregates.
fn he(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let peer = start(cx, station)?.station;
    crate::start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    for (role, peer) in [(AP, peer), (station, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Sealed(Key::First),
            traffic: Traffic::Qos,
        };
        join(cx, role, link)?;
    }
    let mut wrong = Vec::new();
    let listening = ear::listens(cx, "he.pcap", NARROW)?;
    for kind in ["alone", "aggregates"] {
        if kind == "aggregates" {
            for role in [AP, station] {
                let agreed = cx
                    .device(role)?
                    .call(oer_hil_services_wifi_port::Agree { at: 0 }, STEP)?;
                println!("{role}: {agreed:?}");
            }
        }
        for mcs in [0, 3, 4, 7, 9] {
            let rate = Rate::He { mcs };
            for (from, to) in [(AP, station), (station, AP)] {
                let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
                check(set == RateSet::Set, format!("{from}: {rate:?}: {set:?}"))?;
                wrong.extend(at_a_rate(cx, (from, to), mcs, &format!("he-{kind}"))?);
            }
        }
    }
    let (_file, _report) = ear::heard(listening)?;
    check(wrong.is_empty(), wrong.join("; "))
}

/// A measure: what tells of each unit of HE, from a sender that is heard well and one that is not.
fn he_causes(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_wifi_port::{Agree, Log};
    let [station, _] = STATIONS;
    for weak in [None, Some(-44_i8), Some(-48), Some(-52)] {
        boot(cx)?;
        cx.device(station)?.call(Log::Weak(weak), STEP)?;
        let ap = start(cx, AP)?.access_point;
        let peer = start(cx, station)?.station;
        crate::start_bss(cx, AP, Protection::Sealed(Key::Third))?;
        for (role, peer) in [(AP, peer), (station, ap)] {
            let link = Join {
                at: 0,
                peer,
                protection: Protection::Sealed(Key::First),
                traffic: Traffic::Qos,
            };
            join(cx, role, link)?;
        }
        for kind in ["alone", "aggregates"] {
            if kind == "aggregates" {
                let agreed = cx.device(station)?.call(Agree { at: 0 }, STEP)?;
                println!("{weak:?}: {agreed:?}");
            }
            for mcs in [0, 3, 7, 9] {
                for turn in 0..4 {
                    let rate = Rate::He { mcs };
                    cx.device(station)?.call(SetRate { rate }, STEP)?;
                    take(cx, AP)?;
                    cx.device(AP)?.call(Log::Begin, STEP)?;
                    let send = Send {
                        to: 0,
                        first: 0,
                        frames: 60,
                        long: Long::Full,
                        pace: Pace::AtOnce,
                        category: Category::BestEffort,
                    };
                    let sent = cx.device(station)?.call(send, STEP)?;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    let mut log = Vec::new();
                    loop {
                        let from = u16::try_from(log.len()).unwrap_or(u16::MAX);
                        let part = cx.device(AP)?.call(Log::Read(from), STEP)?;
                        let left = usize::try_from(part.entries.min(512)).unwrap_or(0);
                        log.extend(part.some.into_iter().take(left.saturating_sub(log.len())));
                        if log.len() >= left {
                            break;
                        }
                    }
                    let got = take(cx, AP)?.from[0].whole;
                    let row = format!("causes/{weak:?}/{kind}/{mcs}/{turn}");
                    let said = serde_json::json!({ "sent": sent, "whole": got, "log": log });
                    cx.measure(&row, said);
                }
            }
        }
    }
    Ok(())
}
