//! HE SU PPDUs between two boards of a build with HE, by the engine: at every HE-MCS, with every guard interval that ours
//! take, alone and in aggregates, open and sealed. The laptop listens and tells the rate and the BSS color of each.

use std::collections::BTreeMap;
use std::time::Duration;

use oer_hil_host_air::{Fcs, Records, Refusal, radiotap};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Need, Operation};
use oer_hil_services_wifi_port::{
    Agree, Agreed, COLOR, Category, HeCarriers, HeGuard, Join, Key, Long, Pace, Protection, Rate,
    RateSet, Reserves, Send, SetRate, Traffic, Width,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    channel::{ChannelWidth, Ghz2_4Channel},
    frame::{AddressFields, FrameType},
    phy::{Dcm, FecCoding, HeGiLtf, HeMcs, HeRate, PhyRate, PpduBandwidth, SpatialStreams},
};

use crate::{
    AP, FRAMES, STATIONS, STEP, aggregated, boot, check, ear, join, keep, renew, settled, start,
    start_bss, take,
};

/// The boards' channel, by their image.
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz20)
{
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel is one of 2.4 GHz"),
};

/// The cases, over a build of HE of the two boards that speak.
pub(crate) const CASES: Group = Group::built(
    &[(AP, &["access-point", "he"]), ("b", &["he"])],
    &[
        Case {
            name: "every-he-rate",
            within: Duration::from_secs(300),
            run: every_he_rate,
        },
        Case {
            name: "status-of-aggregates",
            within: Duration::from_secs(150),
            run: crate::nav::status_of_aggregates,
        },
        Case {
            name: "he-aggregates",
            within: Duration::from_secs(240),
            run: he_aggregates,
        },
        Case {
            name: "lone-he-frames",
            within: Duration::from_secs(240),
            run: lone_he_frames,
        },
        Case {
            name: "formats",
            within: Duration::from_secs(280),
            run: formats,
        },
        Case {
            name: "power-ladder",
            within: Duration::from_secs(60),
            run: power_ladder,
        },
        Case {
            name: "receiver-words",
            within: Duration::from_secs(120),
            run: receiver_words,
        },
        Case {
            name: "refused-anew",
            within: Duration::from_secs(60),
            run: refused_anew,
        },
        Case {
            name: "receiver-block",
            within: Duration::from_secs(480),
            run: receiver_block,
        },
        Case {
            name: "receiver-bits",
            within: Duration::from_secs(900),
            run: receiver_bits,
        },
        Case {
            name: "refusals",
            within: Duration::from_secs(120),
            run: refusals,
        },
        Case {
            name: "he-dual-carriers",
            within: Duration::from_secs(300),
            run: he_dual_carriers,
        },
    ],
)
.leasing(&NEEDS);

/// MEASURE: the case with the router as the ear.
pub(crate) const BY_THE_ROUTER: Group = Group::built(
    &[(AP, &["access-point", "he"]), ("b", &["he"])],
    &[Case {
        name: "to-the-router",
        within: Duration::from_secs(90),
        run: to_the_router,
    }],
)
.leasing(&ROUTERS);

const ROUTERS: [Need; 2] = ear::needs(CHANNEL);

/// What the cases lease.
pub(crate) const NEEDS: [Need; 2] = ear::needs_the_laptop(CHANNEL);

/// The HE-MCSs that ours announce, with 2x HE-LTF and 0.8 us; then the other guard intervals at a slow rate and at the
/// fastest.
const EVERY_MCS: core::ops::RangeInclusive<u8> = 0..=9;
/// Those that have dual carriers (IEEE Std 802.11-2024, 27.3.12.15).
const OF_DUAL_CARRIERS: [u8; 4] = [0, 1, 3, 4];
const GUARDED: [(u8, HeGuard); 4] = [
    (4, HeGuard::Ltf2xNs1600),
    (4, HeGuard::Ltf4xNs3200),
    (9, HeGuard::Ltf2xNs1600),
    (9, HeGuard::Ltf4xNs3200),
];
/// The frames of a rate at the least that the ear has to hear.
const HEARD: u64 = 20;
/// The full frames at HE-MCS 0 that a PPDU of 5.484 ms holds: three last 4 377 us, four 5 819.
const FULL_AT_MCS0: u16 = 3;

/// An HE rate of the rows.
type At = (u8, HeGuard, HeCarriers);

/// Full frames alone, sealed, of one attempt, both ways at each rate: each that is acknowledged came whole, and the ear
/// hears it at that rate, with the color of the network from the station and with none from the access point.
fn every_he_rate(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let (ap, own) = joined(cx, Protection::Sealed(Key::First), Reserves::Nothing)?;
    let listening = ear::the_laptop_listens(cx, "every-he-rate.pcap", CHANNEL)?;
    let rates: Vec<_> = EVERY_MCS
        .map(|mcs| (mcs, HeGuard::Ltf2xNs800))
        .chain(GUARDED)
        .map(|(mcs, guard)| (mcs, guard, HeCarriers::Single))
        .collect();
    let mut wrong = alone_at(cx, &rates)?;
    let (file, _) = ear::heard(listening)?;
    wrong.extend(the_ear_says(cx, &file, (ap, own), &rates, "alone")?);
    check(wrong.is_empty(), wrong.join("; "))
}

/// Full frames alone, both ways, at each of `rates`: what was wrong.
fn alone_at(cx: &mut Cx<'_>, rates: &[At]) -> Result<Vec<String>, Failure> {
    let [station, _] = STATIONS;
    let mut wrong = Vec::new();
    for &(mcs, guard, carriers) in rates {
        for (from, to) in [(AP, station), (station, AP)] {
            goes_on(cx, from, (mcs, guard, carriers))?;
            let name = match carriers {
                HeCarriers::Single => format!("mcs{mcs}-{guard:?}"),
                HeCarriers::Dual => format!("mcs{mcs}-{guard:?}-dual"),
            };
            wrong.extend(at_a_rate(cx, (from, to), &name)?);
        }
    }
    Ok(wrong)
}

/// The rates that have dual carriers with them, and beside each the same without: alone, then the slowest and the fastest of
/// them in aggregates. The ear reads the bit in the PPDU's own signal field.
fn he_dual_carriers(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let (ap, own) = joined(cx, Protection::Sealed(Key::First), Reserves::Nothing)?;
    let listening = ear::the_laptop_listens(cx, "he-dual-carriers.pcap", CHANNEL)?;
    let rates: Vec<_> = OF_DUAL_CARRIERS
        .into_iter()
        .flat_map(|mcs| {
            [HeCarriers::Dual, HeCarriers::Single]
                .map(|carriers| (mcs, HeGuard::Ltf2xNs800, carriers))
        })
        .collect();
    let mut wrong = alone_at(cx, &rates)?;
    for role in [station, AP] {
        let asked = Agree {
            at: 0,
            category: Category::BestEffort,
        };
        let agreed = cx.device(role)?.call(asked, STEP)?;
        check(
            matches!(agreed, Agreed::Agreed { window } if window > 1),
            format!("{role} asked: {agreed:?}"),
        )?;
    }
    for (first, (mcs, long)) in [(0, (0, Long::Short)), (FRAMES, (4, Long::Full))] {
        for (from, to) in [(station, AP), (AP, station)] {
            goes_on(cx, from, (mcs, HeGuard::Ltf2xNs800, HeCarriers::Dual))?;
            let what = (first, long, Category::BestEffort);
            aggregated(cx, (from, to), what, &format!("dual/mcs{mcs}-{long:?}"))?;
        }
    }
    let (file, _) = ear::heard(listening)?;
    wrong.extend(the_ear_says(cx, &file, (ap, own), &rates, "dual")?);
    check(wrong.is_empty(), wrong.join("; "))
}

/// The ear heard each of `rates` of either board, and what else it heard of them: every PPDU of the station carries the
/// color of its network, and the access point's none.
fn the_ear_says(
    cx: &mut Cx<'_>,
    file: &[u8],
    (ap, own): (Eui48, Eui48),
    rates: &[At],
    name: &str,
) -> Result<Vec<String>, Failure> {
    let [station, _] = STATIONS;
    let mut others = Vec::new();
    for (role, address, color) in [(AP, ap, 0), (station, own, COLOR)] {
        let heard = heard(file, address).map_err(|error| {
            Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"))
        })?;
        keep(cx, "laptop", &format!("{name}/heard-of-{role}"), &heard);
        let asked: Vec<_> = rates
            .iter()
            .map(|&rate| said(air(rate), Some(color)))
            .collect();
        for wanted in &asked {
            let count = heard.get(wanted).copied().unwrap_or(0);
            if count < HEARD {
                return Err(Failure::NotJudged(
                    Cause::Evidence,
                    format!("the ear heard {count} frames of {role} as {wanted}: {heard:?}"),
                ));
            }
        }
        others.extend(
            heard
                .iter()
                .filter(|(what, _)| !asked.contains(what))
                .map(|(what, count)| format!("{count} frames of {role} as {what}")),
        );
    }
    Ok(others)
}

/// Aggregates both ways at the slowest rate and at the fastest, of short frames and of full ones: open, then sealed, and
/// sealed under the next key.
fn he_aggregates(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    for (protection, name) in [
        (Protection::Open, "open"),
        (Protection::Sealed(Key::First), "sealed"),
    ] {
        let boards = joined(cx, protection, Reserves::Nothing)?;
        let listening =
            ear::the_laptop_listens(cx, &format!("he-aggregates-{name}.pcap"), CHANNEL)?;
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
                format!("{name}: {role} asked: {agreed:?}"),
            )?;
        }
        let mut first = 0;
        for (mcs, long) in [
            (0, Long::Short),
            (0, Long::Full),
            (9, Long::Short),
            (9, Long::Full),
        ] {
            both_aggregate(cx, (mcs, long), first, name)?;
            first = first.saturating_add(FRAMES);
        }
        if protection != Protection::Open {
            for role in [AP, station] {
                renew(cx, role, 0, Key::Second)?;
            }
            both_aggregate(cx, (9, Long::Full), first, "renewed")?;
        }
        let (file, _) = ear::heard(listening)?;
        let rates = [0, 9].map(|mcs| (mcs, HeGuard::Ltf2xNs800, HeCarriers::Single));
        let others = the_ear_says(cx, &file, boards, &rates, name)?;
        check(others.is_empty(), others.join("; "))?;
    }
    Ok(())
}

fn both_aggregate(
    cx: &mut Cx<'_>,
    (mcs, long): (u8, Long),
    first: u16,
    name: &str,
) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    for (from, to) in [(station, AP), (AP, station)] {
        goes_at(cx, from, mcs, HeGuard::Ltf2xNs800)?;
        let name = format!("he-{name}/mcs{mcs}-{long:?}");
        let settled = aggregated(cx, (from, to), (first, long, Category::BestEffort), &name)?;
        check(
            mcs != 0 || long == Long::Short || settled.longest <= FULL_AT_MCS0,
            format!("{name}: {from} sent {} full frames in one", settled.longest),
        )?;
    }
    Ok(())
}

/// Frames alone at HE-MCS 0, short and full, both ways, in an open BSS and in a sealed one: each that is acknowledged came
/// whole. The subframe's padding ends with the PSDU in the open full one, of 1 538 octets with its FCS, and in the sealed
/// short one, of 254: a sender that counts it into the PPDU's length has neither acknowledged.
fn lone_he_frames(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    let mut wrong = Vec::new();
    for (bss, protection) in [
        ("open", Protection::Open),
        ("sealed", Protection::Sealed(Key::First)),
    ] {
        joined(cx, protection, Reserves::Nothing)?;
        for (from, to) in [(AP, station), (station, AP)] {
            goes_at(cx, from, 0, HeGuard::Ltf2xNs800)?;
            for long in [Long::Short, Long::Full] {
                let name = format!("lone-{bss}-{long:?}");
                wrong.extend(alone(cx, (from, to), long, &name)?);
            }
        }
    }
    check(wrong.is_empty(), wrong.join("; "))
}

/// MEASURE (tasks/772, 11): HE PPDUs of the shapes that the data sheet does not name, both ways, between HE SU ones.
fn formats(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const PLAIN: HeGuard = HeGuard::Ltf2xNs800;
    const ROWS: [(&str, u32, u8, HeGuard); 19] = [
        ("su", 0, 0, PLAIN),
        ("su", 0, 4, PLAIN),
        ("su", 0, 9, PLAIN),
        ("ltf1x", 1, 0, PLAIN),
        ("ltf1x", 1, 4, PLAIN),
        ("ltf1x", 1, 9, PLAIN),
        ("ldpc", 2, 0, PLAIN),
        ("ldpc", 2, 4, PLAIN),
        ("ldpc", 2, 7, PLAIN),
        ("ldpc", 2, 9, PLAIN),
        ("ldpc-no-extra", 3, 0, PLAIN),
        ("ldpc-no-extra", 3, 9, PLAIN),
        ("er", 4, 0, PLAIN),
        ("er", 4, 1, PLAIN),
        ("er", 4, 2, PLAIN),
        ("er", 4, 0, HeGuard::Ltf2xNs1600),
        ("er", 4, 0, HeGuard::Ltf4xNs3200),
        ("er106", 6, 0, PLAIN),
        ("su-again", 0, 0, PLAIN),
    ];
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    let listening = ear::the_laptop_listens(cx, "formats.pcap", CHANNEL)?;
    let shaped = |shape: u32| oer_hil_services_wifi_port::WatchChannel {
        micros: shape << 24 | 1_000,
    };
    for (row, (shape, code, mcs, guard)) in ROWS.into_iter().enumerate() {
        for (from, to) in [(station, AP), (AP, station)] {
            goes_at(cx, from, mcs, guard)?;
            for long in [Long::Full, Long::Short] {
                let name = format!("shape-{row:02}-{shape}-mcs{mcs}-{guard:?}-{long:?}-of-{from}");
                let _before = cx.device(from)?.call(shaped(code), STEP)?;
                let _before = cx.device(to)?.call(shaped(0), STEP)?;
                let _wrong = alone(cx, (from, to), long, &name)?;
                let came = cx.device(to)?.call(shaped(0), STEP)?;
                keep(cx, to, &format!("{name}/came"), &came);
                let _behind = cx.device(from)?.call(shaped(0), STEP)?;
            }
        }
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 26): what the receiver counts and how long the channel is busy beside such PPDUs.
fn refusals(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const ROWS: [(&str, u32, u8); 26] = [
        ("nobody", 0, 0xff),
        ("su", 0, 0),
        ("ldpc", 2, 0),
        ("ldpc", 2, 4),
        ("ldpc", 2, 9),
        ("ltf1x", 1, 0),
        ("ltf1x", 1, 4),
        ("er", 4, 0),
        ("er106", 6, 0),
        ("er106-a2-29", 8, 0),
        ("er106-a2-30", 9, 0),
        ("er106-a2-31", 10, 0),
        ("er106-19", 11, 0),
        ("er106-20", 12, 0),
        ("er106-21", 13, 0),
        ("er106-22", 14, 0),
        ("er106-23", 15, 0),
        ("er106-24", 16, 0),
        ("er106", 6, 0),
        ("ht", 0, 0x80),
        ("ht-ldpc", 7, 0x80),
        ("ht", 0, 0x87),
        ("ht-ldpc", 7, 0x87),
        ("ht-ldpc", 7, 0x84),
        ("su", 0, 0),
        ("nobody", 0, 0xff),
    ];
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    let listening = ear::the_laptop_listens(cx, "refusals.pcap", CHANNEL)?;
    let shaped = |shape: u32| oer_hil_services_wifi_port::WatchChannel {
        micros: shape << 24 | 200,
    };
    for (row, (shape, code, mcs)) in ROWS.into_iter().enumerate() {
        let name = format!("refused-{row:02}-{shape}-mcs{}", mcs & 0x7f);
        if mcs == 0xff {
            let _before = cx.device(AP)?.call(shaped(0), STEP)?;
            std::thread::sleep(Duration::from_millis(400));
        } else {
            if mcs & 0x80 == 0 {
                goes_at(cx, station, mcs, HeGuard::Ltf2xNs800)?;
            } else {
                let rate = Rate::Ht {
                    mcs: mcs & 0x7f,
                    width: Width::Mhz20,
                };
                let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
                check(set == RateSet::Set, format!("{set:?}"))?;
            }
            let _before = cx.device(station)?.call(shaped(code), STEP)?;
            let _before = cx.device(AP)?.call(shaped(0), STEP)?;
            let _wrong = alone(cx, (station, AP), Long::Full, &name)?;
        }
        let came = cx.device(AP)?.call(shaped(0), STEP)?;
        keep(cx, AP, &format!("{name}/came"), &came);
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 26, 5): each bit of two words of the baseband turned over by itself at the receiver, with frames of
/// the two shapes and of HE SU sent to it, and put back.
fn receiver_bits(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    let rows = [6, 7, 0, 1, 2, 3, 8, 9, 10_u32]
        .into_iter()
        .map(|bit| (0_u32, bit))
        .chain((6..=31).map(|bit| (1, bit)));
    beside(cx, "bits-none-before")?;
    for (place, bit) in rows {
        let name = format!("bits-{place}-{bit:02}");
        let turn = oer_hil_services_wifi_port::WatchChannel {
            micros: 0xf000_0000 | place << 22 | bit,
        };
        let there = cx.device(AP)?.call(turn, STEP)?;
        keep(cx, AP, &format!("{name}/there"), &there);
        let beside_it = beside(cx, &name);
        let back = cx.device(AP).and_then(|device| device.call(turn, STEP));
        let whole = match back {
            Ok(back) => {
                keep(cx, AP, &format!("{name}/back"), &back);
                few(cx, 0, &format!("{name}/su-behind"))
            }
            Err(error) => Err(error),
        };
        if beside_it.is_err() || !matches!(whole, Ok(FEW)) {
            cx.measure(
                format!("{name}/lost"),
                serde_json::json!(format!("{beside_it:?} {whole:?}")),
            );
            joined(cx, Protection::Open, Reserves::Nothing)?;
        }
    }
    beside(cx, "bits-none-behind")?;
    let _off = cx.device(station)?;
    Ok(())
}

const FEW: u16 = 20;

/// MEASURE: the receiver's counts of 106 tones from a boot of their own, for a count stands at its end; and what the two
/// bits that stop HE leave of the other formats.
fn refused_anew(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    for (number, code) in [6, 0, 6, 3, 7].into_iter().enumerate() {
        few(cx, code, &format!("bits-anew-{number}/shape{code}"))?;
    }
    let _plain = cx.device(station)?.call(asks(10), STEP)?;
    for bit in [3_u32, 8, 4] {
        let turn = asks(0xf000_0000 | bit);
        if bit != 4 {
            let _there = cx.device(AP)?.call(turn, STEP)?;
        }
        for rate in [
            Rate::Dsss1M,
            Rate::Ofdm24M,
            Rate::Ht {
                mcs: 0,
                width: Width::Mhz20,
            },
            Rate::He {
                mcs: 0,
                guard: HeGuard::Ltf2xNs800,
                carriers: HeCarriers::Single,
            },
        ] {
            let set = cx.device(station)?.call(SetRate { rate }, STEP)?;
            check(set == RateSet::Set, format!("{set:?}"))?;
            let what = if bit == 4 {
                "none".to_owned()
            } else {
                bit.to_string()
            };
            let _wrong = at_a_rate(cx, (station, AP), &format!("stops-{what}-{rate:?}"))?;
        }
        if bit != 4 {
            let _back = cx.device(AP)?.call(turn, STEP)?;
        }
    }
    Ok(())
}

/// MEASURE (tasks/772, 26): the words that change by themselves, in silence, behind single frames of two boards by four rates
/// and three powers, and beside the beacons of the laptop.
fn receiver_words(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_lab_records::laptop::{
        LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, LaptopOperation,
    };
    use oer_lab_records::router::{RouterChannelWidth, RouterSecurity};
    crate::afresh(cx, Protection::Open)?;
    let reads = |cx: &mut Cx<'_>, name: String| -> Result<(), Failure> {
        let words = cx.device(AP)?.call(of_the_block(6, 0, 0), STEP)?;
        keep(cx, AP, &name, &words);
        Ok(())
    };
    for at in 0..12 {
        std::thread::sleep(Duration::from_millis(100));
        reads(cx, format!("words-silence/{at:02}"))?;
    }
    for round in 0..2 {
        for from in STATIONS {
            for weaker in [0_u32, 10] {
                weaker_by(cx, from, weaker)?;
                for (what, rate) in [
                    ("dsss", Rate::Dsss1M),
                    ("ofdm24", Rate::Ofdm24M),
                    ("ht0", HT0),
                    ("ht7", HT7),
                ] {
                    let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
                    check(set == RateSet::Set, format!("{set:?}"))?;
                    for at in 0..5 {
                        let send = Send {
                            to: 0,
                            first: 0,
                            frames: 1,
                            long: Long::Full,
                            pace: Pace::AtOnce,
                            category: Category::BestEffort,
                        };
                        let sent = settled(from, cx.device(from)?.call(send, STEP)?)?;
                        reads(
                            cx,
                            format!(
                                "words-{from}/{what}-w{weaker:02}-{round}{at}-ack{}",
                                sent.acknowledged
                            ),
                        )?;
                    }
                }
            }
        }
    }
    let serves = cx.operate(
        "words-laptop",
        Operation::Laptop {
            request: LaptopOperation::Serve {
                ssid: "oer-hil-words".to_owned(),
                passphrase: "for-nobody-to-join".to_owned(),
                channel: CHANNEL.primary(),
                network: LaptopNetwork::Ht {
                    width: RouterChannelWidth::Mhz20,
                    security: RouterSecurity::Wpa3,
                    coexistence: LaptopCoexistence::Ignored,
                    beacons: LaptopBeacons::Open,
                    name: LaptopName::Unsaid,
                },
            },
        },
    )?;
    serves.ready(Duration::from_secs(30))?;
    for at in 0..30 {
        std::thread::sleep(Duration::from_millis(37));
        reads(cx, format!("words-laptop/{at:02}"))?;
    }
    let _served = serves.end(Duration::from_secs(20))?;
    for at in 0..12 {
        std::thread::sleep(Duration::from_millis(100));
        reads(cx, format!("words-silence/behind-{at:02}"))?;
    }
    Ok(())
}

/// MEASURE (tasks/764, 20): the level at the receiver by each step of the sender's gain table, down to its beginning, and the
/// refusal of the next.
fn power_ladder(cx: &mut Cx<'_>) -> Result<(), Failure> {
    crate::afresh(cx, Protection::Open)?;
    for from in STATIONS {
        for (what, rate) in [("ofdm24", Rate::Ofdm24M), ("ht0", HT0), ("ht7", HT7)] {
            let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
            check(set == RateSet::Set, format!("{set:?}"))?;
            for steps in [0_u32, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0] {
                weaker_by(cx, from, steps)?;
                for at in 0..5 {
                    let send = Send {
                        to: 0,
                        first: 0,
                        frames: 1,
                        long: Long::Full,
                        pace: Pace::AtOnce,
                        category: Category::BestEffort,
                    };
                    let sent = settled(from, cx.device(from)?.call(send, STEP)?)?;
                    let words = cx.device(AP)?.call(of_the_block(6, 0, 0), STEP)?;
                    let acked = sent.acknowledged;
                    let name = format!("ladder-{from}/{what}-{steps:02}-{at}-ack{acked}");
                    keep(cx, AP, &name, &words);
                }
            }
        }
        check(
            weaker_by(cx, from, 11).is_err(),
            "a step below the table's beginning was taken".to_owned(),
        )?;
        weaker_by(cx, from, 0)?;
    }
    Ok(())
}

/// The board's data goes so many steps of the gain table weaker; the board refuses one below the table's beginning.
pub(crate) fn weaker_by(cx: &mut Cx<'_>, role: &str, steps: u32) -> Result<(), Failure> {
    use oer_hil_services_wifi_port::ChannelWatched;
    let told = cx
        .device(role)?
        .call(asks(0xf080_0000 | 7 << 17 | steps), STEP)?;
    keep(cx, role, &format!("weaker-by-{steps}"), &told);
    let ChannelWatched::Watched([first, ..]) = told else {
        return Err(Failure::Defect(format!("{told:?}")));
    };
    check(
        first.lasted == 1,
        format!("{steps} steps are more than {}", first.busy),
    )
}

/// MEASURE (tasks/772, 26): what the stand's router, which announces 1x HE-LTF, LDPC and 106 tones, receives of them.
fn to_the_router(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [station, _] = STATIONS;
    joined(cx, Protection::Open, Reserves::Nothing)?;
    // One more than the table has is refused, and what goes stays as it was.
    let refused = weaker_by(cx, station, 200);
    check(refused.is_err(), "200 steps were taken".to_owned())?;
    let listening = ear::listens(cx, "router.pcap", CHANNEL)?;
    for (row, (shape, code, mcs)) in [
        ("su", 0, 0),
        ("ltf1x", 1, 0),
        ("ltf1x", 1, 4),
        ("ltf1x", 1, 9),
        ("er", 4, 0),
        ("er106", 6, 0),
        ("ldpc", 2, 0),
        ("ldpc", 2, 9),
        ("su", 0, 9),
    ]
    .into_iter()
    .enumerate()
    {
        goes_at(cx, station, mcs, HeGuard::Ltf2xNs800)?;
        for long in [Long::Full, Long::Short] {
            let _shape = cx.device(station)?.call(asks(code << 24 | 10), STEP)?;
            let name = format!("router-{row}-{shape}-mcs{mcs}-{long:?}");
            let _wrong = alone(cx, (station, AP), long, &name)?;
        }
    }
    ear::heard(listening).map(|_| ())
}

const HT0: Rate = Rate::Ht {
    mcs: 0,
    width: Width::Mhz20,
};
const HT7: Rate = Rate::Ht {
    mcs: 7,
    width: Width::Mhz20,
};

const fn asks(micros: u32) -> oer_hil_services_wifi_port::WatchChannel {
    oer_hil_services_wifi_port::WatchChannel { micros }
}

/// Of the receiver's block: what is asked, of which word and bit.
const fn of_the_block(kind: u32, word: u32, bit: u32) -> oer_hil_services_wifi_port::WatchChannel {
    asks(0xf080_0000 | kind << 17 | word << 5 | bit)
}

/// MEASURE (tasks/772, 26, 5): the receiver's block, word by word.
fn receiver_block(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let from = std::env::var("OER_FROM_WORD")
        .ok()
        .and_then(|word| word.parse().ok())
        .unwrap_or(0_u32);
    joined(cx, Protection::Open, Reserves::Nothing)?;
    kept(cx)?;
    for first in (0..256).step_by(16) {
        let words = cx.device(AP)?.call(of_the_block(5, first, 0), STEP)?;
        keep(cx, AP, &format!("block-kept/{first:03}"), &words);
    }
    for word in from..256 {
        if of_a_word(cx, word, None).is_ok() {
            continue;
        }
        // The reception went, or another word stands otherwise: which bit it was is asked one by one.
        renewed(cx)?;
        for bit in 0..32 {
            if let Err(error) = of_a_word(cx, word, Some(bit)) {
                cx.measure(
                    format!("block-{word:03}/bit-{bit:02}/lost"),
                    serde_json::json!(format!("{error:?}")),
                );
                renewed(cx)?;
            }
        }
    }
    Ok(())
}

fn renewed(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined(cx, Protection::Open, Reserves::Nothing)?;
    kept(cx)
}

fn kept(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.device(AP)?.call(of_the_block(1, 0, 0), STEP).map(|_| ())
}

/// The bits of a word, or one of them, turned over while LDPC comes: an error where HE SU does not come behind it, or
/// where another word of the block does not stand as it was kept.
fn of_a_word(cx: &mut Cx<'_>, word: u32, bit: Option<u32>) -> Result<(), Failure> {
    use oer_hil_services_wifi_port::ChannelWatched;
    let [station, _] = STATIONS;
    let name = bit.map_or_else(
        || format!("block-{word:03}"),
        |bit| format!("block-{word:03}/bit-{bit:02}"),
    );
    let holds = if bit.is_some() {
        1
    } else {
        let first = cx.device(AP)?.call(of_the_block(2, word, 0), STEP)?;
        keep(cx, AP, &format!("{name}/holds"), &first);
        let ChannelWatched::Watched([_, holds, ..]) = first else {
            return Err(Failure::Defect(format!("{first:?}")));
        };
        holds.lasted.count_ones()
    };
    let told = if holds == 0 {
        None
    } else {
        goes_at(cx, station, 4, HeGuard::Ltf2xNs800)?;
        let _shape = cx.device(station)?.call(asks(2 << 24 | 10), STEP)?;
        let _before = take(cx, AP)?;
        let send = Send {
            to: 0,
            first: 0,
            frames: u16::try_from(holds * 45 + 60).unwrap_or(u16::MAX),
            long: Long::Full,
            pace: Pace::AtOnce,
            category: Category::BestEffort,
        };
        let going = cx.device(station)?.post(send)?;
        let asked = match bit {
            None => of_the_block(3, word, 0),
            Some(bit) => of_the_block(4, word, bit),
        };
        let told = cx.device(AP).and_then(|device| device.call(asked, STEP));
        let sent = cx.device(station)?.wait(going, STEP)?;
        keep(cx, station, &format!("{name}/sent"), &sent);
        let told = told?;
        keep(cx, AP, &format!("{name}/turned"), &told);
        Some(told)
    };
    if let Some(ChannelWatched::Watched([_, _, tried, ..])) = told {
        check(tried.busy == 0, format!("{} words changed", tried.busy))?;
    }
    // One of twenty is lost to a neighbour now and then.
    let whole = few(cx, 0, &format!("{name}/su-behind"))?;
    check(whole >= 15, format!("{whole} of {FEW} came"))
}

/// LDPC, 1x HE-LTF and HE SU to the access point, beside what stands there.
fn beside(cx: &mut Cx<'_>, name: &str) -> Result<(), Failure> {
    for (shape, code) in [("ldpc", 2), ("ltf1x", 1), ("su", 0)] {
        few(cx, code, &format!("{name}/{shape}"))?;
    }
    Ok(())
}

/// A few full frames of a shape at HE-MCS 0: how many came whole.
fn few(cx: &mut Cx<'_>, code: u32, name: &str) -> Result<u16, Failure> {
    let [station, _] = STATIONS;
    let shaped = |shape: u32| oer_hil_services_wifi_port::WatchChannel {
        micros: shape << 24 | 10,
    };
    goes_at(cx, station, 0, HeGuard::Ltf2xNs800)?;
    let _before = cx.device(station)?.call(shaped(code), STEP)?;
    let _before = cx.device(AP)?.call(shaped(0), STEP)?;
    take(cx, AP)?;
    let send = Send {
        to: 0,
        first: 0,
        frames: FEW,
        long: Long::Full,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let sent = settled(station, cx.device(station)?.call(send, STEP)?)?;
    let received = take(cx, AP)?;
    let came = cx.device(AP)?.call(shaped(0), STEP)?;
    keep(cx, AP, &format!("{name}/came"), &came);
    let [of, ..] = received.from;
    cx.measure(
        format!("{name}/whole"),
        serde_json::json!([sent.acknowledged, of.whole, of.mismatched]),
    );
    Ok(of.whole)
}

/// The access point and the first station, from new boots, linked with QoS; their addresses.
pub(crate) fn joined(
    cx: &mut Cx<'_>,
    protection: Protection,
    reserves: Reserves,
) -> Result<(Eui48, Eui48), Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, station)?.station;
    let group = match protection {
        Protection::Open => Protection::Open,
        Protection::Sealed(_) => Protection::Sealed(Key::Third),
    };
    start_bss(cx, AP, group)?;
    for (role, peer) in [(AP, own), (station, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection,
            traffic: Traffic::Qos,
            reserves,
        };
        join(cx, role, link)?;
    }
    Ok((Eui48::new(ap), Eui48::new(own)))
}

pub(crate) fn goes_at(cx: &mut Cx<'_>, role: &str, mcs: u8, guard: HeGuard) -> Result<(), Failure> {
    goes_on(cx, role, (mcs, guard, HeCarriers::Single))
}

fn goes_on(cx: &mut Cx<'_>, role: &str, (mcs, guard, carriers): At) -> Result<(), Failure> {
    let rate = Rate::He {
        mcs,
        guard,
        carriers,
    };
    let set = cx.device(role)?.call(SetRate { rate }, STEP)?;
    check(set == RateSet::Set, format!("{role}: {rate:?}: {set:?}"))
}

/// [`FRAMES`] full frames of one board to the other ([`alone`]).
pub(crate) fn at_a_rate(
    cx: &mut Cx<'_>,
    ways: (&str, &str),
    name: &str,
) -> Result<Option<String>, Failure> {
    alone(cx, ways, Long::Full, name)
}

/// [`FRAMES`] frames so long of one board to the other. How many are acknowledged is a measure; each that is came whole.
fn alone(
    cx: &mut Cx<'_>,
    (from, to): (&str, &str),
    long: Long,
    name: &str,
) -> Result<Option<String>, Failure> {
    take(cx, to)?;
    let send = Send {
        to: 0,
        first: 0,
        frames: FRAMES,
        long,
        pace: Pace::AtOnce,
        category: Category::BestEffort,
    };
    let sent = cx.device(from)?.call(send, STEP)?;
    let received = take(cx, to)?;
    keep(cx, from, &format!("{name}/sent"), &sent);
    keep(cx, to, &format!("{name}/received"), &received);
    let settled = settled(from, sent)?;
    let [of, ..] = received.from;
    let holds = settled.acknowledged > 0
        && (settled.acknowledged..=FRAMES).contains(&of.whole)
        && of.mismatched == 0
        && !received.needs_stop;
    Ok((!holds).then(|| format!("{name}: {from} sent {settled:?}, {to} received {of:?}")))
}

/// What the rate is on the air.
fn air((mcs, guard, carriers): At) -> Option<PhyRate> {
    let guard = match guard {
        HeGuard::Ltf2xNs800 => HeGiLtf::Ltf2xGi800Ns,
        HeGuard::Ltf2xNs1600 => HeGiLtf::Ltf2xGi1600Ns,
        HeGuard::Ltf4xNs3200 => HeGiLtf::Ltf4xGi3200Ns,
    };
    HeRate::new(
        HeMcs::new(mcs)?,
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        guard,
        FecCoding::Bcc,
        match carriers {
            HeCarriers::Single => Dcm::NotUsed,
            HeCarriers::Dual => Dcm::Used,
        },
    )
    .map(PhyRate::He)
}

/// A rate and a color in words.
fn said(rate: Option<PhyRate>, color: Option<u8>) -> String {
    let rate = match rate {
        Some(PhyRate::He(rate)) => format!(
            "HE-MCS {}{} {:?} {:?}",
            rate.mcs().index(),
            if rate.dcm() { " DCM" } else { "" },
            rate.gi_ltf(),
            rate.fec()
        ),
        Some(rate) => format!("{rate:?}"),
        None => "a rate that is not told".to_owned(),
    };
    match color {
        Some(color) => format!("{rate}, color {color}"),
        None => rate,
    }
}

/// The data frames of `sender` in a capture: how many came at each rate with each color.
fn heard(octets: &[u8], sender: Eui48) -> Result<BTreeMap<String, u64>, Refusal> {
    let mut heard: BTreeMap<String, u64> = BTreeMap::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let of_sender = AddressFields::parse(received.frame).is_ok_and(|fields| {
            fields.control().kind() == FrameType::Data && fields.transmitter() == Some(sender)
        });
        if of_sender {
            let count = heard
                .entry(said(received.rate, received.color))
                .or_default();
            *count = count.saturating_add(1);
        }
    }
    Ok(heard)
}
