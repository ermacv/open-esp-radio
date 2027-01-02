//! MEASURE (tasks/763, R8): whether the MAC keeps two NAVs. `c` speaks as a stranger and as `b`'s access point: an RTS
//! that nobody answers, or that `ap` answers, and a Trigger with carrier sense behind it. `b`'s MAC counts.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Group, Need};
use oer_hil_services_wifi_port::{
    Air, COLOR, Cycle, Join, Measure, Move, Moved, Probe, Probed, Protection, Raw, Reserves, Stay,
    Traffic, WatchChannel,
    Who::{self, Ap, Nobody, Stranger, Third},
    Width,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::he::{CHANNEL, NEEDS};
use crate::{AP, STATIONS, STEP, boot, check, ear, join, keep, start};

pub(crate) const CASES: Group = Group::built(
    &[(AP, &["he"]), ("b", &["he"]), ("c", &["he"])],
    &[
        Case {
            name: "two-navs",
            within: Duration::from_secs(420),
            run: two_navs,
        },
        Case {
            name: "one-ndp",
            within: Duration::from_secs(400),
            run: |cx| sounded(cx, 1, &[("00-alone", 0), ("01-recipe", 1 << 16 | 1)]),
        },
        Case {
            name: "five-ndps",
            within: Duration::from_secs(400),
            run: |cx| {
                sounded(
                    cx,
                    50,
                    &[
                        ("00-alone", 0),
                        ("01-whole", 1 << 16 | 29 << 8 | 8),
                        ("02-recipe", 1 << 16 | 1),
                        ("03-one-stream", 1 << 16),
                        ("04-with-a-descriptor", 1 << 16 | 2 | 1),
                        ("05-with-a-count", 1 << 16 | 4 | 1),
                        ("06-alone", 0),
                        ("07-recipe", 1 << 16 | 1),
                        ("08-whole", 1 << 16 | 29 << 8 | 8),
                        ("09-one-stream-same-slot", 1 << 16 | 16),
                        ("10-one-stream", 1 << 16),
                    ],
                )
            },
        },
        Case {
            name: "answers-read",
            within: Duration::from_secs(150),
            run: answers_read,
        },
        Case {
            name: "scheduled",
            within: Duration::from_secs(60),
            run: scheduled,
        },
        Case {
            name: "random-units",
            within: Duration::from_secs(90),
            run: random_units,
        },
        Case {
            name: "colors",
            within: Duration::from_secs(90),
            run: colors,
        },
        Case {
            name: "feedback",
            within: Duration::from_secs(60),
            run: feedback,
        },
        Case {
            name: "status",
            within: Duration::from_secs(120),
            run: status,
        },
        Case {
            name: "doze-behind",
            within: Duration::from_secs(90),
            run: doze_behind,
        },
        Case {
            name: "doze",
            within: Duration::from_secs(120),
            run: doze,
        },
        Case {
            name: "navs-held",
            within: Duration::from_secs(150),
            run: navs_held,
        },
        Case {
            name: "navs-ended",
            within: Duration::from_secs(90),
            run: navs_ended,
        },
        Case {
            name: "navs-field",
            within: Duration::from_secs(60),
            run: navs_field,
        },
        Case {
            name: "navs-whole",
            within: Duration::from_secs(180),
            run: navs_whole,
        },
    ],
)
.leasing(&NEEDS);

/// MEASURE (tasks/772, 3): the asked board has an access point.
pub(crate) const WITH_AN_ACCESS_POINT: Group = Group::built(
    &[
        (AP, &["access-point", "he"]),
        ("b", &["he"]),
        ("c", &["he"]),
    ],
    &[
        Case {
            name: "uplink",
            within: Duration::from_secs(200),
            run: |cx| uplink(cx, &UPLINKS),
        },
        Case {
            name: "colored-answers",
            within: Duration::from_secs(90),
            run: colored_answers,
        },
        Case {
            name: "uplink-more",
            within: Duration::from_secs(120),
            run: |cx| uplink(cx, &MORE),
        },
        Case {
            name: "uplink-last",
            within: Duration::from_secs(90),
            run: |cx| uplink(cx, &LAST),
        },
        Case {
            name: "random-bits",
            within: Duration::from_secs(400),
            run: |cx| random_bits(cx, &EACH_ALONE),
        },
        Case {
            name: "random-halves",
            within: Duration::from_secs(400),
            run: |cx| random_bits(cx, &HALVES),
        },
        Case {
            name: "identifier-zero",
            within: Duration::from_secs(200),
            run: identifier_zero,
        },
        Case {
            name: "what-stays",
            within: Duration::from_secs(400),
            run: what_stays,
        },
        Case {
            name: "durations",
            within: Duration::from_secs(300),
            run: durations,
        },
        Case {
            name: "one-lies",
            within: Duration::from_secs(300),
            run: one_lies,
        },
        Case {
            name: "by-hand",
            within: Duration::from_secs(400),
            run: by_hand,
        },
        Case {
            name: "start-bits",
            within: Duration::from_secs(400),
            run: |cx| start_bits(cx, TWO_BITS, false),
        },
        Case {
            name: "start-bit-17",
            within: Duration::from_secs(1_500),
            run: |cx| start_bits(cx, BIT_17, true),
        },
    ],
)
.leasing(&NEEDS);

/// MEASURE: the case that speaks on the second channel leases both.
pub(crate) const ON_BOTH: Group = Group::built(
    &[(AP, &["he"]), ("b", &["he"]), ("c", &["he"])],
    &[Case {
        name: "navs-second",
        within: Duration::from_secs(90),
        run: navs_second,
    }],
)
.leasing(&BOTH_NEEDS);

const BOTH: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz40Below) {
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel has one below it"),
};
const BOTH_NEEDS: [Need; 2] = ear::needs_the_laptop(BOTH);
/// The second channel of the boards' own.
const SECOND: u8 = crate::HOME - 4;

const TIMES: u8 = 100;

/// A row: the reservations of `c`, one behind the other for as long as the row lasts; the CF-End that `ap` sends ahead
/// of each of its Triggers; and whether these ask for carrier sense.
type Row = (&'static str, Option<(Who, Who, bool)>, Option<Who>, bool);

const STRANGE: Option<(Who, Who, bool)> = Some((Stranger, Third, false));
const OURS: Option<(Who, Who, bool)> = Some((Ap, Third, false));

const ROWS: [Row; 11] = [
    ("none", None, None, true),
    ("stranger", STRANGE, None, true),
    ("ap", OURS, None, true),
    ("stranger-no-sense", STRANGE, None, false),
    ("stranger-ended-by-ap", STRANGE, Some(Ap), true),
    ("stranger-ended-by-it", STRANGE, Some(Stranger), true),
    ("ap-ended-by-stranger", OURS, Some(Stranger), true),
    ("ap-ended-by-it", OURS, Some(Ap), true),
    ("again-none", None, None, true),
    ("again-stranger", STRANGE, None, true),
    ("again-ap", OURS, None, true),
];

const OWN: [Row; 5] = [
    ("own-none", None, None, true),
    ("own-stranger", STRANGE, None, true),
    ("own-ap", OURS, None, true),
    ("own-again-stranger", STRANGE, None, true),
    ("own-again-ap", OURS, None, true),
];

const WIDE: [Row; 5] = [
    ("40-none", None, None, true),
    ("40-primary", STRANGE, None, true),
    ("40-both", Some((Stranger, Third, true)), None, true),
    ("40-both-ap", Some((Ap, Third, true)), None, true),
    ("40-again-none", None, None, true),
];

fn two_navs(cx: &mut Cx<'_>) -> Result<(), Failure> {
    meet(cx, Width::Mhz20)?;
    rows(cx, "own-frames.pcap", &OWN, STATIONS[0])?;
    rows(cx, "two-navs.pcap", &ROWS, AP)?;
    meet(cx, Width::Mhz40)?;
    rows(cx, "two-navs-40.pcap", &WIDE, AP)
}

/// MEASURE (tasks/772, 23): a reservation of 4 096 us by the signal field of an HE PPDU, of the network's color or of
/// another; read, the frame in it says a Duration, and unread, by LDPC, it says nothing.
const fn air(color: u8, txop: u8, unread: bool) -> Option<Air> {
    Some(Air {
        color,
        txop,
        unread,
        software: true,
    })
}
const FOREIGN: u8 = 0x2a;
/// 512 us and 28 times 128.
const LONG: u8 = 57;
/// 512 us and 12 times 128: 2 048.
const SHORT: u8 = 25;
const NOBODY: Option<Air> = None;
const THEIRS: Option<Air> = air(FOREIGN, LONG, true);
const OWNS: Option<Air> = air(COLOR, LONG, true);

/// The reservations, the CF-End behind them, and whether the Trigger asks for carrier sense.
type Whole = (&'static str, [Option<Air>; 2], Option<Who>, bool);

const WHOLE: [Whole; 17] = [
    ("none", [NOBODY; 2], None, true),
    ("none-stranger-ends", [NOBODY; 2], Some(Stranger), true),
    ("theirs", [THEIRS, NOBODY], None, true),
    ("theirs-no-sense", [THEIRS, NOBODY], None, false),
    (
        "theirs-untold",
        [air(FOREIGN, 127, true), NOBODY],
        None,
        true,
    ),
    (
        "theirs-read",
        [air(FOREIGN, LONG, false), NOBODY],
        None,
        true,
    ),
    ("theirs-colorless", [air(0, LONG, true), NOBODY], None, true),
    ("owns", [OWNS, NOBODY], None, true),
    (
        "theirs-stranger-ends",
        [THEIRS, NOBODY],
        Some(Stranger),
        true,
    ),
    ("theirs-ap-ends", [THEIRS, NOBODY], Some(Ap), true),
    ("owns-stranger-ends", [OWNS, NOBODY], Some(Stranger), true),
    ("owns-ap-ends", [OWNS, NOBODY], Some(Ap), true),
    ("both", [THEIRS, OWNS], None, true),
    ("both-stranger-ends", [THEIRS, OWNS], Some(Stranger), true),
    ("both-ap-ends", [THEIRS, OWNS], Some(Ap), true),
    (
        "theirs-short-owns-long",
        [air(FOREIGN, SHORT, true), OWNS],
        None,
        true,
    ),
    ("again-none", [NOBODY; 2], None, true),
];

/// The reservations by a frame's Duration, in microseconds; the CF-End behind them; whether the Trigger asks for carrier
/// sense.
type Held = (&'static str, [Option<(Who, u16)>; 2], Option<Who>, bool);
const THEIR_6: Option<(Who, u16)> = Some((Stranger, 6_000));
const THEIR_9: Option<(Who, u16)> = Some((Stranger, 9_000));
const OWN_6: Option<(Who, u16)> = Some((Ap, 6_000));
const OWN_9: Option<(Who, u16)> = Some((Ap, 9_000));
const HELD: [Held; 18] = [
    ("none", [None; 2], None, true),
    ("their", [THEIR_9, None], None, true),
    ("their-no-sense", [THEIR_9, None], None, false),
    ("own", [OWN_9, None], None, true),
    ("their-then-own-longer", [THEIR_6, OWN_9], None, true),
    ("their-then-own-shorter", [THEIR_9, OWN_6], None, true),
    ("own-then-their-longer", [OWN_6, THEIR_9], None, true),
    ("own-then-their-shorter", [OWN_9, THEIR_6], None, true),
    ("their-ended-by-it", [THEIR_9, None], Some(Stranger), true),
    ("their-ended-by-ap", [THEIR_9, None], Some(Ap), true),
    ("own-ended-by-it", [OWN_9, None], Some(Ap), true),
    ("own-ended-by-stranger", [OWN_9, None], Some(Stranger), true),
    (
        "both-ended-by-stranger",
        [THEIR_6, OWN_9],
        Some(Stranger),
        true,
    ),
    ("both-ended-by-ap", [THEIR_6, OWN_9], Some(Ap), true),
    (
        "both-back-ended-by-stranger",
        [OWN_6, THEIR_9],
        Some(Stranger),
        true,
    ),
    ("both-back-ended-by-ap", [OWN_6, THEIR_9], Some(Ap), true),
    ("again-their", [THEIR_9, None], None, true),
    ("again-none", [None; 2], None, true),
];

/// MEASURE (tasks/772, 14): one board sends the long PPDU and the Trigger behind it, so that nothing collides: a thousand of
/// each row, of which every one is to come.
fn doze_behind(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let listening = ear::the_laptop_listens(cx, "doze-behind.pcap", CHANNEL)?;
    for (how, bits) in [
        ("off", 0b000_u32),
        ("all", 0b111),
        ("as-it-runs", 0b110),
        ("again-off", 0b000),
        ("again-all", 0b111),
    ] {
        let set = WatchChannel {
            micros: 0xf480_0000 | bits,
        };
        let set = cx.device(asks)?.call(set, STEP)?;
        keep(cx, asks, &format!("doze/{how}/set"), &set);
        for (whose, color) in [("own", COLOR), ("foreign", FOREIGN)] {
            let asked = Cycle {
                reserves: None,
                ended_by: None,
                end_after_millis: 0,
                airs: [air(color, 127, false), None],
                rest_millis: 0,
                holds: [None; 2],
                trigger: Some(false),
                after_millis: 0,
                times: 250,
            };
            let before = count(cx, None)?;
            let mut went = Vec::new();
            for _ in 0..4 {
                went.push(format!(
                    "{:?}",
                    cx.device(speaks)?.call(cycles(asked), STEP)?
                ));
            }
            let after = count(cx, None)?;
            let [taken, answers, _, withheld] =
                std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
            keep(
                cx,
                asks,
                &format!("behind/{how}/{whose}"),
                &serde_json::json!({ "went": went, "taken": taken, "answers": answers, "withheld": withheld }),
            );
        }
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 14): whether the asked board's receiver rests within a long PPDU of its network's color to another
/// station, by its own words; and whether the access point's Triggers, which go right behind those PPDUs, come to it.
fn doze(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let none = Cycle {
        reserves: None,
        ended_by: None,
        end_after_millis: 0,
        airs: [None; 2],
        rest_millis: 0,
        holds: [None; 2],
        trigger: None,
        after_millis: 0,
        times: 250,
    };
    // RX_PS_ENABLE, INTRA_PS_CHECK_BSS_COLOR_ENABLE, INTRA_PPDU_PS_ENABLE from bit 0 on.
    for (how, bits) in [
        ("as-it-runs", 0b110_u32),
        ("off", 0b000),
        ("all", 0b111),
        ("again", 0b110),
    ] {
        let set = WatchChannel {
            micros: 0xf480_0000 | bits,
        };
        let set = cx.device(asks)?.call(set, STEP)?;
        keep(cx, asks, &format!("doze/{how}/set"), &set);
        for (whose, airs) in [
            ("silence", [None; 2]),
            ("own", [air(COLOR, 127, false), None]),
            ("foreign", [air(FOREIGN, 127, false), None]),
        ] {
            let spoken = Cycle { airs, ..none };
            let going = match airs {
                [None, None] => None,
                _ => Some(cx.device(speaks)?.post(cycles(spoken))?),
            };
            let seen = cx.device(asks)?.call(
                WatchChannel {
                    micros: 0xf400_0000 | 200,
                },
                STEP,
            )?;
            keep(cx, asks, &format!("doze/{how}/{whose}"), &seen);
            if let Some(going) = going {
                let _went = cx.device(speaks)?.wait(going, STEP)?;
            }
            let listening =
                ear::the_laptop_listens(cx, &format!("doze-{how}-{whose}.pcap"), CHANNEL)?;
            let before = count(cx, None)?;
            let going = match airs {
                [None, None] => None,
                _ => Some(cx.device(speaks)?.post(cycles(spoken))?),
            };
            let asked = Cycle {
                trigger: Some(false),
                times: 200,
                ..none
            };
            let went = cx.device(AP)?.call(cycles(asked), STEP)?;
            if let Some(going) = going {
                let _went = cx.device(speaks)?.wait(going, STEP)?;
            }
            let after = count(cx, None)?;
            let [taken, answers, _, withheld] =
                std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
            ear::heard(listening).map(|_| ())?;
            keep(
                cx,
                asks,
                &format!("behind/{how}/{whose}"),
                &serde_json::json!({ "went": format!("{went:?}"), "taken": taken, "answers": answers, "withheld": withheld }),
            );
        }
    }
    Ok(())
}

/// MEASURE: both reservations at once, by one board, and a Trigger behind them; then the asked board's own frames, one
/// always waiting, behind the same.
fn navs_held(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let none = Cycle {
        reserves: None,
        ended_by: None,
        end_after_millis: 0,
        airs: [None; 2],
        rest_millis: 11,
        holds: [None; 2],
        trigger: None,
        after_millis: 0,
        times: 50,
    };
    let listening = ear::the_laptop_listens(cx, "navs-held.pcap", CHANNEL)?;
    for (name, holds, ended_by, sense) in HELD {
        let before = count(cx, None)?;
        let asked = Cycle {
            holds,
            ended_by,
            trigger: Some(sense),
            ..none
        };
        let went = cx.device(AP)?.call(cycles(asked), STEP)?;
        let after = count(cx, None)?;
        let [taken, answers, nulls, withheld] =
            std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
        keep(
            cx,
            asks,
            &format!("held/{name}"),
            &serde_json::json!({
                "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                "went": format!("{went:?}"),
            }),
        );
    }
    ear::heard(listening).map(|_| ())?;
    for (name, holds, ended_by, _) in HELD {
        if holds == [None; 2] {
            continue;
        }
        let listening = ear::the_laptop_listens(cx, &format!("held-own-{name}.pcap"), CHANNEL)?;
        let reserved = Cycle {
            holds,
            ended_by,
            ..none
        };
        let own = Cycle {
            rest_millis: 0,
            trigger: Some(true),
            times: 250,
            ..none
        };
        let going = cx.device(AP)?.post(cycles(reserved))?;
        let mut went = Vec::new();
        for _ in 0..3 {
            went.push(format!("{:?}", cx.device(asks)?.call(cycles(own), STEP)?));
        }
        let reserved = cx.device(AP)?.wait(going, STEP)?;
        keep(
            cx,
            asks,
            &format!("held-own/{name}"),
            &serde_json::json!({ "went": went, "reserved": format!("{reserved:?}") }),
        );
        ear::heard(listening).map(|_| ())?;
    }
    let _idle = cx.device(speaks)?;
    Ok(())
}

/// MEASURE: reservations of both kinds by RTS that are answered, and CF-Ends of both, by two boards at phases that drift; the
/// asked board has a frame of its own waiting always. When it goes says which of its NAVs stands. The speaker reserves as a
/// stranger, the third board as the access point: a CF-End of the access point first takes back the speaker's NAV, for it
/// has no HE association and drops it by any, so that it answers the third board's RTS.
fn navs_ended(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let _asked = met(cx, Width::Mhz20, CHANNEL.primary(), true)?;
    let none = Cycle {
        reserves: None,
        ended_by: None,
        end_after_millis: 0,
        airs: [None; 2],
        rest_millis: 0,
        holds: [None; 2],
        trigger: None,
        after_millis: 0,
        times: 0,
    };
    let own = Cycle {
        trigger: Some(true),
        times: 250,
        ..none
    };
    for (name, stranger, network) in [
        ("stranger", Some(None), None),
        ("stranger-ended-by-it", Some(Some(Stranger)), None),
        ("stranger-ended-by-ap", Some(Some(Ap)), None),
        ("ap", None, Some(None)),
        ("ap-ended-by-it", None, Some(Some(Ap))),
        ("ap-ended-by-stranger", None, Some(Some(Stranger))),
        ("both", Some(None), Some(Some(Ap))),
        (
            "both-ended-by-stranger",
            Some(Some(Stranger)),
            Some(Some(Ap)),
        ),
        ("both-ended-by-ap", Some(Some(Ap)), Some(Some(Ap))),
    ] {
        let listening = ear::the_laptop_listens(cx, &format!("ended-{name}.pcap"), CHANNEL)?;
        let of_the_speaker = Cycle {
            reserves: stranger.map(|_| (Stranger, Third, false)),
            ended_by: stranger.flatten(),
            end_after_millis: 4,
            after_millis: 11,
            times: 100,
            ..none
        };
        // Behind its CF-End it reserves at once; where it has none, it rests.
        let alone = stranger.is_none();
        let of_the_third = Cycle {
            reserves: network.map(|_| (Ap, Third, false)),
            ended_by: network.flatten(),
            end_after_millis: if alone { 4 } else { 13 },
            after_millis: if alone { 11 } else { 0 },
            times: 100,
            ..none
        };
        let speaking = match stranger {
            Some(_) => Some(cx.device(speaks)?.post(cycles(of_the_speaker))?),
            None => None,
        };
        let answering = match network {
            Some(_) => Some(cx.device(AP)?.post(cycles(of_the_third))?),
            None => None,
        };
        let mut went = Vec::new();
        for _ in 0..6 {
            went.push(format!("{:?}", cx.device(asks)?.call(cycles(own), STEP)?));
        }
        for (role, posted) in [(speaks, speaking), (AP, answering)] {
            if let Some(posted) = posted {
                went.push(format!(
                    "{role}: {:?}",
                    cx.device(role)?.wait(posted, STEP)?
                ));
            }
        }
        keep(cx, asks, &format!("ended/{name}"), &serde_json::json!(went));
        ear::heard(listening).map(|_| ())?;
    }
    Ok(())
}

/// MEASURE: what became of the field: as it stands in the sender's word, and as it came to the other board.
fn navs_field(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [_, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let listening = ear::the_laptop_listens(cx, "navs-field.pcap", CHANNEL)?;
    for (software, txop) in [
        (false, 57_u8),
        (true, 57),
        (true, 0),
        (true, 1),
        (true, 2),
        (true, 125),
        (true, 127),
    ] {
        let cycle = Cycle {
            reserves: None,
            ended_by: None,
            end_after_millis: 0,
            airs: [
                Some(Air {
                    color: 63,
                    txop,
                    unread: false,
                    software,
                }),
                NOBODY,
            ],
            rest_millis: 2,
            holds: [None; 2],
            trigger: None,
            after_millis: 0,
            times: 5,
        };
        let went = cx.device(speaks)?.call(cycles(cycle), STEP)?;
        let words = WatchChannel {
            micros: 0xf200_0000,
        };
        let stands = cx.device(speaks)?.call(words, STEP)?;
        let came = WatchChannel {
            micros: 0xf080_0000 | 6 << 17,
        };
        let came = cx.device(AP)?.call(came, STEP)?;
        keep(
            cx,
            speaks,
            &format!("field/{txop}{}-stands", u8::from(software)),
            &stands,
        );
        keep(
            cx,
            AP,
            &format!("field/{txop}{}-came", u8::from(software)),
            &came,
        );
        cx.measure(
            format!("field/{txop}{}-went", u8::from(software)),
            serde_json::json!(format!("{went:?}")),
        );
    }
    ear::heard(listening).map(|_| ())
}

fn navs_whole(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    // The Trigger behind the reservations: whether it is answered says how the stranger's stands.
    answers(cx, "navs-answers.pcap", &WHOLE, AP)?;
    // The frames of the board that is asked, one always waiting: how long behind a reservation the next goes says how long
    // either stands.
    let listening = ear::the_laptop_listens(cx, "navs-own.pcap", CHANNEL)?;
    for (name, airs, ended_by, _) in WHOLE {
        let own = Cycle {
            reserves: None,
            ended_by: None,
            end_after_millis: 0,
            airs: [None; 2],
            rest_millis: 0,
            holds: [None; 2],
            trigger: Some(true),
            after_millis: 0,
            times: 250,
        };
        let reserved = Cycle {
            airs,
            ended_by,
            rest_millis: 8,
            holds: [None; 2],
            trigger: None,
            times: 40,
            ..own
        };
        // A name for each row of the capture: a CF-End of the board that is told by nothing else.
        let going = cx.device(AP)?.post(cycles(reserved))?;
        let mut went = Vec::new();
        for _ in 0..3 {
            went.push(format!("{:?}", cx.device(asks)?.call(cycles(own), STEP)?));
        }
        let reserved = cx.device(AP)?.wait(going, STEP)?;
        keep(
            cx,
            asks,
            &format!("own/{name}"),
            &serde_json::json!({ "went": went, "reserved": format!("{reserved:?}") }),
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    ear::heard(listening).map(|_| ())?;
    let _idle = cx.device(speaks)?;
    Ok(())
}

/// MEASURE: the board that is asked is 40 MHz wide, and the speaker reserves in its second channel alone; then, from new
/// boots, in both boards' own.
fn navs_second(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    for (what, spoken) in [("second", SECOND), ("primary", CHANNEL.primary())] {
        meet_with(cx, Width::Mhz40, spoken)?;
        let listening = ear::the_laptop_listens(cx, &format!("navs-{what}.pcap"), CHANNEL)?;
        let idle = Cycle {
            reserves: None,
            ended_by: None,
            end_after_millis: 0,
            airs: [None; 2],
            rest_millis: 0,
            holds: [None; 2],
            trigger: None,
            after_millis: 0,
            times: 100,
        };
        for (how, reserves) in [
            ("none", None),
            // 8 448 us, one behind the other.
            (
                "air",
                Some(Cycle {
                    airs: [air(FOREIGN, 125, true), NOBODY],
                    rest_millis: 4,
                    ..idle
                }),
            ),
            (
                "rts",
                Some(Cycle {
                    reserves: Some((Stranger, Nobody, false)),
                    after_millis: 2,
                    ..idle
                }),
            ),
        ] {
            let going = match reserves {
                Some(cycle) => Some(cx.device(speaks)?.post(cycles(cycle))?),
                None => None,
            };
            std::thread::sleep(Duration::from_millis(50));
            let before = count(cx, None)?;
            let asked = Cycle {
                trigger: Some(true),
                after_millis: 2,
                times: 50,
                ..idle
            };
            let went = cx.device(AP)?.call(cycles(asked), STEP)?;
            let after = count(cx, None)?;
            let reserved = match going {
                Some(going) => Some(cx.device(speaks)?.wait(going, STEP)?),
                None => None,
            };
            let [taken, answers, nulls, withheld] =
                std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
            keep(
                cx,
                asks,
                &format!("second/{what}-{how}"),
                &serde_json::json!({
                    "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                    "went": format!("{went:?}"), "reserved": format!("{reserved:?}"),
                }),
            );
        }
        ear::heard(listening).map(|_| ())?;
    }
    Ok(())
}

fn answers(cx: &mut Cx<'_>, file: &str, rows: &[Whole], sends: &str) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    let listening = ear::the_laptop_listens(cx, file, CHANNEL)?;
    for &(name, airs, ended_by, sense) in rows {
        let before = count(cx, None)?;
        let cycle = Cycle {
            reserves: None,
            ended_by,
            end_after_millis: 0,
            airs,
            rest_millis: 8,
            holds: [None; 2],
            trigger: Some(sense),
            after_millis: 0,
            times: 50,
        };
        let went = cx.device(sends)?.call(cycles(cycle), STEP)?;
        let after = count(cx, None)?;
        let [taken, answers, nulls, withheld] =
            std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
        keep(
            cx,
            asks,
            &format!("whole/{name}"),
            &serde_json::json!({
                "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                "went": format!("{went:?}"),
            }),
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    ear::heard(listening).map(|_| ())
}

/// Every board afresh, on its channel, linked. One that moves behind its link is silent until it hears its access point.
fn meet(cx: &mut Cx<'_>, width: Width) -> Result<(), Failure> {
    meet_with(cx, width, CHANNEL.primary())
}

/// The same, the speaker on `spoken`, 20 MHz wide where that is not the boards' own.
fn meet_with(cx: &mut Cx<'_>, width: Width, spoken: u8) -> Result<(), Failure> {
    met(cx, width, spoken, false).map(|_| ())
}

/// The same; `each_other`, the third board is linked with the speaker, and not with the network's access point.
fn met(cx: &mut Cx<'_>, width: Width, spoken: u8, each_other: bool) -> Result<[u8; 6], Failure> {
    let [asks, speaks] = STATIONS;
    boot(cx)?;
    let third = start(cx, AP)?.station;
    let asked = start(cx, asks)?.station;
    let speaker = start(cx, speaks)?.station;
    let of_the_third = if each_other { speaker } else { Cycle::AP };
    if width == Width::Mhz40 {
        for role in [AP, asks, speaks] {
            let elsewhere = role == speaks && spoken != CHANNEL.primary();
            let wide = Move {
                to: if elsewhere { spoken } else { CHANNEL.primary() },
                width: if elsewhere { Width::Mhz20 } else { width },
                stay: Stay::Home,
            };
            let moved = cx.device(role)?.call(wide, STEP)?;
            check(
                matches!(moved, Moved::Moved { .. }),
                format!("{role}: {moved:?}"),
            )?;
        }
    }
    // Nobody is the network's access point; the third board is a station of it, and the speaker knows its address.
    for (role, peer) in [(AP, of_the_third), (asks, Cycle::AP), (speaks, third)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let first = count(cx, Some(Cycle::AID))?;
    keep(cx, asks, "installed", &first);
    Ok(asked)
}

const fn cycles(cycle: Cycle) -> Probe {
    Probe {
        frames: 0,
        measure: Some(Measure::Cycle(cycle)),
    }
}

/// `sends` sends the Triggers. Those of the station that is asked are its own frames, and wait for either of its NAVs.
fn rows(cx: &mut Cx<'_>, file: &str, rows: &[Row], sends: &str) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let listening = ear::the_laptop_listens(cx, file, CHANNEL)?;
    for &(name, reserves, ended_by, sense) in rows {
        let reserved = match reserves {
            Some(_) => {
                let cycle = Cycle {
                    reserves,
                    ended_by: None,
                    end_after_millis: 0,
                    airs: [None; 2],
                    rest_millis: 0,
                    holds: [None; 2],
                    trigger: None,
                    after_millis: 0,
                    times: TIMES,
                };
                Some(cx.device(speaks)?.post(cycles(cycle))?)
            }
            None => None,
        };
        std::thread::sleep(Duration::from_millis(100));
        let before = count(cx, None)?;
        let cycle = Cycle {
            reserves: None,
            ended_by,
            end_after_millis: 0,
            airs: [None; 2],
            rest_millis: 0,
            holds: [None; 2],
            trigger: Some(sense),
            after_millis: 2,
            times: TIMES,
        };
        let went = cx.device(sends)?.call(cycles(cycle), STEP)?;
        let after = count(cx, None)?;
        let reserved = match reserved {
            Some(posted) => Some(cx.device(speaks)?.wait(posted, STEP)?),
            None => None,
        };
        let [taken, answers, nulls, withheld] =
            std::array::from_fn(|at| after[at].wrapping_sub(before[at]));
        keep(
            cx,
            asks,
            name,
            &serde_json::json!({
                "taken": taken, "answers": answers, "nulls": nulls, "withheld": withheld,
                "went": format!("{went:?}"), "reserved": format!("{reserved:?}"),
            }),
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    ear::heard(listening).map(|_| ())
}

fn count(cx: &mut Cx<'_>, install: Option<u16>) -> Result<[u16; 4], Failure> {
    let [asks, _] = STATIONS;
    let asked = Probe {
        frames: 0,
        measure: Some(Measure::Count(install)),
    };
    match cx.device(asks)?.call(asked, STEP)? {
        Probed::Counts(counts) => Ok(counts),
        other => Err(Failure::Fail(format!("{other:?}"))),
    }
}

/// MEASURE (tasks/772, 19): the words of a row, and what they are for.
type Words = (&'static str, &'static [u32], Option<u16>);
/// Sixteen octets a step.
const fn software(queue: u32, octets: u32) -> u32 {
    0xf600_0000 | queue << 17 | octets >> 4
}
const fn hardware(queue: u32, octets: u32) -> u32 {
    0xf610_0000 | queue << 17 | octets >> 4
}
const fn valid(queues: u32, tids: u32) -> u32 {
    0xf620_0000 | tids << 8 | queues
}
const fn options(low: u32, enabled: u32) -> u32 {
    0xf630_0000 | enabled << 10 | low
}
const fn empty(bits: u32) -> u32 {
    0xf640_0000 | bits
}
const fn update(enabled: u32) -> u32 {
    0xf650_0000 | 8 << 1 | enabled
}
/// NFRP_BUFFER_THRESHOLD, which the reset leaves at 8.
const fn threshold(to: u32) -> u32 {
    0xf650_0000 | to << 1 | 1
}
const READ: WatchChannel = WatchChannel {
    micros: 0xf6f0_0000,
};
/// As `hal_he_bsr_init` leaves them: the comparison's method 1, QOS_DATA_UPDATE_BSR and both IGNORE_VALID.
const AS_RUN: u32 = 0x1c1;
/// Each row from the same state.
const PLAIN: [u32; 25] = [
    software(0, 0),
    software(1, 0),
    software(2, 0),
    software(3, 0),
    software(4, 0),
    software(5, 0),
    software(6, 0),
    software(7, 0),
    hardware(0, 0),
    hardware(1, 0),
    hardware(2, 0),
    hardware(3, 0),
    hardware(4, 0),
    hardware(5, 0),
    hardware(6, 0),
    hardware(7, 0),
    valid(0, 0),
    options(AS_RUN, 1),
    empty(0),
    update(1),
    idle(0),
    idle(1),
    idle(2),
    idle(3),
    place(0, None),
];
const S1: u32 = software(1, 3_200);
const S3: u32 = software(3, 12_800);
const STATUS: [Words; 4] = [
    ("not-armed", &[], None),
    ("word", &[place(2, None)], None),
    ("armed-word", &[place(2, None)], Some(100)),
    ("armed-word-of-software", &[place(6, None)], Some(100)),
];

/// MEASURE (tasks/772, 19): what the asked board's MAC writes of its queues: into the QoS Control and the HE Control of its
/// own frames, which the laptop reads; and what its words are behind Triggers that ask for it.
fn status(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let own = met(cx, Width::Mhz20, CHANNEL.primary(), false)?;
    let found = cx.device(asks)?.call(READ, STEP)?;
    keep(cx, asks, "status/found", &found);
    let listening = ear::the_laptop_listens(cx, "status.pcap", CHANNEL)?;
    for (row, (name, words, armed)) in (0_u8..).zip(STATUS) {
        for (shape, tid, data, control) in [
            ("null-with", 0_u8, false, true),
            ("null-without", 0, false, false),
            ("data-with", 0, true, true),
            ("null-tid-5", 5, false, true),
        ] {
            for micros in PLAIN.iter().chain(words) {
                let _set = cx
                    .device(asks)?
                    .call(WatchChannel { micros: *micros }, STEP)?;
            }
            let frame = Raw::Status {
                from: own,
                to: Cycle::AP,
                tid,
                high: 0xa5,
                control,
                data,
                row,
                armed,
                downlink: false,
                color: COLOR,
                word: None,
            };
            let went = cx.device(asks)?.call(
                Probe {
                    frames: 0,
                    measure: Some(Measure::Frames(frame, 3)),
                },
                STEP,
            )?;
            let behind = cx.device(asks)?.call(READ, STEP)?;
            keep(
                cx,
                asks,
                &format!("status/{name}/{shape}"),
                &serde_json::json!({ "went": format!("{went:?}"), "behind": behind }),
            );
        }
    }
    for (name, words, _) in [STATUS[0], STATUS[1]] {
        for (kind, of) in [(4_u8, "bsrp"), (0, "basic")] {
            for micros in PLAIN.iter().chain(words) {
                let _set = cx
                    .device(asks)?
                    .call(WatchChannel { micros: *micros }, STEP)?;
            }
            let ahead = cx.device(asks)?.call(READ, STEP)?;
            let frame = Raw::Trigger {
                ap: Cycle::AP,
                to: [0xff; 6],
                aid: Cycle::AID,
                sense: false,
                kind,
                units: None,
                target: 60,
                after_millis: 2,
            };
            let went = cx.device(speaks)?.call(
                Probe {
                    frames: 0,
                    measure: Some(Measure::Frames(frame, 10)),
                },
                STEP,
            )?;
            let behind = cx.device(asks)?.call(READ, STEP)?;
            keep(
                cx,
                asks,
                &format!("status/{of}/{name}"),
                &serde_json::json!({ "went": format!("{went:?}"), "ahead": ahead, "behind": behind }),
            );
        }
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 23): the vendor's station is a guest on `b`, in the stand's router's network.
pub(crate) const BESIDE_THE_VENDORS: Group = Group::built(
    &[(AP, &["he"]), ("b", &["he"]), ("c", &["he"])],
    &[Case {
        name: "the-vendors-nav",
        within: Duration::from_secs(300),
        run: the_vendors_nav,
    }],
)
.leasing(&oer_hil_scenarios_station::network::NEEDS);

/// The color of the network whose beacon has the HE Operation element in `heard` (IEEE Std 802.11-2024, 9.4.2.249).
fn color_of(heard: &[u8], bssid: [u8; 6]) -> Option<u8> {
    let at = heard
        .windows(6)
        .enumerate()
        .filter(|(_, six)| **six == bssid);
    at.filter_map(|(at, _)| heard.get(at..at.checked_add(400)?))
        .find_map(|beacon| {
            beacon.windows(7).find_map(|element| match *element {
                [0xff, 7..=17, 36, _, _, _, color] if color >> 7 == 0 => Some(color & 0x3f),
                _ => None,
            })
        })
}

/// MEASURE (tasks/772, 23): the vendor's station has a frame waiting always; when its next goes behind a PPDU that breaks and
/// says by its signal field for how long the medium is taken, by the laptop's clock. The RTS that is answered is the
/// control: a reservation that every station keeps.
fn the_vendors_nav(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_scenarios_station::{he, network::Network, turns};
    use oer_lab_records::router::{HeBasicSet, RouterSecurity};
    let [asks, speaks] = STATIONS;
    boot(cx)?;
    let third = start(cx, AP)?.station;
    let _speaker = start(cx, speaks)?;
    for (role, peer) in [(AP, Cycle::AP), (speaks, third)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let network = Network::of(cx, RouterSecurity::Wpa3, he::demanding(HeBasicSet::To7))?;
    let mut guest = cx.guest(asks, turns::PROTOCOL)?;
    let joined = turns::comes(&mut guest, "vendors-", &network, "he20")?;
    let own = joined.own.octets();
    guest.case().measure("vendors/own", serde_json::json!(own));
    let none = Cycle {
        reserves: None,
        ended_by: None,
        end_after_millis: 0,
        airs: [None; 2],
        rest_millis: 12,
        holds: [None; 2],
        trigger: None,
        after_millis: 0,
        times: 100,
    };
    guest.ask("SPEAK 4000", STEP)?;
    let row = |cx: &mut Cx<'_>, name: &str, cycle: Cycle| -> Result<Vec<u8>, Failure> {
        let listening = ear::the_laptop_listens(cx, &format!("vendors-{name}.pcap"), CHANNEL)?;
        let went = cx.device(speaks)?.call(cycles(cycle), STEP)?;
        std::thread::sleep(Duration::from_millis(300));
        let (heard, _) = ear::heard(listening)?;
        cx.measure(
            format!("vendors/{name}"),
            serde_json::json!(format!("{went:?}")),
        );
        Ok(heard)
    };
    let first = row(
        guest.case(),
        "foreign-untold",
        Cycle {
            airs: [air(FOREIGN, 127, true), None],
            ..none
        },
    )?;
    // The access point of the station's own frames: their first address.
    let bssid = first
        .windows(12)
        .find(|part| part.get(6..) == Some(own.as_slice()))
        .and_then(|part| <[u8; 6]>::try_from(part.get(..6)?).ok());
    let color = bssid.and_then(|bssid| color_of(&first, bssid));
    guest
        .case()
        .measure("vendors/color", serde_json::json!(color));
    for (name, cycle) in [
        (
            "rts-8288",
            Cycle {
                reserves: Some((Stranger, Third, false)),
                rest_millis: 0,
                after_millis: 12,
                ..none
            },
        ),
        (
            "foreign-4096",
            Cycle {
                airs: [air(FOREIGN, LONG, true), None],
                ..none
            },
        ),
        (
            "own-4096",
            Cycle {
                airs: [air(color.unwrap_or(0), LONG, true), None],
                ..none
            },
        ),
        (
            "colorless-4096",
            Cycle {
                airs: [air(0, LONG, true), None],
                ..none
            },
        ),
        (
            "foreign-4096-again",
            Cycle {
                airs: [air(FOREIGN, LONG, true), None],
                ..none
            },
        ),
    ] {
        // The one before is over, and the link stands.
        std::thread::sleep(Duration::from_secs(2));
        let level = guest.ask("LEVEL", STEP)?;
        guest.case().measure(
            format!("vendors/{name}/level"),
            serde_json::json!(format!("{level:?}")),
        );
        guest.ask("SPEAK 4000", STEP)?;
        let _heard = row(guest.case(), name, cycle)?;
    }
    let level = guest.ask("LEVEL", STEP)?;
    guest
        .case()
        .measure("vendors/level", serde_json::json!(format!("{level:?}")));
    guest.ends()
}

/// Each frame with the place for an HE Control, 1; a value in HE_CONTROL, 2; that value the software's, 4; and the queue
/// prepared for a Trigger with so many octets waiting.
const fn place(bits: u32, armed: Option<u32>) -> u32 {
    let armed = match armed {
        Some(octets) => 1 << 13 | octets >> 4,
        None => 0,
    };
    0xf660_0000 | bits << 14 | armed
}
/// A queue's control word as `mac_tx_set_tb` writes it, without a table of lengths: TRIGGER_BASED_ENABLE, the queue's
/// timer and the TID.
const fn control(queue: u32, tid: u32) -> u32 {
    0xf670_0000 | queue << 17 | tid << 13 | queue << 4 | 1 << 3
}
const fn idle(queue: u32) -> u32 {
    0xf670_0000 | queue << 17
}
const S0: u32 = software(0, 800);
const AGGREGATES: [(&str, &[u32]); 14] = [
    ("armed", &[place(1, Some(1_600))]),
    ("armed-word", &[place(3, Some(1_600))]),
    ("armed-word-of-software", &[place(7, Some(1_600))]),
    ("another", &[S1, valid(2, 0), control(1, 5), place(1, None)]),
    (
        "two",
        &[S1, valid(2, 0), control(1, 5), place(1, Some(1_600))],
    ),
    ("two-not-valid", &[S1, control(1, 5), place(1, Some(1_600))]),
    (
        "two-tids",
        &[S1, valid(2, 0xff), control(1, 5), place(1, Some(1_600))],
    ),
    (
        "two-minds-valid",
        &[
            S1,
            valid(2, 0),
            options(0x041, 1),
            control(1, 5),
            place(1, Some(1_600)),
        ],
    ),
    (
        "two-of-a-tid",
        &[S1, valid(2, 0), control(1, 0), place(1, Some(1_600))],
    ),
    (
        "four",
        &[
            S0,
            S1,
            S3,
            valid(11, 0),
            control(0, 7),
            control(1, 5),
            control(3, 1),
            place(1, Some(1_600)),
        ],
    ),
    (
        "four-method-0",
        &[
            S0,
            S1,
            S3,
            valid(11, 0),
            options(0x1c0, 1),
            control(0, 7),
            control(1, 5),
            control(3, 1),
            place(1, Some(1_600)),
        ],
    ),
    (
        "four-method-2",
        &[
            S0,
            S1,
            S3,
            valid(11, 0),
            options(0x1c2, 1),
            control(0, 7),
            control(1, 5),
            control(3, 1),
            place(1, Some(1_600)),
        ],
    ),
    (
        "four-method-3",
        &[
            S0,
            S1,
            S3,
            valid(11, 0),
            options(0x1c3, 1),
            control(0, 7),
            control(1, 5),
            control(3, 1),
            place(1, Some(1_600)),
        ],
    ),
    ("armed-4000", &[place(1, Some(4_000))]),
];

/// MEASURE (tasks/772, 19): the same in the aggregates of the engine, each frame of which has the place, first without an HE
/// association and then with one. What came whole is not asked: the board that receives knows no HE Control.
pub(crate) fn status_of_aggregates(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    let _addresses = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let agreed = cx.device(asks)?.call(
        oer_hil_services_wifi_port::Agree {
            at: 0,
            category: crate::Category::BestEffort,
        },
        STEP,
    )?;
    keep(cx, asks, "status-of/agreed", &format!("{agreed:?}"));
    crate::he::goes_at(cx, asks, 4, oer_hil_services_wifi_port::HeGuard::Ltf2xNs800)?;
    let mut first = 0_u16;
    for associated in [true] {
        if associated {
            let counts = count(cx, Some(Cycle::AID))?;
            keep(cx, asks, "status-of/installed", &counts);
        }
        for (name, words) in AGGREGATES {
            for micros in PLAIN.iter().chain(words) {
                let _set = cx
                    .device(asks)?
                    .call(WatchChannel { micros: *micros }, STEP)?;
            }
            let file = format!("status-of-{}-{name}.pcap", u8::from(associated));
            let listening = ear::the_laptop_listens(cx, &file, CHANNEL)?;
            let send = oer_hil_services_wifi_port::Send {
                to: 0,
                first,
                frames: 40,
                long: crate::Long::Short,
                pace: crate::Pace::AtOnce,
                category: crate::Category::BestEffort,
            };
            first = first.saturating_add(40);
            let sent = cx.device(asks)?.call(send, STEP)?;
            let behind = cx.device(asks)?.call(READ, STEP)?;
            ear::heard(listening).map(|_| ())?;
            keep(
                cx,
                asks,
                &format!("status-of/{}/{name}", u8::from(associated)),
                &serde_json::json!({ "went": format!("{sent:?}"), "behind": behind }),
            );
        }
    }
    let _set = cx.device(asks)?.call(
        WatchChannel {
            micros: place(0, None),
        },
        STEP,
    )?;
    Ok(())
}

/// MEASURE (tasks/772, 21): Triggers for the NDP feedback report (NFRP) to eighteen identifiers from the one named on, the
/// asked board's among them or not, and with a queue below and over the threshold of 256 octets; its MAC counts.
fn feedback(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let listening = ear::the_laptop_listens(cx, "feedback.pcap", CHANNEL)?;
    const OWN: u16 = Cycle::AID;
    for (name, aid, kind, words) in [
        ("basic", OWN, 0_u8, &[][..]),
        ("first", OWN, 7, &[]),
        (
            "million",
            OWN,
            7,
            &[software(2, 1_040_000), control(2, 0), valid(4, 0xff)],
        ),
        (
            "threshold-0-nothing",
            OWN,
            7,
            &[threshold(0), control(2, 0), valid(4, 0xff)],
        ),
        (
            "threshold-0-64k",
            OWN,
            7,
            &[
                threshold(0),
                software(2, 65_600),
                control(2, 0),
                valid(4, 0xff),
            ],
        ),
        (
            "threshold-0-million",
            OWN,
            7,
            &[
                threshold(0),
                software(2, 1_040_000),
                control(2, 0),
                valid(4, 0xff),
            ],
        ),
        (
            "threshold-0-four",
            OWN,
            7,
            &[
                threshold(0),
                S0,
                S1,
                software(2, 65_600),
                S3,
                control(0, 7),
                control(1, 5),
                control(2, 0),
                control(3, 1),
                valid(15, 0xff),
            ],
        ),
        (
            "threshold-255-64k",
            OWN,
            7,
            &[
                threshold(255),
                software(2, 65_600),
                control(2, 0),
                valid(4, 0xff),
            ],
        ),
        ("first-again", OWN, 7, &[]),
    ] {
        for micros in PLAIN.iter().chain(words) {
            let _set = cx
                .device(asks)?
                .call(WatchChannel { micros: *micros }, STEP)?;
        }
        let ahead = cx.device(asks)?.call(READ, STEP)?;
        let frame = Raw::Trigger {
            ap: Cycle::AP,
            to: [0xff; 6],
            aid,
            sense: false,
            kind,
            units: None,
            target: 60,
            after_millis: 2,
        };
        let went = cx.device(speaks)?.call(
            Probe {
                frames: 0,
                measure: Some(Measure::Frames(frame, 100)),
            },
            STEP,
        )?;
        let behind = cx.device(asks)?.call(READ, STEP)?;
        keep(
            cx,
            asks,
            &format!("feedback/{name}"),
            &serde_json::json!({ "went": format!("{went:?}"), "ahead": ahead, "behind": behind }),
        );
    }
    ear::heard(listening).map(|_| ())
}

const fn windows(low: u32, high: u32) -> u32 {
    0xf680_0000 | low << 7 | high
}
const fn for_all(identifier: u32) -> u32 {
    0xf690_0000 | identifier
}
/// COLOR_BITMAP_CLEAR, TIMEOUT_SECONDS and COLLISION_THRESHOLD.
const fn collisions(clear: u32, seconds: u32, frames: u32) -> u32 {
    0xf6a0_0000 | clear | seconds << 3 | frames << 9
}
const LOOK: WatchChannel = WatchChannel {
    micros: 0xf700_0000,
};
const STRANGERS: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x71];
const A_MEMBER: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x72];
const NOBODYS: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x73];

fn sets(cx: &mut Cx<'_>, words: impl IntoIterator<Item = u32>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    for micros in words {
        let _set = cx.device(asks)?.call(WatchChannel { micros }, STEP)?;
    }
    Ok(())
}
/// The counts and the words of the colors, and of the last triggering frame.
fn looks(cx: &mut Cx<'_>) -> Result<serde_json::Value, Failure> {
    let [asks, _] = STATIONS;
    let counts = cx.device(asks)?.call(READ, STEP)?;
    let words = cx.device(asks)?.call(LOOK, STEP)?;
    Ok(serde_json::json!([counts, words]))
}
fn speaks_so(cx: &mut Cx<'_>, frame: Raw, times: u8) -> Result<String, Failure> {
    let [_, speaks] = STATIONS;
    let probe = Probe {
        frames: 0,
        measure: Some(Measure::Frames(frame, times)),
    };
    Ok(format!("{:?}", cx.device(speaks)?.call(probe, STEP)?))
}

/// MEASURE (tasks/772, 13): frames of the access point in HE with a TRS Control (IEEE Std 802.11-2024, 9.2.4.7.1): twenty
/// symbols, the 242 tones, HE-MCS 0. An Ack that the laptop hears is no answer in HE TB.
fn scheduled(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    let own = met(cx, Width::Mhz20, CHANNEL.primary(), false)?;
    const TRS: u32 = 3 | (19 | 122 << 5 | 20 << 13 | 20 << 18) << 6;
    const TEN_AT_3: u32 = 3 | (9 | 122 << 5 | 20 << 13 | 20 << 18 | 3 << 23) << 6;
    const HALF: u32 = 3 | (19 | 106 << 5 | 20 << 13 | 20 << 18) << 6;
    let ours = (Cycle::AP, own, COLOR);
    let listening = ear::the_laptop_listens(cx, "scheduled.pcap", CHANNEL)?;
    let set = the_laptop_reads_the_answers();
    keep(cx, asks, "laptop", &set);
    for (row, (name, tid, data, word, downlink, (from, to, color))) in (0_u8..).zip([
        ("plain-data", 0_u8, true, None, true, ours),
        ("plain-null", 0, false, None, true, ours),
        ("plain-uplink", 0, true, None, false, ours),
        ("data", 0, true, Some(TRS), true, ours),
        ("data-no-ack", 0x20, true, Some(TRS), true, ours),
        ("null-hetp", 0x40, false, Some(TRS), true, ours),
        ("tid-5", 5, true, Some(TRS), true, ours),
        (
            "to-nobody",
            0,
            true,
            Some(TRS),
            true,
            (Cycle::AP, NOBODYS, COLOR),
        ),
        (
            "from-a-stranger",
            0,
            true,
            Some(TRS),
            true,
            (STRANGERS, own, COLOR),
        ),
        (
            "another-color",
            0,
            true,
            Some(TRS),
            true,
            (Cycle::AP, own, 42),
        ),
        ("ten-symbols-at-3", 0, true, Some(TEN_AT_3), true, ours),
        ("half-the-tones", 0, true, Some(HALF), true, ours),
    ]) {
        sets(cx, PLAIN)?;
        let ahead = looks(cx)?;
        let frame = Raw::Status {
            from,
            to,
            tid,
            high: 0,
            control: word.is_some(),
            data,
            row,
            armed: None,
            downlink,
            color,
            word: Some(word.unwrap_or(0)),
        };
        let went = speaks_so(cx, frame, 100)?;
        let behind = looks(cx)?;
        let told = serde_json::json!({ "went": went, "ahead": ahead, "behind": behind });
        keep(cx, asks, &format!("scheduled/{name}"), &told);
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 20): Triggers with units for whoever comes: identifier 0 for the associated, 2045 for the others. The
/// asked board's MAC counts what it answers; nobody acknowledges.
fn random_units(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let found = looks(cx)?;
    keep(cx, asks, "random/found", &found);
    let listening = ear::the_laptop_listens(cx, "random-units.pcap", CHANNEL)?;
    const WAITS: [u32; 2] = [software(2, 5_000), valid(4, 1)];
    const PREPARED: [u32; 3] = [software(2, 5_000), control(2, 0), valid(4, 1)];
    const ONE: Option<(u8, u8)> = Some((61, 1));
    const NINE: Option<(u8, u8)> = Some((0, 9));
    for (name, aid, kind, units, words, more) in [
        ("own-unit", Cycle::AID, 4_u8, None, &[][..], &[][..]),
        ("empty", 0, 4, ONE, &[], &[]),
        ("waits", 0, 4, ONE, &WAITS, &[]),
        ("prepared", 0, 4, ONE, &PREPARED, &[]),
        ("empty-windows-0", 0, 4, ONE, &[], &[windows(0, 0)]),
        ("prepared-windows-0", 0, 4, ONE, &PREPARED, &[windows(0, 0)]),
        (
            "prepared-windows-127",
            0,
            4,
            ONE,
            &PREPARED,
            &[windows(127, 127)],
        ),
        ("prepared-nine", 0, 4, NINE, &PREPARED, &[]),
        (
            "prepared-nine-windows-0",
            0,
            4,
            NINE,
            &PREPARED,
            &[windows(0, 0)],
        ),
        ("basic-waits", 0, 0, ONE, &WAITS, &[windows(0, 0)]),
        ("2045-prepared", 2_045, 4, ONE, &PREPARED, &[windows(0, 0)]),
        (
            "2045-named",
            2_045,
            4,
            ONE,
            &PREPARED,
            &[windows(0, 0), for_all(2_045)],
        ),
        (
            "0-with-2045-named",
            0,
            4,
            ONE,
            &PREPARED,
            &[windows(0, 0), for_all(2_045)],
        ),
        ("own-unit-again", Cycle::AID, 4, None, &[], &[]),
        ("basic-prepared", 0, 0, ONE, &PREPARED, &[windows(0, 0)]),
    ] {
        sets(cx, PLAIN)?;
        sets(cx, [windows(7, 31), for_all(0)])?;
        sets(cx, words.iter().chain(more).copied())?;
        let ahead = looks(cx)?;
        let frame = Raw::Trigger {
            ap: Cycle::AP,
            to: [0xff; 6],
            aid,
            sense: false,
            kind,
            units,
            target: 60,
            after_millis: 2,
        };
        let went = speaks_so(cx, frame, 200)?;
        let behind = looks(cx)?;
        let told = serde_json::json!({ "went": went, "ahead": ahead, "behind": behind });
        keep(cx, asks, &format!("random/{name}"), &told);
    }
    ear::heard(listening).map(|_| ())
}

/// MEASURE (tasks/772, 15): HE frames of another network with the color of the asked board's own, and of other colors.
fn colors(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    meet(cx, Width::Mhz20)?;
    let found = looks(cx)?;
    keep(cx, asks, "colors/found", &found);
    let listening = ear::the_laptop_listens(cx, "colors.pcap", CHANNEL)?;
    for (name, set, times, color, downlink, network) in [
        ("theirs-4-of-5", Some((2, 5)), 4_u8, COLOR, false, STRANGERS),
        ("theirs-5-of-5", Some((2, 5)), 5, COLOR, false, STRANGERS),
        ("theirs-6-of-5", Some((2, 5)), 6, COLOR, false, STRANGERS),
        ("theirs-1-of-1", Some((2, 1)), 1, COLOR, false, STRANGERS),
        ("theirs-2-of-1", Some((2, 1)), 2, COLOR, false, STRANGERS),
        ("ours-40-of-1", Some((2, 1)), 40, COLOR, false, Cycle::AP),
        ("another-40-of-1", Some((2, 1)), 40, 42_u8, false, STRANGERS),
        ("theirs-downlink", Some((2, 1)), 40, COLOR, true, STRANGERS),
        ("ours-downlink", Some((2, 1)), 40, COLOR, true, Cycle::AP),
        (
            "theirs-in-one-second",
            Some((1, 5)),
            40,
            COLOR,
            false,
            STRANGERS,
        ),
    ] {
        if let Some((seconds, frames)) = set {
            sets(
                cx,
                [
                    collisions(1, seconds, frames),
                    collisions(0, seconds, frames),
                ],
            )?;
        }
        let ahead = looks(cx)?;
        let (from, to) = if downlink {
            (network, NOBODYS)
        } else {
            (A_MEMBER, network)
        };
        let frame = Raw::Status {
            from,
            to,
            tid: 0,
            high: 0,
            control: false,
            data: true,
            row: 0,
            armed: None,
            downlink,
            color,
            word: Some(0),
        };
        let went = speaks_so(cx, frame, times)?;
        let behind = looks(cx)?;
        let mut later = Vec::new();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(500));
            later.push(looks(cx)?);
        }
        let told =
            serde_json::json!({ "went": went, "ahead": ahead, "behind": behind, "later": later });
        keep(cx, asks, &format!("colors/{name}"), &told);
    }
    // What a clear leaves.
    sets(cx, [collisions(1, 60, 5), collisions(0, 60, 5)])?;
    let cleared = looks(cx)?;
    keep(cx, asks, "colors/cleared", &cleared);
    ear::heard(listening).map(|_| ())
}

/// The laptop's radio is told whose answers to a Trigger it is to read: the station's identifier and its network. The file is
/// the driver's own (iwlmvm, `he_sniffer_params`), which the owner opened; the radio has to listen already. It is anew with
/// the interface, and is opened to us a moment later.
fn the_laptop_reads_the_answers() -> String {
    the_laptop_reads_the_answers_to(Cycle::AP)
}

fn the_laptop_reads_the_answers_to(network: [u8; 6]) -> String {
    the_laptop_reads_the_answers_of(Cycle::AID, network)
}

fn the_laptop_reads_the_answers_of(aid: u16, [a, b, c, d, e, f]: [u8; 6]) -> String {
    let whose = format!("0x{aid:x} {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}\n");
    let file = "/sys/kernel/debug/iwlwifi/0000:00:14.3/iwlmvm/he_sniffer_params";
    let mut last = String::new();
    for _ in 0..40 {
        match std::fs::write(file, &whose) {
            Ok(()) => return format!("{:?}", std::fs::read_to_string(file)),
            Err(error) => last = error.to_string(),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    last
}

/// MEASURE (tasks/772, 17, 19, 21): what the answers to Triggers hold, by the laptop.
fn answers_read(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    meet(cx, Width::Mhz20)?;
    const S2: u32 = software(2, 6_400);
    const NONE: &[u32] = &[];
    const EIGHT: &[u32] = &[
        software(0, 160),
        software(1, 320),
        software(2, 480),
        software(3, 640),
        software(4, 800),
        software(5, 960),
        software(6, 1_024),
        software(7, 1_280),
        valid(255, 0),
    ];
    const EIGHT_TIDS: &[u32] = &[
        software(0, 160),
        software(1, 320),
        software(2, 480),
        software(3, 640),
        software(4, 800),
        software(5, 960),
        software(6, 1_024),
        software(7, 1_280),
        valid(255, 0xff),
    ];
    for (name, kind, target, words) in [
        ("eight", 4_u8, 60_u8, EIGHT),
        ("eight-tids", 4, 60, EIGHT_TIDS),
        ("q0", 4, 60, &[S0, valid(1, 0)]),
        ("q0-not-valid", 4, 60, &[S0]),
        ("q0-tid-0", 4, 60, &[S0, valid(1, 1)]),
        (
            "q0-prepared-tid-0",
            4,
            60,
            &[S0, control(0, 0), valid(1, 1)],
        ),
        ("q2", 4, 60, &[S2, valid(4, 0)]),
        ("q2-tid-0", 4, 60, &[S2, valid(4, 1)]),
        ("q2-prepared", 4, 60, &[S2, control(2, 0), valid(4, 0)]),
        ("q3-tid-5", 4, 60, &[S3, valid(8, 0x20)]),
        ("q2-software-tid-5", 4, 60, &[S2, valid(4, 0), empty(0x15)]),
        (
            "tids-sequence-21",
            4,
            60,
            &[S0, S1, S2, S3, valid(15, 0xff), empty(0x20)],
        ),
        (
            "tids-sequence-22",
            4,
            60,
            &[S0, S1, S2, S3, valid(15, 0xff), empty(0x40)],
        ),
        (
            "tids-minds-valid",
            4,
            60,
            &[S0, S1, S2, S3, valid(15, 0xff), options(0x041, 1)],
        ),
        (
            "tids-single",
            4,
            60,
            &[S0, S1, S2, S3, valid(15, 0xff), options(0x1d1, 1)],
        ),
        ("at-80", 4, 30, NONE),
        ("at-50", 4, 60, NONE),
        ("at-45", 4, 65, NONE),
        ("at-40", 4, 70, NONE),
        ("at-35", 4, 75, NONE),
        ("at-30", 4, 80, NONE),
        ("at-20", 4, 90, NONE),
        ("at-the-most", 4, 127, NONE),
    ] {
        sets(cx, PLAIN.iter().chain(words).copied())?;
        let listening = ear::the_laptop_listens(cx, &format!("answers-{name}.pcap"), CHANNEL)?;
        let set = the_laptop_reads_the_answers();
        let frame = Raw::Trigger {
            ap: Cycle::AP,
            to: [0xff; 6],
            aid: Cycle::AID,
            sense: false,
            kind,
            units: None,
            target,
            after_millis: 2,
        };
        let went = speaks_so(cx, frame, 60)?;
        ear::heard(listening).map(|_| ())?;
        let behind = looks(cx)?;
        let told = serde_json::json!({ "laptop": set, "went": went, "behind": behind });
        keep(cx, asks, &format!("answers/{name}"), &told);
    }
    Ok(())
}

/// MEASURE (tasks/772, 3): how the data waits.
#[derive(Clone, Copy)]
enum Waits {
    /// Nothing.
    Nothing,
    /// Eight frames, each a chain of its own.
    Alone,
    /// One frame ahead and eight behind it in one aggregate, four times.
    Together,
    /// Seven in one aggregate, prepared at once, three times; one.
    Seven,
}
/// What answers the answer.
#[derive(Clone, Copy, PartialEq)]
enum Behind {
    Nobody,
    Ack,
    BlockAck,
}
#[derive(Clone, Copy)]
struct Uplink {
    name: &'static str,
    category: crate::Category,
    waits: Waits,
    long: crate::Long,
    /// The TIDs let go for a Trigger.
    tids: u32,
    /// What the queue is said to hold, by sixteen octets.
    held: u32,
    /// The place for an HE Control in each frame.
    place: bool,
    /// Whether the queue is prepared.
    prepared: bool,
    /// The repeat of a chain that was not answered is prepared too.
    again: bool,
    /// The kind, the length, the MCS, the TID limit and the preferred category.
    asks: (u8, u16, u8, u8, u8),
    behind: Behind,
    /// The queue's timer of MU EDCA, by eight time units.
    timer: Option<u32>,
    /// The AIFSN beside it.
    waits_for: u32,
    /// What goes by contention, unprepared, right behind the row and once the timer ended.
    then: bool,
}

const ROOMY: u16 = 244;
const UPLINK: Uplink = Uplink {
    name: "one",
    category: crate::Category::BestEffort,
    waits: Waits::Alone,
    long: crate::Long::Short,
    tids: 0xff,
    held: 15,
    place: false,
    prepared: true,
    again: false,
    asks: (0, ROOMY, 0, 1, 0),
    behind: Behind::Nobody,
    timer: None,
    waits_for: 3,
    then: false,
};
const UPLINKS: [Uplink; 23] = [
    Uplink {
        name: "nothing",
        waits: Waits::Nothing,
        ..UPLINK
    },
    UPLINK,
    Uplink {
        name: "one-not-prepared",
        prepared: false,
        ..UPLINK
    },
    Uplink {
        name: "one-tid-not-let-go",
        tids: 0,
        ..UPLINK
    },
    Uplink {
        name: "one-too-long",
        long: crate::Long::Full,
        ..UPLINK
    },
    Uplink {
        name: "one-limit-0",
        asks: (0, ROOMY, 0, 0, 0),
        ..UPLINK
    },
    Uplink {
        name: "one-prefers-voice",
        asks: (0, ROOMY, 0, 1, 3),
        ..UPLINK
    },
    Uplink {
        name: "one-held-1600",
        held: 100,
        ..UPLINK
    },
    Uplink {
        name: "one-place",
        place: true,
        held: 100,
        ..UPLINK
    },
    Uplink {
        name: "one-by-bsrp",
        asks: (4, ROOMY, 0, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "background",
        category: crate::Category::Background,
        ..UPLINK
    },
    Uplink {
        name: "video",
        category: crate::Category::Video,
        ..UPLINK
    },
    Uplink {
        name: "voice",
        category: crate::Category::Voice,
        ..UPLINK
    },
    Uplink {
        name: "eight",
        waits: Waits::Together,
        asks: (0, ROOMY, 7, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "eight-place",
        waits: Waits::Together,
        place: true,
        held: 122,
        asks: (0, ROOMY, 7, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "eight-in-little-room",
        waits: Waits::Together,
        asks: (0, ROOMY, 2, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "eight-again",
        waits: Waits::Together,
        again: true,
        asks: (0, ROOMY, 2, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "eight-long",
        waits: Waits::Together,
        long: crate::Long::Full,
        asks: (0, ROOMY, 7, 1, 0),
        ..UPLINK
    },
    Uplink {
        name: "one-timer",
        timer: Some(30),
        ..UPLINK
    },
    Uplink {
        name: "one-acked",
        behind: Behind::Ack,
        ..UPLINK
    },
    Uplink {
        name: "one-acked-timer",
        behind: Behind::Ack,
        timer: Some(30),
        ..UPLINK
    },
    Uplink {
        name: "eight-acked",
        waits: Waits::Together,
        behind: Behind::BlockAck,
        asks: (0, ROOMY, 7, 1, 0),
        timer: Some(30),
        ..UPLINK
    },
    Uplink {
        name: "eight-little-acked",
        waits: Waits::Together,
        behind: Behind::BlockAck,
        asks: (0, ROOMY, 2, 1, 0),
        timer: Some(30),
        ..UPLINK
    },
];

const SEVEN: Uplink = Uplink {
    waits: Waits::Seven,
    held: 91,
    ..UPLINK
};
const LITTLE: (u8, u16, u8, u8, u8) = (0, ROOMY, 2, 1, 0);
const MUCH: (u8, u16, u8, u8, u8) = (0, ROOMY, 7, 1, 0);
const MORE: [Uplink; 11] = [
    Uplink {
        name: "seven",
        asks: MUCH,
        ..SEVEN
    },
    Uplink {
        name: "seven-little",
        asks: LITTLE,
        ..SEVEN
    },
    Uplink {
        name: "seven-little-again",
        asks: LITTLE,
        again: true,
        ..SEVEN
    },
    Uplink {
        name: "seven-little-place",
        asks: LITTLE,
        place: true,
        ..SEVEN
    },
    Uplink {
        name: "seven-little-acked",
        asks: LITTLE,
        behind: Behind::BlockAck,
        ..SEVEN
    },
    Uplink {
        name: "seven-acked",
        asks: MUCH,
        behind: Behind::BlockAck,
        ..SEVEN
    },
    Uplink {
        name: "seven-long",
        asks: MUCH,
        long: crate::Long::Full,
        held: 660,
        ..SEVEN
    },
    Uplink {
        name: "seven-long-acked",
        asks: MUCH,
        long: crate::Long::Full,
        held: 660,
        behind: Behind::BlockAck,
        ..SEVEN
    },
    Uplink {
        name: "then-by-2",
        asks: MUCH,
        behind: Behind::BlockAck,
        timer: Some(30),
        waits_for: 2,
        then: true,
        ..SEVEN
    },
    Uplink {
        name: "then-by-15",
        asks: MUCH,
        behind: Behind::BlockAck,
        timer: Some(30),
        waits_for: 15,
        then: true,
        ..SEVEN
    },
    Uplink {
        name: "then-by-0",
        asks: MUCH,
        behind: Behind::BlockAck,
        timer: Some(30),
        waits_for: 0,
        then: true,
        ..SEVEN
    },
];

const LAST: [Uplink; 2] = [
    Uplink {
        name: "busy-ready-by-15",
        asks: MUCH,
        behind: Behind::BlockAck,
        again: true,
        timer: Some(255),
        waits_for: 15,
        then: true,
        ..SEVEN
    },
    Uplink {
        name: "busy-ready-by-0",
        asks: MUCH,
        behind: Behind::BlockAck,
        again: true,
        timer: Some(255),
        waits_for: 0,
        then: true,
        ..SEVEN
    },
];

const fn asked(what: u32, value: u32) -> u32 {
    0xf800_0000 | what << 20 | value
}

/// One reading of the asked board's words.
fn reads(cx: &mut Cx<'_>, micros: u32) -> Result<serde_json::Value, Failure> {
    let [asks, _] = STATIONS;
    let told = cx.device(asks)?.call(WatchChannel { micros }, STEP)?;
    Ok(serde_json::json!(told))
}

/// MEASURE (tasks/772, 3): the data of a queue that waits for a Trigger.
fn uplink(cx: &mut Cx<'_>, rows: &[Uplink]) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let (ap, own) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let (ap, own) = (ap.octets(), own.octets());
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    let agreed = cx.device(asks)?.call(
        oer_hil_services_wifi_port::Agree {
            at: 0,
            category: crate::Category::BestEffort,
        },
        STEP,
    )?;
    keep(cx, asks, "uplink/agreed", &format!("{agreed:?}"));
    crate::he::goes_at(cx, asks, 4, oer_hil_services_wifi_port::HeGuard::Ltf2xNs800)?;
    count(cx, Some(Cycle::AID))?;
    // The speaker goes one slot behind a SIFS, without a backoff.
    let quick = WatchChannel {
        micros: asked(1, 2 << 14 | 1 << 10),
    };
    let _set = cx.device(speaks)?.call(quick, STEP)?;
    let mut first = 0_u16;
    for &row in rows {
        let (tid, queue) = match row.category {
            crate::Category::BestEffort => (0, 2),
            crate::Category::Background => (1, 3),
            crate::Category::Video => (5, 1),
            crate::Category::Voice => (7, 0),
        };
        sets(cx, PLAIN)?;
        let timer = asked(
            5,
            queue << 16
                | row
                    .timer
                    .map_or(0, |long| long | row.waits_for << 8 | 1 << 12 | 1 << 13),
        );
        let held = asked(
            0,
            u32::from(row.prepared) << 18
                | u32::from(row.again) << 17
                | u32::from(row.place) << 16
                | tid << 13
                | row.held,
        );
        let patience = asked(1, 3 << 14 | 15 << 10 | 1_023);
        sets(
            cx,
            [
                valid(0, row.tids),
                timer,
                held,
                patience,
                asked(2, 0),
                asked(3, 0),
            ],
        )?;
        let listening = ear::the_laptop_listens(cx, &format!("uplink-{}.pcap", row.name), CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_to(ap);
        let ahead = reads(cx, asked(6, 0))?;
        let (kind, length, mcs, limit, prefers) = row.asks;
        let triggers = Raw::Asks {
            ap,
            kind,
            length,
            mcs,
            limit,
            prefers,
            after_millis: 4,
        };
        let mut sent = Vec::new();
        let mut went = Vec::new();
        let mut timers = Vec::new();
        let mut bursts_steps = Vec::new();
        let bursts = match row.waits {
            Waits::Nothing | Waits::Alone => 1,
            Waits::Together => 4,
            Waits::Seven if row.then => 1,
            Waits::Seven => 6,
        };
        for _ in 0..bursts {
            // The frame ahead of the eight goes as it is; its number tells theirs.
            let mut answer = match row.behind {
                Behind::Nobody => None,
                Behind::Ack => Some(Raw::Acks {
                    to: own,
                    ap,
                    first: None,
                    tid: 0,
                }),
                Behind::BlockAck => Some(Raw::Acks {
                    to: own,
                    ap,
                    first: Some(0),
                    tid: 0,
                }),
            };
            if let (
                Some(Raw::Acks {
                    first: Some(from), ..
                }),
                Waits::Together | Waits::Seven,
            ) = (&mut answer, row.waits)
            {
                sets(cx, [asked(2, 1)])?;
                // The number of the last chain's first frame, and what went with it since.
                let one = sends(
                    cx,
                    first,
                    1,
                    crate::Pace::AtOnce,
                    crate::Long::Short,
                    row.category,
                )?;
                first = first.saturating_add(1);
                sent.push(one);
                *from = last_number(cx)?.wrapping_add(1) & 0xfff;
            }
            let times = if matches!(row.waits, Waits::Nothing | Waits::Alone) {
                50
            } else {
                8
            };
            std::thread::sleep(Duration::from_millis(20));
            let probe = Probe {
                frames: 0,
                measure: Some(Measure::Uplink(triggers, answer, times)),
            };
            let posted = cx.device(speaks)?.post(probe)?;
            std::thread::sleep(Duration::from_millis(12));
            match row.waits {
                Waits::Nothing => {}
                Waits::Alone => {
                    let pace = crate::Pace::Every { micros: 20_000 };
                    sent.push(sends(cx, first, 8, pace, row.long, row.category)?);
                    first = first.saturating_add(8);
                }
                Waits::Seven => {
                    sets(cx, [asked(2, 0)])?;
                    sent.push(sends(
                        cx,
                        first,
                        7,
                        crate::Pace::AtOnce,
                        row.long,
                        row.category,
                    )?);
                    first = first.saturating_add(7);
                }
                Waits::Together => {
                    sets(cx, [asked(2, 1)])?;
                    sent.push(sends(
                        cx,
                        first,
                        9,
                        crate::Pace::AtOnce,
                        row.long,
                        row.category,
                    )?);
                    first = first.saturating_add(9);
                }
            }
            timers.push(reads(cx, asked(6, 0))?);
            went.push(format!("{:?}", cx.device(speaks)?.wait(posted, STEP)?));
            if matches!(row.waits, Waits::Seven) {
                let mut steps = Vec::new();
                for page in 0..16 {
                    steps.push(reads(cx, asked(4, page))?);
                }
                bursts_steps.push(steps);
                sets(cx, [asked(3, 0)])?;
            }
        }
        if row.then {
            // While the timer runs, and twice behind its end, the last time by the longer AIFSN: the channel is filled.
            for (rest, aifsn) in [(0, 2), (2_300, 2), (1_000, 15)] {
                std::thread::sleep(Duration::from_millis(rest));
                sets(
                    cx,
                    [
                        if row.again { held } else { held & !(1 << 18) },
                        asked(2, 0),
                        asked(1, 2 << 14 | aifsn << 10),
                    ],
                )?;
                timers.push(reads(cx, asked(6, 0))?);
                let fills = Raw::Air {
                    air: Air {
                        color: 5,
                        txop: 127,
                        unread: false,
                        software: false,
                    },
                    to: NOBODYS,
                    rest_millis: 0,
                };
                let probe = Probe {
                    frames: 0,
                    measure: Some(Measure::Frames(fills, 110)),
                };
                let posted = cx.device(speaks)?.post(probe)?;
                std::thread::sleep(Duration::from_millis(10));
                let pace = crate::Pace::Every { micros: 6_300 };
                sent.push(sends(cx, first, 20, pace, row.long, row.category)?);
                first = first.saturating_add(20);
                timers.push(reads(cx, asked(6, 0))?);
                went.push(format!("{:?}", cx.device(speaks)?.wait(posted, STEP)?));
            }
        } else if row.timer.is_some() {
            for _ in 0..6 {
                std::thread::sleep(Duration::from_millis(50));
                timers.push(reads(cx, asked(6, 0))?);
            }
        }
        ear::heard(listening).map(|_| ())?;
        let mut steps = Vec::new();
        for page in 0..16 {
            steps.push(reads(cx, asked(4, page))?);
        }
        let told = serde_json::json!({
            "laptop": laptop, "ahead": ahead, "sent": sent, "went": went, "timers": timers, "steps": steps, "bursts": bursts_steps,
        });
        keep(cx, asks, &format!("uplink/{}", row.name), &told);
    }
    Ok(())
}

fn sends(
    cx: &mut Cx<'_>,
    first: u16,
    frames: u16,
    pace: crate::Pace,
    long: crate::Long,
    category: crate::Category,
) -> Result<String, Failure> {
    let [asks, _] = STATIONS;
    let send = oer_hil_services_wifi_port::Send {
        to: 0,
        first,
        frames,
        long,
        pace,
        category,
    };
    Ok(format!("{:?}", cx.device(asks)?.call(send, STEP)?))
}

/// What the third board's ear had since it was asked last: how long that was and how long its channel was busy, in
/// microseconds, and its counts by the format and by what was wrong.
fn ear_of_the_third(cx: &mut Cx<'_>) -> Result<(u32, u32, serde_json::Value), Failure> {
    let told = cx.device(AP)?.call(WatchChannel { micros: 200 }, STEP)?;
    let oer_hil_services_wifi_port::ChannelWatched::Watched(windows) = told else {
        return Err(Failure::Fail(format!("{told:?}")));
    };
    let [.., last] = windows;
    Ok((last.lasted, last.busy, serde_json::json!(windows)))
}

/// What the asked board counts: the Triggers that it took and the answers that it sent.
fn answered(cx: &mut Cx<'_>) -> Result<[u32; 2], Failure> {
    let [asks, _] = STATIONS;
    let told = cx.device(asks)?.call(READ, STEP)?;
    let oer_hil_services_wifi_port::ChannelWatched::Watched(windows) = told else {
        return Err(Failure::Fail(format!("{told:?}")));
    };
    let counts = windows
        .get(10)
        .ok_or_else(|| Failure::Defect("no counts".to_owned()))?;
    Ok([counts.lasted & 0xffff, counts.busy])
}

/// What one part of a state gave.
struct Part {
    taken: u32,
    busy: u32,
    told: serde_json::Value,
}

/// MEASURE (tasks/766, 89): whether the asked board contends for a unit that is for whoever comes, with each unnamed bit of
/// UORA_CONTROL set by itself, and as it is between two of them.
fn random_bits(cx: &mut Cx<'_>, states: &[u32]) -> Result<(), Failure> {
    const ONE: Option<(u8, u8)> = Some((61, 1));
    const fn one_bit(bits: u32) -> u32 {
        0xf6c0_0000 | bits
    }
    let [asks, speaks] = STATIONS;
    let (ap, _) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let ap = ap.octets();
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    crate::he::goes_at(cx, asks, 4, oer_hil_services_wifi_port::HeGuard::Ltf2xNs800)?;
    count(cx, Some(Cycle::AID))?;
    let trigger = |aid, kind, units| Raw::Trigger {
        ap,
        to: [0xff; 6],
        aid,
        sense: false,
        kind,
        units,
        target: 60,
        after_millis: 2,
    };
    let listening = ear::the_laptop_listens(cx, "random-bits.pcap", CHANNEL)?;
    let mut first = 0_u16;
    let mut ground = [0_u32; 2];
    for (state, &bits) in states.iter().enumerate() {
        let bit = (bits != 0).then_some(bits);
        let name = format!("{state:02}-{bits:05x}");
        // A part anew where the air had more than was asked.
        let mut tries = 0;
        let parts = loop {
            sets(cx, PLAIN)?;
            sets(cx, [windows(0, 0), for_all(0), one_bit(bits)])?;
            let mut parts = Vec::new();
            for (what, aid, kind, units, times) in [
                ("a", 0, 4_u8, ONE, 200_u8),
                ("b", 0, 0, ONE, 200),
                ("c", Cycle::AID, 4, None, 50),
                ("d", Cycle::AID, 0, None, 50),
            ] {
                sets(cx, PLAIN)?;
                if what == "a" {
                    sets(cx, [software(2, 5_000), control(2, 0), valid(4, 1)])?;
                }
                let laptop = the_laptop_reads_the_answers_of(aid, ap);
                let was = answered(cx)?;
                let _since = ear_of_the_third(cx)?;
                let probe = Probe {
                    frames: 0,
                    measure: Some(Measure::Frames(trigger(aid, kind, units), times)),
                };
                let (went, sent) = if let "b" | "d" = what {
                    // The queue, prepared, contends long: each frame meets several Triggers.
                    sets(
                        cx,
                        [
                            valid(0, 0xff),
                            asked(0, 1 << 18 | 15),
                            asked(1, 3 << 14 | 15 << 10 | 1_023),
                            asked(2, 0),
                        ],
                    )?;
                    let frames = u16::from(times / 10);
                    let posted = cx.device(speaks)?.post(probe)?;
                    let sent = sends(
                        cx,
                        first,
                        frames,
                        crate::Pace::Every { micros: 20_000 },
                        crate::Long::Short,
                        crate::Category::BestEffort,
                    )?;
                    first = first.wrapping_add(frames);
                    (cx.device(speaks)?.wait(posted, STEP)?, Some(sent))
                } else {
                    (cx.device(speaks)?.call(probe, STEP)?, None)
                };
                let (lasted, busy, ear) = ear_of_the_third(cx)?;
                let now = answered(cx)?;
                if let "b" | "d" = what {
                    sets(cx, [asked(1, 0), asked(0, 0)])?;
                }
                let taken = now[0].wrapping_sub(was[0]) & 0xffff;
                let told = serde_json::json!({
                    "taken": taken, "answered": [was[1], now[1]], "lasted": lasted, "busy": busy,
                    "went": format!("{went:?}"), "sent": sent, "laptop": laptop, "ear": ear,
                });
                parts.push(Part { taken, busy, told });
            }
            let extra = bit.is_some()
                && parts
                    .iter()
                    .zip(&ground)
                    .any(|(part, ground)| part.taken == 0 && part.busy > ground + 60_000);
            tries += 1;
            if !extra || tries == 2 {
                check(!extra, format!("{name}: more on the air than was asked"))?;
                break parts;
            }
        };
        let stands = looks(cx)?;
        sets(cx, [one_bit(0)])?;
        let back = looks(cx)?;
        let told: Vec<_> = parts.iter().map(|part| &part.told).collect();
        keep(
            cx,
            asks,
            &format!("bits/{name}"),
            &serde_json::json!({ "parts": told, "stands": stands, "back": back }),
        );
        let [a, b, c, _] = parts.as_slice() else {
            return Err(Failure::Defect("four parts".to_owned()));
        };
        check(
            c.taken >= 45,
            format!("{name}: its own unit answered {} of 50", c.taken),
        )?;
        if bit.is_none() {
            ground = [a.busy, b.busy];
            check(
                state > 0 || a.taken + b.taken == 0,
                format!("as it is, {} and {} were answered", a.taken, b.taken),
            )?;
        }
    }
    sets(cx, PLAIN)?;
    sets(cx, [windows(7, 31), for_all(0)])?;
    ear::heard(listening).map(|_| ())
}

/// Each bit by itself, with the word as it is ahead of it and behind.
const EACH_ALONE: [u32; 37] = {
    let mut states = [0; 37];
    let mut bit = 0;
    while bit < 18 {
        states[bit * 2 + 1] = 1 << bit;
        bit += 1;
    }
    states
};
/// Forty random halves of the eighteen, drawn once; the word as it is at both ends and behind each ten.
const HALVES: [u32; 45] = [
    0, 0x1917c, 0x24ed4, 0x0d566, 0x31659, 0x2f298, 0x35915, 0x33338, 0x07768, 0x2af24, 0x2d9c1, 0,
    0x394d8, 0x162ae, 0x07ec2, 0x29366, 0x0a3f2, 0x2ab4a, 0x17aa8, 0x2c72c, 0x2d83a, 0x3147a, 0,
    0x225cb, 0x3cc15, 0x0f159, 0x0e5c6, 0x0e25b, 0x15a8d, 0x16933, 0x1b427, 0x3552a, 0x0477c, 0,
    0x03979, 0x09e36, 0x13b32, 0x2a6e1, 0x246ab, 0x24d6c, 0x13b15, 0x1ea83, 0x2362d, 0x1398e, 0,
];

/// The asked board a station of the third board's network, and the speaker in its access point's name: their addresses.
fn a_station_is_asked(cx: &mut Cx<'_>) -> Result<([u8; 6], [u8; 6]), Failure> {
    let [_, speaks] = STATIONS;
    let (ap, own) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    Ok((ap.octets(), own.octets()))
}

/// MEASURE (tasks/766, 89): whether the laptop reads an answer by the identifier 0: the station is told that it is its own.
fn identifier_zero(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let (ap, _) = a_station_is_asked(cx)?;
    count(cx, Some(Cycle::AID))?;
    for (name, own, asked_of, kind) in [
        ("00-123-asked-123", Cycle::AID, Cycle::AID, 4_u8),
        ("01-123-asked-0", Cycle::AID, 0, 4),
        ("02-0-asked-0", 0, 0, 4),
        ("03-123-asked-7d0", Cycle::AID, NOBODYS_AID, 4),
        ("04-123-asked-0", Cycle::AID, 0, 4),
        ("05-0-asked-0", 0, 0, 4),
        ("06-123-asked-7d0", Cycle::AID, NOBODYS_AID, 4),
        ("07-123-asked-0", Cycle::AID, 0, 4),
        ("08-0-asked-0", 0, 0, 4),
        ("09-123-asked-7d0", Cycle::AID, NOBODYS_AID, 4),
        ("10-123-asked-0", Cycle::AID, 0, 4),
        ("11-0-asked-0", 0, 0, 4),
        ("12-123-asked-7d0", Cycle::AID, NOBODYS_AID, 4),
        ("13-123-asked-0", Cycle::AID, 0, 4),
        ("14-0-asked-0", 0, 0, 4),
        ("15-123-asked-7d0", Cycle::AID, NOBODYS_AID, 4),
        ("16-123-asked-123", Cycle::AID, Cycle::AID, 4),
    ] {
        sets(cx, PLAIN)?;
        sets(cx, [0xf690_1000 | u32::from(own)])?;
        let stands = reads(cx, 0xf6e0_0000)?;
        let listening = ear::the_laptop_listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_of(asked_of, ap);
        let was = answered(cx)?;
        let _since = ear_of_the_third(cx)?;
        let trigger = Raw::Trigger {
            ap,
            to: [0xff; 6],
            aid: asked_of,
            sense: false,
            kind,
            units: Some((61, 1)),
            target: 60,
            after_millis: 2,
        };
        let probe = Probe {
            frames: 0,
            measure: Some(Measure::Frames(trigger, 50)),
        };
        let went = format!("{:?}", cx.device(speaks)?.call(probe, STEP)?);
        let (_, busy, ear) = ear_of_the_third(cx)?;
        let now = answered(cx)?;
        ear::heard(listening).map(|_| ())?;
        let told = serde_json::json!({
            "laptop": laptop, "went": went, "busy": busy, "ear": ear, "stands": stands,
            "taken": now[0].wrapping_sub(was[0]) & 0xffff, "answered": [was[1], now[1]],
        });
        keep(cx, asks, &format!("zero/{name}"), &told);
    }
    Ok(())
}

/// MEASURE (tasks/766, 89): what a queue that was prepared for a Trigger leaves in the MAC's words.
fn what_stays(cx: &mut Cx<'_>) -> Result<(), Failure> {
    use oer_hil_services_wifi_port::{HeCarriers, HeGuard, Rate, SetRate};
    const HE: Rate = Rate::He {
        mcs: 4,
        guard: HeGuard::Ltf2xNs800,
        carriers: HeCarriers::Single,
    };
    const HT: Rate = Rate::Ht {
        mcs: 4,
        width: Width::Mhz20,
    };
    const PREPARES: [u32; 4] = [
        valid(0, 0xff),
        asked(0, 1 << 18 | 15),
        asked(1, 3 << 14 | 15 << 10 | 1_023),
        asked(2, 0),
    ];
    const BACK: [u32; 2] = [asked(1, 0), asked(0, 0)];
    let [asks, speaks] = STATIONS;
    let (ap, _) = a_station_is_asked(cx)?;
    count(cx, Some(Cycle::AID))?;
    let mut first = 0_u16;
    let he = |mcs| Rate::He {
        mcs,
        guard: HeGuard::Ltf2xNs800,
        carriers: HeCarriers::Single,
    };
    for (name, sets_them, sent, triggers, down, polled, fifty) in [
        ("00-first", false, 0_u16, false, None, false, 50_u16),
        (
            "01-one-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            1_u16,
        ),
        ("02-nothing", false, 0_u16, false, None, false, 0_u16),
        (
            "03-ofdm",
            false,
            0_u16,
            false,
            Some((Rate::Ofdm24M, 0)),
            false,
            50_u16,
        ),
        (
            "04-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            50_u16,
        ),
        ("05-ht", false, 0_u16, false, Some((HT, 0)), false, 50_u16),
        (
            "06-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            50_u16,
        ),
        ("07-he", false, 0_u16, false, Some((HE, 0)), false, 50_u16),
        (
            "08-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            50_u16,
        ),
        (
            "09-up-er",
            false,
            0_u16,
            false,
            Some((he(0), 0x104)),
            false,
            50_u16,
        ),
        (
            "10-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            50_u16,
        ),
        (
            "11-he-slow",
            false,
            0_u16,
            false,
            Some((he(0), 0)),
            false,
            50_u16,
        ),
        (
            "12-er",
            false,
            0_u16,
            false,
            Some((he(0), 4)),
            false,
            50_u16,
        ),
        ("13-nothing", false, 0_u16, false, None, false, 0_u16),
    ] {
        let listening = ear::the_laptop_listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let _laptop = the_laptop_reads_the_answers_to(ap);
        sets(cx, PLAIN)?;
        if let Some((rate, shape)) = down {
            let up = shape >> 8 == 1;
            let from = if up { asks } else { AP };
            let shaped = |shape: u32| WatchChannel {
                micros: (shape & 0xff) << 24 | 200,
            };
            let _shape = cx.device(from)?.call(shaped(shape), STEP)?;
            let set = cx.device(from)?.call(SetRate { rate }, STEP)?;
            check(
                set == oer_hil_services_wifi_port::RateSet::Set,
                format!("{set:?}"),
            )?;
            let send = oer_hil_services_wifi_port::Send {
                to: 0,
                first,
                frames: fifty,
                long: crate::Long::Full,
                pace: crate::Pace::AtOnce,
                category: crate::Category::BestEffort,
            };
            first = first.wrapping_add(fifty);
            let _sent = crate::settled(from, cx.device(from)?.call(send, STEP)?)?;
            let _shape = cx.device(from)?.call(shaped(0), STEP)?;
        }
        if polled {
            sets(cx, [S0, valid(1, 0)])?;
            let trigger = Raw::Trigger {
                ap,
                to: [0xff; 6],
                aid: Cycle::AID,
                sense: false,
                kind: 4,
                units: None,
                target: 60,
                after_millis: 2,
            };
            let probe = Probe {
                frames: 0,
                measure: Some(Measure::Frames(trigger, 50)),
            };
            let _went = cx.device(speaks)?.call(probe, STEP)?;
        }
        if sets_them {
            let set = cx.device(asks)?.call(SetRate { rate: HE }, STEP)?;
            check(
                set == oer_hil_services_wifi_port::RateSet::Set,
                format!("{set:?}"),
            )?;
            sets(cx, PREPARES)?;
        }
        let posted = if triggers {
            let trigger = Raw::Trigger {
                ap,
                to: [0xff; 6],
                aid: Cycle::AID,
                sense: false,
                kind: 0,
                units: None,
                target: 60,
                after_millis: 2,
            };
            let probe = Probe {
                frames: 0,
                measure: Some(Measure::Frames(trigger, 50)),
            };
            Some(cx.device(speaks)?.post(probe)?)
        } else {
            None
        };
        if sent > 0 {
            let pace = crate::Pace::Every { micros: 20_000 };
            let _sent = sends(
                cx,
                first,
                sent,
                pace,
                crate::Long::Short,
                crate::Category::BestEffort,
            )?;
            first = first.wrapping_add(sent);
        }
        if let Some(posted) = posted {
            let _went = cx.device(speaks)?.wait(posted, STEP)?;
        }
        if sets_them {
            sets(cx, BACK)?;
        }
        sets(cx, PLAIN)?;
        let mut pages = Vec::new();
        for rate in [Rate::Ofdm24M, HT, HE] {
            let set = cx.device(asks)?.call(SetRate { rate }, STEP)?;
            check(
                set == oer_hil_services_wifi_port::RateSet::Set,
                format!("{set:?}"),
            )?;
            let _sent = sends(
                cx,
                first,
                10,
                crate::Pace::AtOnce,
                crate::Long::Full,
                crate::Category::BestEffort,
            )?;
            first = first.wrapping_add(10);
        }
        for page in 0..64 {
            pages.push(reads(cx, 0xf6e0_0000 | page)?);
        }
        ear::heard(listening).map(|_| ())?;
        keep(
            cx,
            asks,
            &format!("stays/{name}"),
            &serde_json::json!(pages),
        );
    }
    Ok(())
}

/// MEASURE (tasks/772, 3): what Duration an answer in HE TB has by that of its Trigger.
fn durations(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let (ap, _) = a_station_is_asked(cx)?;
    count(cx, Some(Cycle::AID))?;
    crate::he::weaker_by(cx, asks, 10)?;
    for (at, (micros, length, kind)) in [
        (0_u16, 244_u16, 4_u8),
        (300, 244, 4),
        (368, 244, 4),
        (400, 244, 4),
        (879, 244, 4),
        (880, 244, 4),
        (1_500, 244, 4),
        (5_000, 244, 4),
        (9_000, 244, 4),
        (1_500, 484, 4),
        (1_500, 244, 0),
        (0, 244, 4),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("{at:02}-{micros}-{length}-{kind}");
        let listening = ear::the_laptop_listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_of(Cycle::AID, ap);
        let was = answered(cx)?;
        let _since = ear_of_the_third(cx)?;
        let trigger = Raw::Reserving {
            ap,
            aid: Cycle::AID,
            kind,
            micros,
            length,
        };
        let probe = Probe {
            frames: 0,
            measure: Some(Measure::Frames(trigger, 50)),
        };
        let went = format!("{:?}", cx.device(speaks)?.call(probe, STEP)?);
        let (_, busy, ear) = ear_of_the_third(cx)?;
        let now = answered(cx)?;
        ear::heard(listening).map(|_| ())?;
        let told = serde_json::json!({
            "laptop": laptop, "went": went, "busy": busy, "ear": ear,
            "taken": now[0].wrapping_sub(was[0]) & 0xffff, "answered": now[1].wrapping_sub(was[1]),
        });
        keep(cx, asks, &format!("durations/{name}"), &told);
    }
    crate::he::weaker_by(cx, asks, 0)
}

/// MEASURE (tasks/766, 89): three full frames go, and the board is left to the debugger with the last one's words in its queue.
fn one_lies(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, _] = STATIONS;
    let _pair = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let pace = crate::Pace::Every { micros: 4_000 };
    let sent = sends(
        cx,
        0,
        3,
        pace,
        crate::Long::Full,
        crate::Category::BestEffort,
    )?;
    crate::he::weaker_by(cx, asks, 10)?;
    let again = sends(
        cx,
        3,
        3,
        pace,
        crate::Long::Full,
        crate::Category::BestEffort,
    )?;
    keep(cx, asks, "lies", &format!("{sent} {again}"));
    std::thread::sleep(Duration::from_secs(150));
    Ok(())
}

/// MEASURE (tasks/766, 89): an NDP by the whole recipe of the vendor's bench behind each of `times` announcements to the third
/// board, which is a station here: nobody is the access point.
fn sounded(cx: &mut Cx<'_>, times: u8, rows: &[(&str, u32)]) -> Result<(), Failure> {
    let [sends, _] = STATIONS;
    boot(cx)?;
    let third = start(cx, AP)?.station;
    let _own = start(cx, sends)?;
    for (role, peer) in [(AP, Cycle::AP), (sends, third)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Open,
            traffic: Traffic::Qos,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    let installed = cx.device(AP)?.call(
        Probe {
            frames: 0,
            measure: Some(Measure::Count(Some(Cycle::AID))),
        },
        STEP,
    )?;
    keep(cx, AP, "installed", &format!("{installed:?}"));
    crate::he::weaker_by(cx, sends, 10)?;
    // The bench's announcement: two slots, and one more for what is behind it.
    sets(cx, [asked(1, 2 << 14 | 2)])?;
    for (name, behind) in rows {
        let listening = ear::the_laptop_listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let _ready = reads(cx, 0xf500_0000 | behind)?;
        let counted = |cx: &mut Cx<'_>| -> Result<[serde_json::Value; 2], Failure> {
            let mut pages = [serde_json::Value::Null, serde_json::Value::Null];
            for (page, place) in [0x380_u32 / 128, 0x500 / 128].into_iter().zip(&mut pages) {
                let micros = 0xf6e0_0000 | page;
                *place = serde_json::json!(cx.device(AP)?.call(WatchChannel { micros }, STEP)?);
            }
            Ok(pages)
        };
        let before = counted(cx)?;
        let _since = ear_of_the_third(cx)?;
        let frame = Raw::Announcement {
            ap: Cycle::AP,
            to: third,
            aid: Cycle::AID,
        };
        let went = cx.device(sends)?.call(
            Probe {
                frames: 0,
                measure: Some(Measure::Frames(frame, times)),
            },
            STEP,
        )?;
        let (lasted, busy, ear) = ear_of_the_third(cx)?;
        let after = counted(cx)?;
        let words = reads(cx, 0xf500_0000)?;
        let again = reads(cx, 0xf500_0000)?;
        ear::heard(listening).map(|_| ())?;
        let told = serde_json::json!({
            "went": format!("{went:?}"), "lasted": lasted, "busy": busy, "ear": ear,
            "words": words, "again": again, "before": before, "after": after,
        });
        keep(cx, sends, &format!("ndp/{name}"), &told);
    }
    sets(cx, [asked(1, 0)])?;
    crate::he::weaker_by(cx, sends, 0)
}

/// Whom the Triggers ahead of a row are to, and what the laptop is told.
const NOBODYS_AID: u16 = 0x7d0;

/// MEASURE (tasks/766, 89): an HE TB PPDU by hand, without a Trigger and behind one, beside the same frames in HE SU.
fn by_hand(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const SU: u32 = 0;
    const ZERO: u32 = 20;
    const ONE: u32 = 21;
    let [asks, speaks] = STATIONS;
    let (ap, own) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let (ap, own) = (ap.octets(), own.octets());
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    count(cx, Some(Cycle::AID))?;
    crate::he::goes_at(
        cx,
        asks,
        0,
        oer_hil_services_wifi_port::HeGuard::Ltf2xNs1600,
    )?;
    crate::he::weaker_by(cx, asks, 10)?;
    // The asked board goes a slot behind what was on the air.
    let quick = asked(1, 2 << 14 | 1 << 10);
    let mut first = 0_u16;
    let mut control: Option<(i8, i8)> = None;
    for (name, shape, frames, ahead) in [
        ("00-su", SU, 50_u16, None),
        ("01-zero", ZERO, 50, None),
        ("02-su", SU, 50, None),
        ("03-one", ONE, 50, None),
        ("04-su", SU, 50, None),
        ("05-triggers-alone", SU, 0, Some(NOBODYS_AID)),
        ("06-zero-behind", ZERO, 50, Some(NOBODYS_AID)),
        ("07-one-behind", ONE, 50, Some(NOBODYS_AID)),
        ("08-su-behind", SU, 50, Some(NOBODYS_AID)),
        ("09-one-behind-0", ONE, 50, Some(0)),
        ("10-su", SU, 50, None),
    ] {
        sets(cx, PLAIN)?;
        sets(cx, [if ahead.is_some() { quick } else { asked(1, 0) }])?;
        let listening = ear::the_laptop_listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_of(ahead.unwrap_or(Cycle::AID), ap);
        let _before = crate::take(cx, AP)?;
        let _shape = cx.device(asks)?.call(
            WatchChannel {
                micros: shape << 24 | 200,
            },
            STEP,
        )?;
        let _since = ear_of_the_third(cx)?;
        let posted = match ahead {
            Some(aid) => {
                let trigger = Raw::Trigger {
                    ap,
                    to: [0xff; 6],
                    aid,
                    sense: false,
                    kind: 4,
                    units: None,
                    target: 30,
                    after_millis: 1,
                };
                let probe = Probe {
                    frames: 0,
                    measure: Some(Measure::Frames(trigger, 200)),
                };
                Some(cx.device(speaks)?.post(probe)?)
            }
            None => None,
        };
        let sent = if frames > 0 {
            let pace = crate::Pace::Every { micros: 4_000 };
            let sent = sends(
                cx,
                first,
                frames,
                pace,
                crate::Long::Full,
                crate::Category::BestEffort,
            )?;
            first = first.wrapping_add(frames);
            sent
        } else {
            String::new()
        };
        let went = match posted {
            Some(posted) => format!("{:?}", cx.device(speaks)?.wait(posted, STEP)?),
            None => String::new(),
        };
        let (lasted, busy, ear) = ear_of_the_third(cx)?;
        let words = [
            reads(cx, 0xf6e0_0000 | 0x494 / 128)?,
            reads(cx, 0xf6e0_0000 | 0x500 / 128)?,
        ];
        let _shape = cx.device(asks)?.call(WatchChannel { micros: 200 }, STEP)?;
        let (octets, _) = ear::heard(listening)?;
        let heard = levels(&octets, own, ap)?;
        let received = crate::take(cx, AP)?;
        let [of, ..] = received.from;
        keep(
            cx,
            asks,
            &format!("by-hand/{name}"),
            &serde_json::json!({
                "laptop": laptop, "sent": sent, "went": went, "lasted": lasted, "busy": busy, "ear": ear, "words": words,
                "heard": heard.len(), "median": heard.get(heard.len() / 2), "loudest": heard.last(), "to_ap": format!("{of:?}"),
            }),
        );
        if let (Some(median), Some(loudest)) = (heard.get(heard.len() / 2), heard.last()) {
            match control {
                None => control = Some((*median, *loudest)),
                Some((was, most)) => check(
                    *median <= was.saturating_add(3) && *loudest <= most.saturating_add(3),
                    format!("{name}: {median} and {loudest} dBm for {was} and {most}"),
                )?,
            }
        }
    }
    sets(cx, [asked(1, 0)])?;
    crate::he::weaker_by(cx, asks, 0)
}

/// What one row of the start's bits is.
#[derive(Clone, Copy)]
enum StartRow {
    /// Frames of one board to another by a rate, of the shape's code.
    Frames {
        up: bool,
        rate: oer_hil_services_wifi_port::Rate,
        shape: u32,
    },
    /// Triggers of the kind to the asked board, with frames waiting or not.
    Triggers { kind: u8, waiting: bool },
}

const START_ROWS: [(&str, StartRow); 12] = {
    use oer_hil_services_wifi_port::{HeCarriers, HeGuard, Rate};
    const OFDM: Rate = Rate::Ofdm24M;
    const HT: Rate = Rate::Ht {
        mcs: 4,
        width: Width::Mhz20,
    };
    const fn he(mcs: u8) -> Rate {
        Rate::He {
            mcs,
            guard: HeGuard::Ltf2xNs800,
            carriers: HeCarriers::Single,
        }
    }
    const fn frames(up: bool, rate: Rate, shape: u32) -> StartRow {
        StartRow::Frames { up, rate, shape }
    }
    const fn triggers(kind: u8, waiting: bool) -> StartRow {
        StartRow::Triggers { kind, waiting }
    }
    [
        ("up-ofdm", frames(true, OFDM, 0)),
        ("up-ht", frames(true, HT, 0)),
        ("up-he", frames(true, he(4), 0)),
        ("up-er", frames(true, he(0), 4)),
        ("down-ofdm", frames(false, OFDM, 0)),
        ("down-ht", frames(false, HT, 0)),
        ("down-he", frames(false, he(4), 0)),
        ("down-er", frames(false, he(0), 4)),
        ("bsrp", triggers(4, false)),
        ("basic", triggers(0, true)),
        ("mu-rts", triggers(3, false)),
        ("feedback", triggers(7, false)),
    ]
};

/// A state: its name, the bit that is cleared in it, by how many steps the asked board's data is weaker.
type StartState = (&'static str, Option<u32>, u32);
const TWO_BITS: &[StartState] = &[
    ("0-as-it-is", None, 0),
    ("1-c98-2-clear", Some(0), 0),
    ("2-as-it-is", None, 0),
    ("3-cc0-31-clear", Some(1), 0),
    ("4-as-it-is", None, 0),
    ("5-c98-2-clear", Some(0), 0),
    ("6-as-it-is", None, 0),
    ("7-cc0-31-clear", Some(1), 0),
    ("8-as-it-is", None, 0),
];
const BIT_17: &[StartState] = &[
    ("0-least", None, 10),
    ("1-least-clear", Some(2), 10),
    ("2-least", None, 10),
    ("3-least-clear", Some(2), 10),
    ("4-least", None, 10),
    ("5-own", None, 0),
    ("6-own-clear", Some(2), 0),
    ("7-own", None, 0),
];

/// The levels of what the asked board sent in a capture, in dBm, in their order: of its own address, and the Acks and CTS
/// that go to the access point.
fn levels(octets: &[u8], own: [u8; 6], ap: [u8; 6]) -> Result<Vec<i8>, Failure> {
    use oer_hil_host_air::{Records, radiotap};
    let refused =
        |error| Failure::NotJudged(oer_hil_host_harness::Cause::Stand, format!("{error:?}"));
    let mut levels = Vec::new();
    for record in Records::new(octets).map_err(refused)? {
        let record = record.map_err(refused)?;
        let Some(received) = radiotap::read(record.octets) else {
            continue;
        };
        let frame = received.frame;
        let answers =
            matches!(frame.first(), Some(0xd4 | 0xc4)) && frame.get(4..10) == Some(&ap[..]);
        if let (true, Some(level)) = (
            answers || frame.get(10..16) == Some(&own[..]),
            received.signal,
        ) {
            levels.push(level.get());
        }
    }
    levels.sort_unstable();
    Ok(levels)
}

/// MEASURE (tasks/766, 89): each bit that the start of HE sets, cleared by itself, between two states as they are. With
/// `by_level` the laptop listens for each row by itself, and a row that is too loud ends the run.
fn start_bits(cx: &mut Cx<'_>, states: &[StartState], by_level: bool) -> Result<(), Failure> {
    const fn start_bit(number: u32, set: bool) -> u32 {
        0xf6d0_0000 | number | (set as u32) << 4
    }
    /// The bit's word as it stands, nothing written.
    const fn stands(number: u32) -> u32 {
        0xf6d0_0000 | number | 1 << 5
    }
    let [asks, speaks] = STATIONS;
    let (ap, own) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let (ap, own) = (ap.octets(), own.octets());
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    count(cx, Some(Cycle::AID))?;
    let mut whole_run = if by_level {
        None
    } else {
        let listening = ear::the_laptop_listens(cx, "start-bits.pcap", CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_to(ap);
        keep(cx, asks, "start/laptop", &laptop);
        Some(listening)
    };
    let beside = |told: &serde_json::Value| {
        told.pointer("/Watched/0/busy")
            .and_then(serde_json::Value::as_u64)
            .map(|word| word & !(1 << 17))
    };
    let found = reads(cx, stands(2))?;
    keep(cx, asks, "start/found", &found);
    let mut loud: Vec<Option<(i8, i8)>> = vec![None; START_ROWS.len()];
    let mut first = 0_u16;
    let mut ground = [u32::MAX; START_ROWS.len()];
    for &(state, cleared, steps) in states {
        crate::he::weaker_by(cx, asks, steps)?;
        let turned = match cleared {
            Some(number) => Some(reads(cx, start_bit(number, false))?),
            None => None,
        };
        let mut told = serde_json::Map::new();
        let mut went_up = 0_u32;
        for (place, (name, row)) in START_ROWS.into_iter().enumerate() {
            let mut tries = 0;
            loop {
                let listening = if by_level {
                    let file = format!("{state}-{name}.pcap");
                    let listening = ear::the_laptop_listens(cx, &file, CHANNEL)?;
                    let _laptop = the_laptop_reads_the_answers_to(ap);
                    Some(listening)
                } else {
                    None
                };
                sets(cx, PLAIN)?;
                let was = answered(cx)?;
                let _before = crate::take(cx, AP)?;
                let _before = crate::take(cx, asks)?;
                let (shape_up, shape_down) = match row {
                    StartRow::Frames { up, shape, .. } if up => (shape, 0),
                    StartRow::Frames { shape, .. } => (0, shape),
                    StartRow::Triggers { .. } => (0, 0),
                };
                let shaped = |shape: u32| WatchChannel {
                    micros: shape << 24 | 200,
                };
                let _shape = cx.device(asks)?.call(shaped(shape_up), STEP)?;
                let _shape = cx.device(AP)?.call(shaped(shape_down), STEP)?;
                let sent = match row {
                    StartRow::Frames { up, rate, .. } => {
                        let from = if up { asks } else { AP };
                        let set = cx
                            .device(from)?
                            .call(oer_hil_services_wifi_port::SetRate { rate }, STEP)?;
                        check(
                            set == oer_hil_services_wifi_port::RateSet::Set,
                            format!("{from}: {set:?}"),
                        )?;
                        let send = oer_hil_services_wifi_port::Send {
                            to: 0,
                            first,
                            frames: 50,
                            long: crate::Long::Full,
                            pace: crate::Pace::AtOnce,
                            category: crate::Category::BestEffort,
                        };
                        first = first.wrapping_add(50);
                        let settled = crate::settled(from, cx.device(from)?.call(send, STEP)?)?;
                        if up {
                            went_up = went_up.saturating_add(settled.acknowledged.into());
                        }
                        format!("{settled:?}")
                    }
                    StartRow::Triggers { kind, waiting } => {
                        if kind == 4 {
                            sets(cx, [S0, valid(1, 0)])?;
                        }
                        let trigger = Raw::Trigger {
                            ap,
                            to: [0xff; 6],
                            aid: Cycle::AID,
                            sense: kind == 3,
                            kind,
                            units: None,
                            target: if steps == 0 { 60 } else { 30 },
                            after_millis: 2,
                        };
                        let probe = Probe {
                            frames: 0,
                            measure: Some(Measure::Frames(trigger, 50)),
                        };
                        if waiting {
                            crate::he::goes_at(
                                cx,
                                asks,
                                4,
                                oer_hil_services_wifi_port::HeGuard::Ltf2xNs800,
                            )?;
                            sets(
                                cx,
                                [
                                    valid(0, 0xff),
                                    asked(0, 1 << 18 | 15),
                                    asked(1, 3 << 14 | 15 << 10 | 1_023),
                                    asked(2, 0),
                                ],
                            )?;
                            let posted = cx.device(speaks)?.post(probe)?;
                            let pace = crate::Pace::Every { micros: 20_000 };
                            let sent = sends(
                                cx,
                                first,
                                5,
                                pace,
                                crate::Long::Short,
                                crate::Category::BestEffort,
                            )?;
                            first = first.wrapping_add(5);
                            let went = cx.device(speaks)?.wait(posted, STEP)?;
                            sets(cx, [asked(1, 0), asked(0, 0)])?;
                            format!("{went:?} {sent}")
                        } else {
                            format!("{:?}", cx.device(speaks)?.call(probe, STEP)?)
                        }
                    }
                };
                let (lasted, busy, ear) = ear_of_the_third(cx)?;
                let _shape = cx.device(asks)?.call(shaped(0), STEP)?;
                let now = answered(cx)?;
                let whole = |cx: &mut Cx<'_>, role: &str| -> Result<String, Failure> {
                    let received = crate::take(cx, role)?;
                    let [of, ..] = received.from;
                    Ok(format!("{of:?}"))
                };
                let to_ap = whole(cx, AP)?;
                let to_asked = whole(cx, asks)?;
                let mut level = None;
                if let Some(listening) = listening {
                    let (octets, _) = ear::heard(listening)?;
                    let heard = levels(&octets, own, ap)?;
                    let median = heard.get(heard.len() / 2).copied();
                    level = median.zip(heard.last().copied());
                    let now = reads(cx, stands(2))?;
                    check(
                        beside(&now).is_some() && beside(&now) == beside(&found),
                        format!("{state}/{name}: beside the bit {now} for {found}"),
                    )?;
                    keep(
                        cx,
                        asks,
                        &format!("start-level/{state}/{name}"),
                        &serde_json::json!({ "heard": heard.len(), "median": median, "loudest": heard.last(), "least": heard.first() }),
                    );
                    if let (Some(_), Some((median, loudest)), Some(Some((was, most)))) =
                        (cleared, level, loud.get(place))
                    {
                        check(
                            median <= was.saturating_add(3) && loudest <= most.saturating_add(3),
                            format!(
                                "{state}/{name}: {median} and {loudest} dBm for {was} and {most}"
                            ),
                        )?;
                    }
                }
                told.insert(
                    name.to_owned(),
                    serde_json::json!({
                        "sent": sent, "to_ap": to_ap, "to_asked": to_asked, "lasted": lasted, "busy": busy, "ear": ear,
                        "taken": now[0].wrapping_sub(was[0]) & 0xffff,
                    }),
                );
                let before = ground.get(place).copied().unwrap_or(u32::MAX);
                let extra = cleared.is_some() && busy > before.saturating_add(60_000);
                tries += 1;
                if !extra || tries == 2 {
                    check(
                        !extra,
                        format!("{state}/{name}: more on the air than was asked"),
                    )?;
                    if let (None, Some(ground)) = (cleared, ground.get_mut(place)) {
                        *ground = busy;
                        if let Some(loud) = loud.get_mut(place) {
                            *loud = level;
                        }
                    }
                    break;
                }
            }
        }
        let back = match cleared {
            Some(number) => Some(reads(cx, start_bit(number, true))?),
            None => None,
        };
        keep(
            cx,
            asks,
            &format!("start/{state}"),
            &serde_json::json!({ "turned": turned, "back": back, "rows": told }),
        );
        check(
            went_up > 0,
            format!("{state}: nothing of its own was acknowledged"),
        )?;
    }
    crate::he::weaker_by(cx, asks, 0)?;
    match whole_run.take() {
        Some(listening) => ear::heard(listening).map(|_| ()),
        None => Ok(()),
    }
}

/// The number of the first frame of the chain that was started or ended last.
fn last_number(cx: &mut Cx<'_>) -> Result<u16, Failure> {
    let [asks, _] = STATIONS;
    let watched = |told| match told {
        oer_hil_services_wifi_port::ChannelWatched::Watched(windows) => Ok(windows),
        other => Err(Failure::Fail(format!("{other:?}"))),
    };
    let now = watched(cx.device(asks)?.call(
        WatchChannel {
            micros: asked(6, 0),
        },
        STEP,
    )?)?;
    let steps = now[13].lasted.wrapping_sub(1) & 31;
    let page = asked(4, steps / 2);
    let told = watched(cx.device(asks)?.call(WatchChannel { micros: page }, STEP)?)?;
    let at = if steps & 1 == 0 { 1 } else { 9 };
    Ok((told[at].lasted >> 4) as u16)
}

/// MEASURE (tasks/763, H2): what color the answers to Triggers carry as the MAC's word of the color changes in a standing
/// association: another one, its enable clear over zero as the vendor writes it, and clear over the number.
fn colored_answers(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let [asks, speaks] = STATIONS;
    let (ap, _) = crate::he::joined(cx, Protection::Open, Reserves::Nothing)?;
    let ap = ap.octets();
    start(cx, speaks)?;
    let link = Join {
        at: 0,
        peer: Cycle::AP,
        protection: Protection::Open,
        traffic: Traffic::Qos,
        reserves: Reserves::Nothing,
    };
    join(cx, speaks, link)?;
    count(cx, Some(Cycle::AID))?;
    for (name, word) in [
        ("as-installed", None),
        ("as-the-product", Some(1 << 7 | 1 << 6 | 37)),
        ("another", Some(1 << 7 | 1 << 6 | 6)),
        ("disabled-over-zero", Some(1 << 7)),
        ("disabled-over-the-number", Some(1 << 7 | 6)),
        ("interface-one", Some(1 << 8 | 9)),
    ] {
        let wrote = match word {
            Some(word) => reads(cx, asked(7, word))?,
            None => serde_json::Value::Null,
        };
        let listening = ear::the_laptop_listens(cx, &format!("colored-{name}.pcap"), CHANNEL)?;
        let laptop = the_laptop_reads_the_answers_to(ap);
        let triggers = Raw::Asks {
            ap,
            kind: 0,
            length: ROOMY,
            mcs: 0,
            limit: 1,
            prefers: 0,
            after_millis: 4,
        };
        let probe = Probe {
            frames: 0,
            measure: Some(Measure::Uplink(triggers, None, 50)),
        };
        let went = format!("{:?}", cx.device(speaks)?.call(probe, STEP)?);
        ear::heard(listening).map(|_| ())?;
        let counts = count(cx, None)?;
        let told =
            serde_json::json!({ "laptop": laptop, "wrote": wrote, "went": went, "counts": counts });
        keep(cx, asks, &format!("colored/{name}"), &told);
    }
    Ok(())
}
