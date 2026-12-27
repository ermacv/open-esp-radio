//! The sender's streams through the data plane: singles and
//! aggregates of HT and HE under a Block Ack agreement the receiver's MAC
//! holds, each stream's ends counted by the sender, its frames by the
//! receiver, the starts of the BlockAcks' windows held against the
//! receiver's scoreboard, and HE's rate and colour read in the HE-SIG-A the
//! receiver captured.

use std::time::Duration;

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    Agreed, Agreement, AgreementEntry, AmpduAir, AskRecord, BlockAckSeen, Carried, Category,
    Disturb, EntryIs, Guard, HeAir, HeGuard, HtAir, Rate, Record, RecordTold, RtsThreshold,
    SingleAir, Spacing, Stream, StreamBss, StreamCipher, StreamEnded, StreamPpdu, StreamUnits,
    Streamed, UnitAir, UnitFormat, Width, Window, Windowed,
};

use crate::figures::mac;
use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{Addresses, RECEIVER, SENDER, STEP, keep, within};

/// The window of every agreement, the sender's and the receiver's.
const WINDOW: u8 = 64;
/// The most frames the sender's port aggregates: its buffers.
const MOST: u8 = 8;
/// The most frames a sender built with `buffers-64` aggregates.
const MOST_OF_64: u8 = 64;
/// The receiver's window, which outlasts its lead and every stream: the longest, 200
/// frames of 1 500 octets at 65 Mb/s, is on the air about 40 ms, and one
/// whose every answer is lost ends by its attempts.
const WINDOW_MS: u32 = 700;
/// How long the receiver's window is open before the stream is asked: two
/// boards take two requests in no order of their own, and a receiver whose
/// window opens after the stream's first 56 frames has no buffer left for
/// the next, which go unanswered.
const LEAD: Duration = Duration::from_millis(100);
/// The sequence numbers' space.
const SEQUENCES: u16 = 4_096;
/// The payload whose open MPDU is 100 octets: a QoS header of 26 and
/// LLC/SNAP's 8 before it.
const OF_100: u16 = 66;

/// One stream and the most frames its aggregates go with.
pub(crate) struct Row {
    name: &'static str,
    pub(crate) stream: Stream,
    largest: u8,
}

/// `frames` MSDUs of `length` octets in best effort from sequence number
/// zero, open and undisturbed.
const fn stream(frames: u16, length: u16, ppdu: StreamPpdu) -> Stream {
    Stream {
        frames,
        length,
        start: 0,
        category: Category::BestEffort,
        cipher: StreamCipher::Open,
        ppdu,
        bss: StreamBss {
            color: 0,
            threshold: RtsThreshold::Off,
        },
        disturb: Disturb::Nothing,
    }
}

/// Aggregates for a recipient of `spacing` at MCS `mcs`.
const fn aggregates(spacing: Spacing, mcs: u8, guard: Guard, width: Width) -> StreamPpdu {
    StreamPpdu::Aggregates {
        window: WINDOW,
        spacing,
        rate: AmpduAir::Ht(HtAir { mcs, guard, width }),
    }
}

/// HE's rate of `mcs` with the 2x HE-LTF and 0.8 us, in BCC: the first of
/// its forms.
const fn he(mcs: u8) -> HeAir {
    HeAir {
        mcs,
        guard: HeGuard::Ltf2xNs800,
    }
}

/// HE aggregates for a recipient of `spacing` at `rate`.
const fn he_aggregates(spacing: Spacing, rate: HeAir) -> StreamPpdu {
    StreamPpdu::Aggregates {
        window: WINDOW,
        spacing,
        rate: AmpduAir::He(rate),
    }
}

/// The loads of the linked chain's runs of 2026-12-21 (evidence/701): 64
/// MPDUs of 100 octets as singles at 6 Mb/s and in aggregates at MCS 0, one
/// withdrawn and one kept.
pub(crate) fn loads(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let disturbed = |ppdu| Stream {
        disturb: Disturb::WithdrawAndKeep,
        ..stream(64, OF_100, ppdu)
    };
    rows(
        cx,
        "stream-loads",
        &[
            Row {
                name: "singles",
                stream: disturbed(StreamPpdu::Singles {
                    rate: SingleAir::Legacy(Rate::Ofdm6M),
                }),
                largest: 0,
            },
            Row {
                name: "aggregates",
                stream: disturbed(aggregates(
                    Spacing::NoRestriction,
                    0,
                    Guard::Long,
                    Width::Mhz20,
                )),
                largest: MOST,
            },
        ],
    )
}

/// A stream of 160 MSDUs of one octet at HT.
const fn of_one_octet(name: &'static str, spacing: Spacing, rate: HtAir) -> Row {
    Row {
        name,
        stream: stream(
            160,
            1,
            aggregates(spacing, rate.mcs, rate.guard, rate.width),
        ),
        largest: MOST,
    }
}

/// `mcs` with `guard` and `width`.
const fn ht(mcs: u8, guard: Guard, width: Width) -> HtAir {
    HtAir { mcs, guard, width }
}

/// MSDUs of one octet at 20 MHz: for a recipient without a minimum spacing
/// and for one of 16 us, at the slowest rate and at the fastest.
pub(crate) const SHORT: [Row; 3] = [
    of_one_octet(
        "mcs7-short-none",
        Spacing::NoRestriction,
        ht(7, Guard::Short, Width::Mhz20),
    ),
    of_one_octet(
        "mcs0-long-16us",
        Spacing::Us16,
        ht(0, Guard::Long, Width::Mhz20),
    ),
    of_one_octet(
        "mcs7-short-16us",
        Spacing::Us16,
        ht(7, Guard::Short, Width::Mhz20),
    ),
];

/// The same at 40 MHz's fastest rates, on boards built for it.
pub(crate) const SHORT_HT40: [Row; 3] = [
    of_one_octet(
        "mcs7-short-none",
        Spacing::NoRestriction,
        ht(7, Guard::Short, Width::Mhz40),
    ),
    of_one_octet(
        "mcs7-long-16us",
        Spacing::Us16,
        ht(7, Guard::Long, Width::Mhz40),
    ),
    of_one_octet(
        "mcs7-short-16us",
        Spacing::Us16,
        ht(7, Guard::Short, Width::Mhz40),
    ),
];

pub(crate) fn short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(cx, "stream-short", &SHORT)
}

pub(crate) fn short_ht40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(cx, "stream-short-ht40", &SHORT_HT40)
}

/// Full frames at MCS 3 in video, whose TXOP of 3 008 us holds six of them
/// with their answer (2 888 us of the PPDU of 9 262 octets, SIFS, the
/// BlockAck's 68 us at 6 Mb/s; a seventh would last 3 364 us), in voice,
/// whose 1 504 us hold two (994 us; a third would last 1 470 us), and in
/// best effort, which has no limit.
pub(crate) fn txop(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let full = stream(
        64,
        1_500,
        aggregates(Spacing::NoRestriction, 3, Guard::Long, Width::Mhz20),
    );
    rows(
        cx,
        "stream-txop",
        &[
            Row {
                name: "best-effort",
                stream: full,
                largest: MOST,
            },
            Row {
                name: "video",
                stream: Stream {
                    category: Category::Video,
                    ..full
                },
                largest: 6,
            },
            Row {
                name: "voice",
                stream: Stream {
                    category: Category::Voice,
                    ..full
                },
                largest: 2,
            },
        ],
    )
}

/// 160 frames from sequence number 4 000: the window passes 4 095.
pub(crate) fn wrap(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(
        cx,
        "stream-wrap",
        &[Row {
            name: "wrap",
            stream: Stream {
                start: 4_000,
                ..stream(
                    160,
                    OF_100,
                    aggregates(Spacing::NoRestriction, 7, Guard::Long, Width::Mhz20),
                )
            },
            largest: MOST,
        }],
    )
}

/// The receive agreements that a station of ours has, one in each entry of the ordinary bank.
/// The vendor's station has four.
const ENTRIES: u8 = 8;

/// A stream under an agreement in each entry of the receiver's bank, that one alone; then streams of
/// three TIDs with all eight entries live, one a TID, laid two ways, so that the TID of each stream
/// lies in another entry: the seven beside it stay as they were opened.
pub(crate) fn entries(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ppdu = aggregates(Spacing::NoRestriction, 7, Guard::Long, Width::Mhz20);
    let of = |category| Stream {
        category,
        // The window passes the last number, as in `stream-wrap`.
        start: 4_000,
        ..stream(160, OF_100, ppdu)
    };
    brought_up(cx)?;
    let mut failed = Vec::new();
    for entry in 0..ENTRIES {
        let name = format!("alone-in-{entry}");
        failed.extend(under(cx, &name, of(Category::BestEffort), entry)?);
    }
    for shift in [1, 5] {
        let place = |tid: u8| tid.wrapping_add(shift) & const { ENTRIES - 1 };
        for category in [Category::BestEffort, Category::Video, Category::Voice] {
            let stream = of(category);
            let name = format!("eight-shifted-{shift}-tid-{}", category.tid());
            let mut beside = Vec::new();
            for tid in (0..ENTRIES).filter(|tid| *tid != category.tid()) {
                let entry = place(tid);
                let opened = agreement(
                    cx,
                    Agreement::Open {
                        entry,
                        tid,
                        // Another start for each: none is the stream's.
                        start: u16::from(tid).saturating_mul(100).saturating_add(1_000),
                        window: WINDOW,
                    },
                )?;
                beside.push((entry, opened));
            }
            failed.extend(under(cx, &name, stream, place(category.tid()))?);
            for (entry, opened) in beside {
                let closed = agreement(cx, Agreement::Close { entry })?;
                if closed != opened {
                    failed.push(format!(
                        "{name}: entry {entry} beside it was {opened:?} and is {closed:?}"
                    ));
                }
            }
        }
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// `stream` under an agreement in `entry`, kept as `name`: why it failed.
fn under(cx: &mut Cx<'_>, name: &str, stream: Stream, entry: u8) -> Result<Vec<String>, Failure> {
    let row = Row {
        name: "entries",
        stream,
        largest: MOST,
    };
    let (sent, received) = run_under(cx, &stream, stream.start, entry)?;
    told(
        cx,
        &format!("stream-entries/{name}"),
        &row,
        &sent,
        &received,
    );
    Ok(verdict(&row, &sent, &received)
        .into_iter()
        .map(|reason| format!("{name}: {reason}"))
        .collect())
}

/// How many frames each stream of [`by_request`] has: fewer than a BlockAck's bits.
const OF_A_RECORD: u16 = 32;

/// What a BlockAckReq does to the recipient's record in the MAC, which no software writes meanwhile:
/// in the station's bank and in the access point's.
///
/// A stream fills the record from 100. A request from 100 reads it; one from 300 moves the window past
/// it, as a peer does that gives frames up; one from 100 again asks what is left of the old record. Then
/// a stream from 300 is to be answered as the first was. What the standard says of each is
/// 10.25.6.3, c), and 10.25.6.5 of IEEE Std 802.11-2024.
pub(crate) fn by_request(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ppdu = aggregates(Spacing::NoRestriction, 7, Guard::Long, Width::Mhz20);
    let of = |start| Stream {
        start,
        ..stream(OF_A_RECORD, OF_100, ppdu)
    };
    let Addresses { receiver, .. } = brought_up(cx)?;
    // The access point's address: the station's with its local bit turned.
    let [first, rest @ ..] = receiver;
    let mut as_access_point = [first ^ 2, 0, 0, 0, 0, 0];
    for (place, octet) in as_access_point.iter_mut().skip(1).zip(rest) {
        *place = octet;
    }
    let (entry, tid, start, window) = (0, Category::BestEffort.tid(), 100, WINDOW);
    let banks = [
        (
            "station",
            receiver,
            Agreement::Open {
                entry,
                tid,
                start,
                window,
            },
            Agreement::Close { entry },
        ),
        (
            "access-point",
            as_access_point,
            Agreement::OpenAsAccessPoint {
                address: as_access_point,
                entry,
                tid,
                start,
                window,
            },
            Agreement::CloseAsAccessPoint { entry },
        ),
    ];
    let whole = const { (1_u64 << OF_A_RECORD) - 1 };
    let mut failed = Vec::new();
    for (bank, address, open, close) in banks {
        target(cx, address)?;
        let opened = cx.device(RECEIVER)?.call(open, STEP)?;
        let asks = |cx: &mut Cx<'_>, start: u16| -> Result<RecordTold, Failure> {
            cx.device(SENDER)?.call(AskRecord { tid, start }, STEP)
        };
        let empty = asks(cx, 100)?;
        let first = beside_a_window(cx, of(100))?;
        let filled = asks(cx, 100)?;
        let moved = asks(cx, 300)?;
        let behind = asks(cx, 100)?;
        let second = beside_a_window(cx, of(300))?;
        let refilled = asks(cx, 300)?;
        let closed = cx.device(RECEIVER)?.call(close, STEP)?;
        let after = asks(cx, 300)?;
        keep(
            cx,
            SENDER,
            &format!("window-by-request/{bank}"),
            &serde_json::json!({
                "opened": opened,
                "empty": empty,
                "first": first,
                "filled": filled,
                "moved": moved,
                "behind": behind,
                "second": second,
                "refilled": refilled,
                "closed": closed,
                "after": after,
            }),
        );
        let told = |start, bitmap| RecordTold::Told { start, bitmap };
        let expected = [
            ("empty", empty, told(100, 0)),
            ("filled", filled, told(100, whole)),
            ("moved", moved, told(300, 0)),
            ("refilled", refilled, told(300, whole)),
        ];
        failed.extend(
            expected
                .into_iter()
                .filter(|(_, got, expected)| got != expected)
                .map(|(at, got, expected)| format!("{bank}: {at}: {got:?}, not {expected:?}")),
        );
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// `stream` sent while a window of the receiver takes its units.
fn beside_a_window(cx: &mut Cx<'_>, stream: Stream) -> Result<Streamed, Failure> {
    let opened = cx.device(RECEIVER)?.post(Window {
        millis: WINDOW_MS,
        record: Record::Counts,
    })?;
    std::thread::sleep(LEAD);
    let sent = cx.device(SENDER)?.call(stream, within(WINDOW_MS))?;
    match cx.device(RECEIVER)?.wait(opened, within(WINDOW_MS))? {
        Windowed::Counted { .. } => Ok(sent),
        windowed => Err(Failure::Fail(format!("receiver: window: {windowed:?}"))),
    }
}

/// Full frames open and protected: the cycles of the plane's intake, which
/// copies the payload, and of its publication are records.
pub(crate) fn copy(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let open = stream(
        200,
        1_500,
        aggregates(Spacing::Us16, 7, Guard::Long, Width::Mhz20),
    );
    rows(
        cx,
        "stream-copy",
        &[
            Row {
                name: "open",
                stream: open,
                largest: MOST,
            },
            Row {
                name: "protected",
                stream: Stream {
                    cipher: StreamCipher::Ccmp128,
                    ..open
                },
                largest: MOST,
            },
        ],
    )
}

/// Singles of 100 octets in HE SU PPDUs at MCS 0: whether a board receives
/// one from the other at all, with no HE association between them.
pub(crate) fn he_singles(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, mcs| Row {
        name,
        stream: stream(
            64,
            OF_100,
            StreamPpdu::Singles {
                rate: SingleAir::He(he(mcs)),
            },
        ),
        largest: 0,
    };
    rows(cx, "stream-he-singles", &[row("mcs0", 0), row("mcs9", 9)])
}

/// HE aggregates of MSDUs of one octet and of 1 500, at the slowest rate and
/// at the fastest, for a recipient without a minimum spacing and for one of
/// 16 us. Of the full ones three fill the PPDU's 5.484 ms at MCS 0 (4 377
/// us; a fourth would last 5 819 us).
pub(crate) fn he_aggregated(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, frames, length, spacing, mcs, largest| Row {
        name,
        stream: stream(frames, length, he_aggregates(spacing, he(mcs))),
        largest,
    };
    let (none, us16) = (Spacing::NoRestriction, Spacing::Us16);
    rows(
        cx,
        "stream-he",
        &[
            row("mcs0-short-none", 160, 1, none, 0, MOST),
            row("mcs0-short-16us", 160, 1, us16, 0, MOST),
            row("mcs9-short-none", 160, 1, none, 9, MOST),
            row("mcs9-short-16us", 160, 1, us16, 9, MOST),
            row("mcs0-full-none", 48, 1_500, none, 0, 3),
            row("mcs9-full-16us", 160, 1_500, us16, 9, MOST),
        ],
    )
}

/// The same protected: the MIC inside an HE aggregate and in an S-MPDU.
pub(crate) fn he_protected(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, length, ppdu, largest| Row {
        name,
        stream: Stream {
            cipher: StreamCipher::Ccmp128,
            ..stream(160, length, ppdu)
        },
        largest,
    };
    rows(
        cx,
        "stream-he-protected",
        &[
            row(
                "singles",
                OF_100,
                StreamPpdu::Singles {
                    rate: SingleAir::He(he(0)),
                },
                0,
            ),
            row(
                "short",
                1,
                he_aggregates(Spacing::NoRestriction, he(0)),
                MOST,
            ),
            row("full", 1_500, he_aggregates(Spacing::Us16, he(9)), MOST),
        ],
    )
}

/// The fields of HE-SIG-A: the guard intervals with their HE-LTF the
/// receiver takes and a BSS colour, each read in what it captured.
pub(crate) fn he_fields(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, guard, color| Row {
        name,
        stream: Stream {
            bss: StreamBss {
                color,
                threshold: RtsThreshold::Off,
            },
            ..stream(
                160,
                OF_100,
                he_aggregates(Spacing::NoRestriction, HeAir { guard, ..he(4) }),
            )
        },
        largest: MOST,
    };
    use HeGuard::{Ltf2xNs800, Ltf2xNs1600, Ltf4xNs3200};
    rows(
        cx,
        "stream-he-fields",
        &[
            row("ltf2-800ns", Ltf2xNs800, 0),
            row("ltf2-1600ns", Ltf2xNs1600, 0),
            row("ltf4-3200ns", Ltf4xNs3200, 0),
            row("color-37", Ltf2xNs800, 37),
        ],
    )
}

/// A BSS whose TXOP Duration RTS Threshold protects every HE PPDU: singles
/// and aggregates, the receiver's MAC counting the RTS it answered.
pub(crate) fn he_rts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, ppdu, largest| Row {
        name,
        stream: Stream {
            bss: StreamBss {
                color: 0,
                threshold: RtsThreshold::Every,
            },
            ..stream(64, OF_100, ppdu)
        },
        largest,
    };
    rows(
        cx,
        "stream-he-rts",
        &[
            row(
                "singles",
                StreamPpdu::Singles {
                    rate: SingleAir::He(he(3)),
                },
                0,
            ),
            row(
                "aggregates",
                he_aggregates(Spacing::NoRestriction, he(3)),
                MOST,
            ),
        ],
    )
}

/// HE's bounds of time: at MCS 0 eight MSDUs of 664 octets, a PSDU of 5 662
/// and a PPDU of 5 342 us, past the 3.5 ms the vendor stops at and within
/// the PHY's 5.484 ms; and full frames at MCS 3 in video, whose TXOP holds
/// seven (2 582 us), and in voice, whose TXOP holds three (1 154 us).
pub(crate) fn he_time(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let full = stream(64, 1_500, he_aggregates(Spacing::NoRestriction, he(3)));
    rows(
        cx,
        "stream-he-time",
        &[
            Row {
                name: "mcs0-5342us",
                stream: stream(64, 664, he_aggregates(Spacing::NoRestriction, he(0))),
                largest: MOST,
            },
            Row {
                name: "video",
                stream: Stream {
                    category: Category::Video,
                    ..full
                },
                largest: 7,
            },
            Row {
                name: "voice",
                stream: Stream {
                    category: Category::Voice,
                    ..full
                },
                largest: 3,
            },
        ],
    )
}

/// MEASURE: the four ways a frame goes, at the rates of the measurement.
const WAYS: [(&str, StreamPpdu, u8); 4] = [
    (
        "legacy",
        StreamPpdu::Singles {
            rate: SingleAir::Legacy(Rate::Ofdm6M),
        },
        0,
    ),
    (
        "he",
        StreamPpdu::Singles {
            rate: SingleAir::He(he(0)),
        },
        0,
    ),
    (
        "ht-aggregates",
        aggregates(Spacing::NoRestriction, 3, Guard::Long, Width::Mhz20),
        MOST,
    ),
    (
        "he-aggregates",
        he_aggregates(Spacing::NoRestriction, he(3)),
        MOST,
    ),
];

/// MEASURE: a way of [`undisabled`]: its name, how its frames go, the frames of an answered stream and
/// of an unanswered one (none where the way has none), and the longest aggregate wanted.
struct Way {
    name: &'static str,
    stream: Stream,
    unanswered: u16,
    largest: core::ops::RangeInclusive<u8>,
}

/// MEASURE: the first run's.
pub(crate) fn without_disable(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ways = WAYS.map(|(name, ppdu, largest)| Way {
        name,
        stream: stream(if largest == 0 { 100 } else { 160 }, 1_000, ppdu),
        unanswered: if largest == 0 { 30 } else { 160 },
        largest: largest..=largest,
    });
    undisabled(cx, "without-disable", &ways)
}

/// MEASURE: two queues, protected chains, an RTS ahead.
pub(crate) fn without_disable_2(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ht = aggregates(Spacing::NoRestriction, 3, Guard::Long, Width::Mhz20);
    let he_chain = he_aggregates(Spacing::NoRestriction, he(3));
    let single = StreamPpdu::Singles {
        rate: SingleAir::He(he(0)),
    };
    let protected = |stream| Stream {
        cipher: StreamCipher::Ccmp128,
        ..stream
    };
    let ahead = |stream: Stream| Stream {
        bss: StreamBss {
            threshold: RtsThreshold::Every,
            ..stream.bss
        },
        ..stream
    };
    let two = |stream| Stream {
        disturb: Disturb::TwoQueues,
        ..stream
    };
    let way = |name, stream, unanswered, largest| Way {
        name,
        stream,
        unanswered,
        largest,
    };
    let ways = [
        way("two-ht", two(stream(160, 500, ht)), 0, 3..=4),
        way("two-he", two(stream(160, 500, he_chain)), 0, 3..=4),
        way(
            "ht-protected",
            protected(stream(160, 1_000, ht)),
            160,
            MOST..=MOST,
        ),
        way(
            "he-protected",
            protected(stream(160, 1_000, he_chain)),
            160,
            MOST..=MOST,
        ),
        way(
            "he-single-protected",
            protected(stream(100, 1_000, single)),
            30,
            0..=0,
        ),
        way(
            "he-single-rts",
            ahead(stream(100, 1_000, single)),
            30,
            0..=0,
        ),
        way(
            "he-rts",
            ahead(stream(160, 1_000, he_chain)),
            160,
            MOST..=MOST,
        ),
    ];
    undisabled(cx, "without-disable-2", &ways)
}

/// MEASURE: aggregates at 40 MHz.
pub(crate) fn without_disable_ht40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let ht40 = aggregates(Spacing::NoRestriction, 3, Guard::Long, Width::Mhz40);
    let way = Way {
        name: "ht40",
        stream: stream(160, 1_000, ht40),
        unanswered: 160,
        largest: MOST..=MOST,
    };
    undisabled(cx, "without-disable-ht40", &[way])
}

/// MEASURE: aggregates longer than eight, of a sender built with `buffers-64`.
pub(crate) fn without_disable_64(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let long = aggregates(Spacing::NoRestriction, 7, Guard::Long, Width::Mhz20);
    let way = Way {
        name: "of-64",
        stream: stream(320, OF_100, long),
        unanswered: 128,
        largest: 9..=MOST_OF_64,
    };
    undisabled(cx, "without-disable-64", &[way])
}

/// MEASURE: chains whose queue nobody disables behind their completion, answered and not: what
/// the MAC leaves of ENABLE and VALID, and whether it touches the chain again.
fn undisabled(cx: &mut Cx<'_>, case: &str, ways: &[Way]) -> Result<(), Failure> {
    brought_up(cx)?;
    let mut failed = Vec::new();
    let mut before = (0_u32, 0_u32, 0_u32);
    for turn in 0..5 {
        for way in ways {
            for (told_name, frames) in [
                ("answered", way.stream.frames),
                ("unanswered", way.unanswered),
            ] {
                if frames == 0 {
                    continue;
                }
                let name = way.name;
                let two = way.stream.disturb == Disturb::TwoQueues;
                let protected = way.stream.cipher == StreamCipher::Ccmp128;
                let stream = Stream {
                    frames,
                    disturb: if told_name == "unanswered" {
                        Disturb::NoAnswer
                    } else {
                        way.stream.disturb
                    },
                    ..way.stream
                };
                if two {
                    let _opened = agreement(
                        cx,
                        Agreement::Open {
                            entry: 1,
                            tid: Category::Voice.tid(),
                            start: stream.start,
                            window: WINDOW,
                        },
                    )?;
                }
                let (sent, received) = run(cx, &stream)?;
                if two {
                    let _closed = agreement(cx, Agreement::Close { entry: 1 })?;
                }
                let tally = &sent.tally;
                let ends = tally.ends.wrapping_sub(before.0);
                let enable = tally.enable_stood.wrapping_sub(before.1);
                let valid = tally.valid_stood.wrapping_sub(before.2);
                before = (tally.ends, tally.enable_stood, tally.valid_stood);
                let units = &received.stream;
                let chains = u32::from(tally.singles) + u32::from(tally.aggregates);
                let transmitted = u32::from(tally.transmitted);
                let mut reasons = Vec::new();
                let mut unless = |holds: bool, reason: String| {
                    if !holds {
                        reasons.push(reason);
                    }
                };
                unless(
                    sent.ended == StreamEnded::Sent,
                    format!("sender: {:?}", sent.ended),
                );
                unless(
                    ends + if two { u32::from(tally.other) } else { 0 } == chains
                        && u32::from(tally.watched) == chains,
                    format!(
                        "{ends} ends read and {} watched of {chains} chains",
                        tally.watched
                    ),
                );
                unless(
                    enable == 0 && valid == 0,
                    format!("ENABLE stood {enable} times and VALID {valid} of {ends}"),
                );
                unless(
                    tally.changed == 0 && tally.risen == 0 && tally.patterned != 0,
                    format!(
                        "{} of {} octets changed, {} looks risen",
                        tally.changed, tally.patterned, tally.risen
                    ),
                );
                // The receiver holds no key: a protected frame is answered and not given.
                if !protected {
                    unless(
                        units.mismatched == 0
                            && units.protected == 0
                            && units.frames <= transmitted,
                        format!("{units:?} of {transmitted} sent"),
                    );
                    unless(
                        units.frames * 10 >= transmitted * 9,
                        format!("{} heard of {transmitted}", units.frames),
                    );
                }
                unless(
                    (two || tally.other == 0) && tally.raised == 0 && received.indications == 0,
                    format!(
                        "{} other ends, {} and {} anomalies",
                        tally.other, tally.raised, received.indications
                    ),
                );
                unless(
                    way.largest.contains(&tally.largest),
                    format!("the longest {}", tally.largest),
                );
                if two {
                    unless(
                        tally.with_other != 0,
                        "no end beside a chain out".to_owned(),
                    );
                }
                if way.stream.bss.threshold == RtsThreshold::Every {
                    unless(
                        u32::from(received.rts) * 10 >= chains * 9,
                        format!("{} RTS answered of {chains} chains", received.rts),
                    );
                }
                if told_name == "unanswered" {
                    unless(
                        tally.acknowledged == 0 && u32::from(tally.unanswered) == chains,
                        format!(
                            "{} acknowledged, {} of {chains} unanswered",
                            tally.acknowledged, tally.unanswered
                        ),
                    );
                } else {
                    unless(
                        tally.acknowledged * 10 >= frames * 9,
                        format!("{} acknowledged of {frames}", tally.acknowledged),
                    );
                }
                keep(
                    cx,
                    SENDER,
                    &format!("{case}/{turn}-{name}-{told_name}"),
                    &serde_json::json!({
                        "stream": stream, "sent": sent, "received": received,
                        "ends": ends, "enable_stood": enable, "valid_stood": valid,
                        "failed": reasons,
                    }),
                );
                failed.extend(
                    reasons
                        .into_iter()
                        .map(|reason| format!("{turn} {name} {told_name}: {reason}")),
                );
            }
        }
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// MEASURE: an RTS ahead of each chain, to an address that nobody has: every end is a CTS timeout.
pub(crate) fn without_disable_cts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    const NOBODY: [u8; 6] = [0x02, 0x6f, 0x65, 0x72, 0x00, 0x02];
    brought_up(cx)?;
    target(cx, NOBODY)?;
    let mut failed = Vec::new();
    let mut before = (0_u32, 0_u32, 0_u32);
    let single = StreamPpdu::Singles {
        rate: SingleAir::He(he(0)),
    };
    for turn in 0..5 {
        for (name, ppdu, frames) in [
            ("he-single", single, 30),
            (
                "he-aggregates",
                he_aggregates(Spacing::NoRestriction, he(3)),
                80,
            ),
        ] {
            let row = stream(frames, 1_000, ppdu);
            let row = Stream {
                bss: StreamBss {
                    threshold: RtsThreshold::Every,
                    ..row.bss
                },
                ..row
            };
            let (sent, received) = run(cx, &row)?;
            let tally = &sent.tally;
            let ends = tally.ends.wrapping_sub(before.0);
            let enable = tally.enable_stood.wrapping_sub(before.1);
            let valid = tally.valid_stood.wrapping_sub(before.2);
            before = (tally.ends, tally.enable_stood, tally.valid_stood);
            let chains = u32::from(tally.singles) + u32::from(tally.aggregates);
            let holds = sent.ended == StreamEnded::Sent
                && chains != 0
                && ends == chains
                && u32::from(tally.watched) == chains
                && u32::from(tally.other) == chains
                && (enable, valid) == (0, 0)
                && (tally.changed, tally.risen) == (0, 0)
                && tally.patterned != 0
                && tally.acknowledged == 0
                && tally.raised == 0
                && received.stream.frames == 0
                && received.indications == 0;
            keep(
                cx,
                SENDER,
                &format!("without-disable-cts/{turn}-{name}"),
                &serde_json::json!({
                    "stream": row, "sent": sent, "received": received,
                    "ends": ends, "enable_stood": enable, "valid_stood": valid,
                    "failed": if holds { vec![] } else { vec!["otherwise"] },
                }),
            );
            if !holds {
                failed.push(format!(
                    "{turn} {name}: {enable} {valid} {ends} {tally:?} {} heard",
                    received.stream.frames
                ));
            }
        }
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// MEASURE: singles of each constellation's first MCS beside an association with other paddings.
pub(crate) fn he_constellations(cx: &mut Cx<'_>, when: &str) -> Result<Vec<String>, Failure> {
    let mut failed = Vec::new();
    for mcs in [0, 1, 3, 5, 8] {
        let ppdu = StreamPpdu::Singles {
            rate: SingleAir::He(he(mcs)),
        };
        let stream = stream(64, OF_100, ppdu);
        let (sent, received) = run(cx, &stream)?;
        keep(
            cx,
            SENDER,
            &format!("paddings/{when}-mcs{mcs}"),
            &serde_json::json!({ "stream": stream, "sent": sent, "received": received }),
        );
        let tally = &sent.tally;
        if sent.ended != StreamEnded::Sent || tally.acknowledged < 58 || tally.raised != 0 {
            failed.push(format!("{when} mcs{mcs}: {:?} {tally:?}", sent.ended));
        }
    }
    Ok(failed)
}

/// MEASURE: the cycles of one ended chain's settlement, five streams of each way.
pub(crate) fn disable_cost(cx: &mut Cx<'_>) -> Result<(), Failure> {
    brought_up(cx)?;
    for turn in 0..5 {
        for (name, ppdu, _) in WAYS {
            let stream = stream(160, 1_000, ppdu);
            let (sent, received) = run(cx, &stream)?;
            keep(
                cx,
                SENDER,
                &format!("disable-cost/{turn}-{name}"),
                &serde_json::json!({ "stream": stream, "sent": sent, "received": received }),
            );
            if sent.ended != StreamEnded::Sent {
                return Err(Failure::Fail(format!("{name}: {:?}", sent.ended)));
            }
        }
    }
    stop_receiver(cx)
}

/// Aggregates of 64 MSDUs of one octet, from a sender built with as many
/// buffers: at MCS 0, 2 690 us each, so that the receiver has the time to
/// take what fills its ring.
pub(crate) fn he_count(cx: &mut Cx<'_>) -> Result<(), Failure> {
    rows(
        cx,
        "stream-he-count",
        &[Row {
            name: "short-64",
            stream: stream(640, 1, he_aggregates(Spacing::NoRestriction, he(0))),
            largest: MOST_OF_64,
        }],
    )
}

oer_portable_values_wire::bitfield! {
    /// HE-SIG-A1 of an HE SU PPDU, its first 26 bits, as the MAC captures
    /// it; what lies above them the capture leaves zero.
    ///
    /// SOURCE: `WIFI_MAC.HE_SU_SIGNAL_A1`, whose fields the transmitting MAC
    /// is given; `BLOB_LIBPP_DBG_DUMP_RX_PPDU`, which reads the captured
    /// word's bits 25:23 as the transmitted one's.
    struct HeSuSigA1[4] (little) {
        he_su, with_he_su: bool = 0..1;
        beam_change, with_beam_change: bool = 1..2;
        uplink, with_uplink: bool = 2..3;
        mcs, with_mcs: u8 = 3..7;
        dcm, with_dcm: bool = 7..8;
        color, with_color: u8 = 8..14;
        reserved, with_reserved: bool = 14..15;
        spatial_reuse, with_spatial_reuse: u8 = 15..19;
        bandwidth, with_bandwidth: u8 = 19..21;
        gi_ltf, with_gi_ltf: u8 = 21..23;
        nsts, with_nsts: u8 = 23..26;
    }
}

/// The HE-SIG-A1 a stream's HE PPDUs carry: an uplink HE SU PPDU of one
/// stream at 20 MHz without DCM or spatial reuse, at `rate`, in a BSS of
/// `color`. `None` for a value its field does not hold.
fn sig_a1(rate: HeAir, color: u8) -> Option<u32> {
    let signal = HeSuSigA1::from_bytes([0; 4])
        .with_he_su(true)
        .with_beam_change(true)
        .with_uplink(true)
        .with_reserved(true)
        .with_mcs(rate.mcs)
        .and_then(|signal| signal.with_color(color))
        .and_then(|signal| {
            signal.with_gi_ltf(match rate.guard {
                HeGuard::Ltf2xNs800 => 1,
                HeGuard::Ltf2xNs1600 => 2,
                HeGuard::Ltf4xNs3200 => 3,
            })
        });
    signal
        .ok()
        .map(|signal| u32::from_le_bytes(signal.to_bytes()))
}

/// How far ahead of a stream its agreement opens in [`behind`]: its numbers
/// lie behind the window (IEEE Std 802.11-2020, 10.25.6.3).
const AHEAD: u16 = 1_000;

/// Aggregates whose numbers lie behind their agreement's window, HT and HE:
/// a BlockAck names none of them, and says where they begin, so they go again from there; then
/// the agreement added again from the stream's first number, and the same stream.
pub(crate) fn behind(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let mut failed = Vec::new();
    for (name, ppdu) in [
        (
            "ht",
            aggregates(Spacing::NoRestriction, 0, Guard::Long, Width::Mhz20),
        ),
        ("he", he_aggregates(Spacing::NoRestriction, he(0))),
    ] {
        let row = Row {
            name,
            stream: stream(16, OF_100, ppdu),
            largest: MOST,
        };
        let (sent, received) = run_under(cx, &row.stream, AHEAD, 0)?;
        let reasons = numbered_again(&row, &sent);
        told(
            cx,
            &format!("stream-behind/{name}-behind"),
            &row,
            &sent,
            &received,
        );
        failed.extend(reasons.map(|reason| format!("{name}, behind: {reason}")));
        let (sent, received) = run(cx, &row.stream)?;
        let reasons = verdict(&row, &sent, &received);
        told(
            cx,
            &format!("stream-behind/{name}-again"),
            &row,
            &sent,
            &received,
        );
        failed.extend(
            reasons
                .into_iter()
                .map(|reason| format!("{name}, again: {reason}")),
        );
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// What a stream behind the window comes to, `None` when it is so: its first BlockAck names no
/// frame and says where the window begins; the frames take their numbers from there on, go again,
/// and each of them is acknowledged.
fn numbered_again(row: &Row, sent: &Streamed) -> Option<String> {
    let mut answers = sent.block_acks.iter();
    let first = answers.next().map(|first| (first.start, first.bitmap));
    let renumbered = answers.all(|answer| answer.head >= AHEAD && answer.bitmap != 0);
    let frames = row.stream.frames;
    (first != Some((AHEAD, 0)) || !renumbered || sent.tally.acknowledged != frames).then(|| {
        format!(
            "{} of {frames} acknowledged by {:?}",
            sent.tally.acknowledged, sent.block_acks
        )
    })
}

/// One stream's record.
fn told(cx: &mut Cx<'_>, name: &str, row: &Row, sent: &Streamed, received: &Received) {
    keep(
        cx,
        SENDER,
        name,
        &serde_json::json!({ "stream": row.stream, "sent": sent, "received": received }),
    );
}

/// What the port says of a frame's aggregate by its receive header, for the four
/// ways the sender's frames go.
pub(crate) fn carried(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let singles = |rate| StreamPpdu::Singles { rate };
    let mut failed = Vec::new();
    for (name, ppdu, largest) in [
        (
            "legacy-singles",
            singles(SingleAir::Legacy(Rate::Ofdm6M)),
            0,
        ),
        ("he-singles", singles(SingleAir::He(he(0))), 0),
        (
            "ht-aggregates",
            aggregates(Spacing::NoRestriction, 0, Guard::Long, Width::Mhz20),
            MOST,
        ),
        (
            "he-aggregates",
            he_aggregates(Spacing::NoRestriction, he(0)),
            MOST,
        ),
    ] {
        let row = Row {
            name,
            stream: stream(64, OF_100, ppdu),
            largest,
        };
        let (sent, received) = run(cx, &row.stream)?;
        told(
            cx,
            &format!("stream-carried/{name}"),
            &row,
            &sent,
            &received,
        );
        let mut reasons = verdict(&row, &sent, &received);
        reasons.extend(evidence(&row.stream, &received.stream));
        failed.extend(
            reasons
                .into_iter()
                .map(|reason| format!("{name}: {reason}")),
        );
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The port's evidence against how the stream went: every frame of an
/// aggregate told so, every single of HE as a sole MPDU, a legacy one as in no
/// aggregate. `None` when it is so.
fn evidence(stream: &Stream, units: &StreamUnits) -> Option<String> {
    let mut expected = Carried::default();
    *match stream.ppdu {
        StreamPpdu::Aggregates { .. } => &mut expected.ampdu,
        StreamPpdu::Singles {
            rate: SingleAir::He(_),
        } => &mut expected.sole,
        StreamPpdu::Singles {
            rate: SingleAir::Legacy(_),
        } => &mut expected.single,
    } = units.frames;
    (units.carried != expected).then(|| {
        format!(
            "{} frames told as {:?}, not {expected:?}",
            units.frames, units.carried
        )
    })
}

/// What the receiver told of a stream.
#[derive(serde::Serialize)]
pub(crate) struct Received {
    pub(crate) stream: StreamUnits,
    /// The RTS its MAC counted over the stream.
    rts: u16,
    /// The addressed frames its MAC refused for want of a buffer
    /// (`last_unmatched_error`): a record, which tells a receiver behind the
    /// air from a sender whose frames did not go.
    refused: u16,
    indications: u32,
    /// Its entry after the agreement's opening and before its removal;
    /// `None` for a stream of singles.
    entries: Option<(AgreementEntry, AgreementEntry)>,
}

/// Every row on one boot of both boards, each kept as a record; the case
/// fails with every row's reasons.
fn rows(cx: &mut Cx<'_>, case: &str, rows: &[Row]) -> Result<(), Failure> {
    brought_up(cx)?;
    let (_ran, failed) = each(cx, case, rows)?;
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// The addresses of the two boards, each on a boot of its own, the receiver the sender's target.
pub(crate) fn brought_up(cx: &mut Cx<'_>) -> Result<Addresses, Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    Ok(Addresses { receiver, sender })
}

/// What both boards told of one stream.
pub(crate) type Ran = (Streamed, Received);

/// Every row, each kept as a record of `case`: what the boards told of each, and the reasons
/// of those that failed.
pub(crate) fn each(
    cx: &mut Cx<'_>,
    case: &str,
    rows: &[Row],
) -> Result<(Vec<Ran>, Vec<String>), Failure> {
    let (mut ran, mut failed) = (Vec::new(), Vec::new());
    for row in rows {
        let (sent, received) = run(cx, &row.stream)?;
        let reasons = verdict(row, &sent, &received);
        keep(
            cx,
            SENDER,
            &format!("{case}/{}", row.name),
            &serde_json::json!({
                "stream": row.stream,
                "sent": sent,
                "received": received,
                "failed": reasons,
            }),
        );
        failed.extend(
            reasons
                .into_iter()
                .map(|reason| format!("{}: {reason}", row.name)),
        );
        ran.push((sent, received));
    }
    Ok((ran, failed))
}

/// `stream` sent through a window of the receiver, under an agreement when
/// it aggregates. The window opens first: outside one nothing takes the
/// receiver's units, and a stream fills its buffers.
fn run(cx: &mut Cx<'_>, stream: &Stream) -> Result<(Streamed, Received), Failure> {
    run_under(cx, stream, stream.start, 0)
}

/// [`run`], its agreement opened at `start` in the receiver's `entry`.
fn run_under(
    cx: &mut Cx<'_>,
    stream: &Stream,
    start: u16,
    entry: u8,
) -> Result<(Streamed, Received), Failure> {
    let opened = match stream.ppdu {
        StreamPpdu::Singles { .. } => None,
        StreamPpdu::Aggregates { window, .. } => Some(agreement(
            cx,
            Agreement::Open {
                entry,
                tid: stream.category.tid(),
                start,
                window,
            },
        )?),
    };
    let (before, _) = mac(cx)?;
    let opened_window = cx.device(RECEIVER)?.post(Window {
        millis: WINDOW_MS,
        record: Record::Counts,
    })?;
    std::thread::sleep(LEAD);
    let sent: Streamed = cx.device(SENDER)?.call(*stream, within(WINDOW_MS))?;
    let windowed = cx
        .device(RECEIVER)?
        .wait(opened_window, within(WINDOW_MS))?;
    let Windowed::Counted { counts, stream, .. } = windowed else {
        return Err(Failure::Fail(format!("receiver: window: {windowed:?}")));
    };
    let entries = match opened {
        None => None,
        Some(opened) => Some((opened, agreement(cx, Agreement::Close { entry })?)),
    };
    let (after, _) = mac(cx)?;
    Ok((
        sent,
        Received {
            stream,
            rts: after.rts_interrupt.wrapping_sub(before.rts_interrupt),
            refused: after
                .last_unmatched_error
                .wrapping_sub(before.last_unmatched_error),
            indications: counts.indications,
            entries,
        },
    ))
}

/// The receiver's entry, as `request` answers it.
fn agreement(cx: &mut Cx<'_>, request: Agreement) -> Result<AgreementEntry, Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        Agreed::Entry(entry) => Ok(entry),
        other @ (Agreed::Refused(_) | Agreed::AsAccessPoint) => {
            Err(Failure::Fail(format!("receiver: agreement: {other:?}")))
        }
    }
}

/// A row's verdict: every MSDU laid left the book in one of its ways, no
/// anomaly on either side and no end but an answer or its timeout; nine
/// tenths acknowledged; the aggregates as long as the row says; every
/// acknowledged open frame given by the receiver, octet by octet, and no
/// protected one: the receiver holds no key; an HE stream's frames all in HE
/// SU PPDUs of its rate and colour; an RTS ahead of every chain whose BSS
/// asks one; a BlockAck that names as many frames as the longest aggregate
/// has; and each BlockAck's window where the receiver's scoreboard has it.
fn verdict(row: &Row, sent: &Streamed, received: &Received) -> Vec<String> {
    let mut failed = Vec::new();
    let Row {
        stream, largest, ..
    } = row;
    let tally = &sent.tally;
    if sent.ended != StreamEnded::Sent {
        failed.push(format!("sender: {:?}", sent.ended));
    }
    let withdrawn = u16::from(stream.disturb == Disturb::WithdrawAndKeep);
    let settled = tally
        .acknowledged
        .saturating_add(tally.lost)
        .saturating_add(tally.withdrawn);
    if tally.laid != stream.frames || settled != tally.laid || tally.withdrawn != withdrawn {
        failed.push(format!(
            "{} MSDUs laid of {}: {} acknowledged, {} lost, {} withdrawn",
            tally.laid, stream.frames, tally.acknowledged, tally.lost, tally.withdrawn
        ));
    }
    if tally.acknowledged < stream.frames.saturating_mul(9) / 10 {
        failed.push(format!(
            "{} of {} acknowledged",
            tally.acknowledged, stream.frames
        ));
    }
    if tally.kept < withdrawn {
        failed.push("no frame kept".to_owned());
    }
    if tally.other != 0 || tally.raised != 0 || received.indications != 0 {
        failed.push(format!(
            "{} other ends, {} anomalies of the sender, {} of the receiver",
            tally.other, tally.raised, received.indications
        ));
    }
    if tally.largest != *largest {
        failed.push(format!(
            "the longest aggregate {} frames, not {largest}",
            tally.largest
        ));
    }
    let units = &received.stream;
    let given = match stream.cipher {
        StreamCipher::Open => {
            units.frames >= u32::from(tally.acknowledged) && units.retried >= u32::from(withdrawn)
        }
        StreamCipher::Ccmp128 => units.frames == 0,
    };
    if !given || units.mismatched != 0 || units.protected != 0 {
        failed.push(format!(
            "receiver: {units:?} of {} acknowledged",
            tally.acknowledged
        ));
    }
    let he = match stream.ppdu {
        StreamPpdu::Singles {
            rate: SingleAir::He(rate),
        }
        | StreamPpdu::Aggregates {
            rate: AmpduAir::He(rate),
            ..
        } => Some(rate),
        StreamPpdu::Singles { .. } | StreamPpdu::Aggregates { .. } => None,
    };
    if let (Some(rate), StreamCipher::Open) = (he, stream.cipher) {
        let expected = sig_a1(rate, stream.bss.color);
        let came = units.air.filter(|air| air.format == UnitFormat::HeSu);
        if came.map(|air: UnitAir| air.sig_a1) != expected || units.otherwise != 0 {
            failed.push(format!(
                "receiver: frames came as {:x?}, {} otherwise, not with the HE-SIG-A1 {expected:x?}",
                units.air, units.otherwise
            ));
        }
    }
    let chains = tally.singles.saturating_add(tally.aggregates);
    if he.is_some() && stream.bss.threshold == RtsThreshold::Every && received.rts < chains {
        failed.push(format!(
            "receiver: {} RTS ahead of {chains} chains",
            received.rts
        ));
    }
    if *largest != 0
        && !sent
            .block_acks
            .iter()
            .any(|answer| answer.bitmap.count_ones() >= u32::from(*largest))
    {
        failed.push(format!("no BlockAck names {largest} frames"));
    }
    match (&received.entries, stream.ppdu) {
        (None, StreamPpdu::Singles { .. }) => {}
        (Some((opened, closed)), StreamPpdu::Aggregates { window, .. }) => {
            let programmed = AgreementEntry {
                live: EntryIs::Live,
                tid: stream.category.tid(),
                window,
                current: stream.start,
                loaded: stream.start,
                bitmap: 0,
            };
            if *opened != programmed {
                failed.push(format!("receiver: the entry opened as {opened:?}"));
            }
            failed.extend(starts(stream.start, window, &sent.block_acks));
            if let Some(last) = sent.block_acks.last()
                && usize::from(tally.aggregates) == sent.block_acks.len()
                && from(last.start, closed.current) > lead(stream, tally.singles, last.start)
            {
                failed.push(format!(
                    "receiver: its window at {}, the last BlockAck's at {}",
                    closed.current, last.start
                ));
            }
        }
        (entries, _) => failed.push(format!("receiver: entries {entries:?}")),
    }
    failed
}

/// How far `sequence` is past `start`, the numbers' wrap followed.
fn from(start: u16, sequence: u16) -> u16 {
    sequence
        .wrapping_sub(start)
        .checked_rem(SEQUENCES)
        .unwrap_or(0)
}

/// How far the receiver's window may stand past the last BlockAck's `start`:
/// a frame that went alone, one of `singles`, is acknowledged without a
/// BlockAck and moves the window as any other, to the newest laid at most.
/// Without one the window stands where the last BlockAck starts.
fn lead(stream: &Stream, singles: u16, start: u16) -> u16 {
    if singles == 0 {
        return 0;
    }
    let StreamPpdu::Aggregates { window, .. } = stream.ppdu else {
        return 0;
    };
    let most = stream.frames.saturating_sub(window.into());
    most.saturating_sub(from(stream.start, start))
}

/// The first BlockAck whose window does not start where a full-state
/// recipient's does (IEEE Std 802.11-2020, 10.25.6.3): at the agreement's
/// `start` until a frame past the window's end came, then as far behind the
/// newest received as the `window` is wide. What came is what the BlockAcks
/// named so far, none of it newer than what was laid.
fn starts(start: u16, window: u8, seen: &[BlockAckSeen]) -> Option<String> {
    let from = |sequence| from(start, sequence);
    let mut newest = 0;
    for answer in seen {
        if let Some(bit) = answer.bitmap.checked_ilog2() {
            let bit = u16::try_from(bit).unwrap_or(u16::MAX);
            let named = answer.start.wrapping_add(bit);
            if from(named) > from(answer.newest) {
                return Some(format!(
                    "a BlockAck names a frame {} past {start}, the newest laid {}: {answer:?}",
                    from(named),
                    from(answer.newest)
                ));
            }
            newest = newest.max(from(named));
        }
        let expected = newest.saturating_add(1).saturating_sub(window.into());
        if from(answer.start) != expected {
            return Some(format!(
                "a BlockAck's window at {}, {expected} past {start} expected: {answer:?}",
                answer.start
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_radio_pair::{self as service, CycleSpans, StreamTally};

    const ROW: Row = Row {
        name: "row",
        stream: Stream {
            start: 4_000,
            ..stream(
                160,
                OF_100,
                aggregates(Spacing::NoRestriction, 7, Guard::Long, Width::Mhz20),
            )
        },
        largest: MOST,
    };

    /// Twenty aggregates of eight, every frame received: a recipient's
    /// window as the standard moves it.
    fn answers() -> Vec<BlockAckSeen> {
        (0..20_u16)
            .map(|chain| {
                let last = chain * 8 + 7;
                let start = last.saturating_sub(63);
                BlockAckSeen {
                    head: (4_000 + chain * 8) % SEQUENCES,
                    newest: (4_000 + last) % SEQUENCES,
                    members: 8,
                    start: (4_000 + start) % SEQUENCES,
                    bitmap: u64::MAX >> (63 - (last - start)),
                }
            })
            .collect()
    }

    fn sent() -> Streamed {
        Streamed {
            ended: StreamEnded::Sent,
            tally: StreamTally {
                laid: 160,
                aggregates: 20,
                largest: 8,
                acknowledged: 160,
                ..StreamTally::NONE
            },
            intake: CycleSpans::NONE,
            publication: CycleSpans::NONE,
            settlement: CycleSpans::NONE,
            block_acks: answers().into_iter().collect(),
        }
    }

    fn received() -> Received {
        let opened = AgreementEntry {
            live: EntryIs::Live,
            tid: 0,
            window: WINDOW,
            current: 4_000,
            loaded: 4_000,
            bitmap: 0,
        };
        Received {
            stream: StreamUnits {
                frames: 160,
                ..StreamUnits::default()
            },
            rts: 0,
            refused: 0,
            indications: 0,
            entries: Some((
                opened,
                AgreementEntry {
                    current: 0,
                    bitmap: u64::MAX,
                    ..opened
                },
            )),
        }
    }

    fn one(failed: &[String], reason: &str) {
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains(reason), "{failed:?}");
    }

    /// Two aggregates of eight that began behind the window, as the pair shows them.
    #[test]
    fn a_stream_behind_the_window_is_numbered_again_and_acknowledged_whole() {
        let row = Row {
            stream: Stream {
                frames: 16,
                ..ROW.stream
            },
            ..ROW
        };
        let answer = |head, newest, bitmap| BlockAckSeen {
            head,
            newest,
            members: 8,
            start: AHEAD,
            bitmap,
        };
        let sent = |first: BlockAckSeen, acknowledged| Streamed {
            tally: StreamTally {
                acknowledged,
                ..StreamTally::NONE
            },
            block_acks: [first, answer(1_000, 7, 0xFF), answer(1_008, 15, 0xFFFF)]
                .into_iter()
                .collect(),
            ..Streamed::of(StreamEnded::Sent)
        };
        assert_eq!(numbered_again(&row, &sent(answer(0, 7, 0), 16)), None);
        for wrong in [sent(answer(0, 7, 1), 16), sent(answer(0, 7, 0), 15)] {
            assert!(numbered_again(&row, &wrong).is_some());
        }
    }

    #[test]
    fn a_window_that_passes_the_last_number_is_followed() {
        let answers = answers();
        assert_eq!(answers[11].start, 4_032);
        assert_eq!(answers[19].start, 0);
        assert_eq!(starts(4_000, WINDOW, &answers), None);
        assert_eq!(verdict(&ROW, &sent(), &received()), Vec::<String>::new());
    }

    #[test]
    fn a_window_behind_what_was_named_or_ahead_of_what_was_sent_fails() {
        for start in [4_031, 4_041] {
            let mut sent = sent();
            sent.block_acks[12].start = start;
            one(&verdict(&ROW, &sent, &received()), "a BlockAck");
        }
    }

    /// The last frame, lost in its aggregate, went again alone: the
    /// receiver's window follows it past the last BlockAck's, and no further
    /// than the newest frame laid.
    #[test]
    fn a_frame_that_went_alone_moves_the_window_past_the_last_block_ack() {
        let mut sent = sent();
        if let Some(last) = sent.block_acks.last_mut() {
            last.start = 4_095;
            last.bitmap = u64::MAX;
        }
        let failed = |sent: &service::Streamed| verdict(&ROW, sent, &received());
        one(
            &failed(&sent),
            "its window at 0, the last BlockAck's at 4095",
        );
        sent.tally.singles = 1;
        assert_eq!(failed(&sent), Vec::<String>::new());
        let mut received = received();
        if let Some((_, closed)) = &mut received.entries {
            closed.current = 1;
        }
        one(&verdict(&ROW, &sent, &received), "its window at 1");
    }

    #[test]
    fn a_receiver_whose_entry_stands_elsewhere_fails() {
        let mut received = received();
        if let Some((_, closed)) = &mut received.entries {
            closed.current = 4_032;
        }
        one(&verdict(&ROW, &sent(), &received), "its window at 4032");
        if let Some((opened, closed)) = &mut received.entries {
            closed.current = 0;
            opened.loaded = 0;
        }
        one(&verdict(&ROW, &sent(), &received), "the entry opened");
    }

    #[test]
    fn a_frame_that_left_in_no_way_fails() {
        let mut sent = sent();
        sent.tally.acknowledged = 159;
        one(&verdict(&ROW, &sent, &received()), "160 MSDUs laid");
    }

    #[test]
    fn a_stream_mostly_lost_fails() {
        let mut sent = sent();
        sent.tally.acknowledged = 143;
        sent.tally.lost = 17;
        one(&verdict(&ROW, &sent, &received()), "143 of 160");
    }

    #[test]
    fn an_aggregate_longer_or_shorter_than_its_bound_fails() {
        for largest in [7, 9] {
            let mut sent = sent();
            sent.tally.largest = largest;
            one(&verdict(&ROW, &sent, &received()), "the longest aggregate");
        }
    }

    #[test]
    fn a_frame_the_receiver_did_not_give_whole_fails() {
        let changed: [fn(&mut StreamUnits); 3] = [
            |units| units.frames = 159,
            |units| units.mismatched = 1,
            |units| units.protected = 1,
        ];
        for change in changed {
            let mut received = received();
            change(&mut received.stream);
            one(&verdict(&ROW, &sent(), &received), "receiver: StreamUnits");
        }
    }

    #[test]
    fn a_protected_frame_given_fails() {
        let row = Row {
            stream: Stream {
                cipher: StreamCipher::Ccmp128,
                ..ROW.stream
            },
            ..ROW
        };
        one(
            &verdict(&row, &sent(), &received()),
            "receiver: StreamUnits",
        );
        let mut received = received();
        received.stream.frames = 0;
        assert_eq!(verdict(&row, &sent(), &received), Vec::<String>::new());
    }

    #[test]
    fn a_disturbed_stream_is_withdrawn_once_and_kept() {
        let row = Row {
            stream: Stream {
                disturb: Disturb::WithdrawAndKeep,
                ..ROW.stream
            },
            ..ROW
        };
        let mut sent = sent();
        sent.tally.acknowledged = 159;
        sent.tally.withdrawn = 1;
        let mut received = received();
        received.stream.retried = 1;
        one(&verdict(&row, &sent, &received), "no frame kept");
        sent.tally.kept = 1;
        assert_eq!(verdict(&row, &sent, &received), Vec::<String>::new());
        received.stream.retried = 0;
        one(&verdict(&row, &sent, &received), "receiver: StreamUnits");
    }

    /// An HE stream's row of colour 5 whose BSS protects every PPDU, and
    /// what its receiver tells: the HE-SIG-A1 written out.
    fn he_row() -> (Row, Received) {
        let row = Row {
            stream: Stream {
                bss: StreamBss {
                    color: 5,
                    threshold: RtsThreshold::Every,
                },
                ppdu: he_aggregates(
                    Spacing::NoRestriction,
                    HeAir {
                        guard: HeGuard::Ltf4xNs3200,
                        ..he(9)
                    },
                ),
                ..ROW.stream
            },
            ..ROW
        };
        let mut received = received();
        received.rts = 20;
        // MCS 9 in bits 6:3, colour 5 in 13:8, the 4x HE-LTF in 22:21.
        received.stream.air = Some(UnitAir {
            format: UnitFormat::HeSu,
            sig_a1: 0x0060_454f,
            sig_a2: 0,
        });
        (row, received)
    }

    #[test]
    fn an_he_stream_whose_frames_came_otherwise_fails() {
        let (row, received) = he_row();
        assert_eq!(verdict(&row, &sent(), &received), Vec::<String>::new());
        let changed: [fn(&mut UnitAir); 3] = [
            // Another colour, another MCS, another format.
            |air| air.sig_a1 = 0x0060_464f,
            |air| air.sig_a1 = 0x0060_4547,
            |air| air.format = UnitFormat::Ht,
        ];
        for change in changed {
            let (row, mut received) = he_row();
            received.stream.air.iter_mut().for_each(change);
            one(&verdict(&row, &sent(), &received), "frames came as");
        }
        let (row, mut received) = he_row();
        received.stream.otherwise = 1;
        one(&verdict(&row, &sent(), &received), "1 otherwise");
        received.stream.otherwise = 0;
        received.stream.air = None;
        one(&verdict(&row, &sent(), &received), "frames came as None");
    }

    #[test]
    fn a_protected_chain_without_its_rts_fails() {
        let (row, mut received) = he_row();
        received.rts = 19;
        one(&verdict(&row, &sent(), &received), "19 RTS");
    }

    #[test]
    fn an_aggregate_no_block_ack_names_whole_fails() {
        let mut sent = sent();
        for answer in &mut sent.block_acks {
            answer.bitmap &= 0x7f << answer.bitmap.ilog2().saturating_sub(6);
        }
        one(
            &verdict(&ROW, &sent, &received()),
            "no BlockAck names 8 frames",
        );
    }

    #[test]
    fn an_anomaly_and_a_failed_stream_fail() {
        let mut sent = sent();
        sent.tally.raised = 1;
        one(
            &verdict(&ROW, &sent, &received()),
            "1 anomalies of the sender",
        );
        sent.tally.raised = 0;
        sent.ended = StreamEnded::Failed(service::Failure {
            phase: 34,
            index: 1,
        });
        one(&verdict(&ROW, &sent, &received()), "sender: Failed");
    }
}
