//! The sender's streams through the data plane (tasks/712): singles and HT
//! aggregates under a Block Ack agreement the receiver's MAC holds, each
//! stream's ends counted by the sender, its frames by the receiver, and the
//! starts of the BlockAcks' windows held against the receiver's scoreboard.

use std::time::Duration;

use oer_hil_services_radio_pair::{
    Agreed, Agreement, AgreementEntry, BlockAckSeen, Category, Disturb, EntryIs, Guard, HtAir,
    Rate, Record, Spacing, Stream, StreamCipher, StreamEnded, StreamPpdu, StreamUnits, Streamed,
    Width, Window, Windowed,
};
use oer_tools_hil_harness::{Cx, Failure};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep, within};

/// The window of every agreement, the sender's and the receiver's.
const WINDOW: u8 = 64;
/// The most frames the sender's port aggregates: its buffers.
const MOST: u8 = 8;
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
struct Row {
    name: &'static str,
    stream: Stream,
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
        disturb: Disturb::Nothing,
    }
}

/// Aggregates for a recipient of `spacing` at MCS `mcs`.
const fn aggregates(spacing: Spacing, mcs: u8, guard: Guard, width: Width) -> StreamPpdu {
    StreamPpdu::Aggregates {
        window: WINDOW,
        spacing,
        rate: HtAir { mcs, guard, width },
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
                stream: disturbed(StreamPpdu::Singles { rate: Rate::Ofdm6M }),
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

/// MSDUs of one octet at 20 MHz: for a recipient without a minimum spacing
/// and for one of 16 us, at the slowest rate and at the fastest.
pub(crate) fn short(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, spacing, mcs, guard| Row {
        name,
        stream: stream(160, 1, aggregates(spacing, mcs, guard, Width::Mhz20)),
        largest: MOST,
    };
    rows(
        cx,
        "stream-short",
        &[
            row("mcs7-short-none", Spacing::NoRestriction, 7, Guard::Short),
            row("mcs0-long-16us", Spacing::Us16, 0, Guard::Long),
            row("mcs7-short-16us", Spacing::Us16, 7, Guard::Short),
        ],
    )
}

/// The same at 40 MHz's fastest rates, on boards built for it.
pub(crate) fn short_ht40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let row = |name, spacing, guard| Row {
        name,
        stream: stream(160, 1, aggregates(spacing, 7, guard, Width::Mhz40)),
        largest: MOST,
    };
    rows(
        cx,
        "stream-short-ht40",
        &[
            row("mcs7-short-none", Spacing::NoRestriction, Guard::Short),
            row("mcs7-long-16us", Spacing::Us16, Guard::Long),
            row("mcs7-short-16us", Spacing::Us16, Guard::Short),
        ],
    )
}

/// Full frames at MCS 3 in video, whose TXOP of 3 008 us holds six of them
/// with their answer (2 888 us of the PPDU of 9 262 octets, SIFS, the
/// BlockAck's 68 us at 6 Mb/s; a seventh would last 3 364 us), and in best
/// effort, which has no limit.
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

/// What the receiver told of a stream.
#[derive(serde::Serialize)]
struct Received {
    stream: StreamUnits,
    indications: u32,
    /// Its entry after the agreement's opening and before its removal;
    /// `None` for a stream of singles.
    entries: Option<(AgreementEntry, AgreementEntry)>,
}

/// Every row on one boot of both boards, each kept as a record; the case
/// fails with every row's reasons.
fn rows(cx: &mut Cx<'_>, case: &str, rows: &[Row]) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let station = fresh_receiver(cx, sender)?;
    target(cx, station)?;
    let mut failed = Vec::new();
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
    }
    stop_receiver(cx)?;
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(failed.join("; ")))
    }
}

/// `stream` sent through a window of the receiver, under an agreement when
/// it aggregates. The window opens first: outside one nothing takes the
/// receiver's units, and a stream fills its buffers.
fn run(cx: &mut Cx<'_>, stream: &Stream) -> Result<(Streamed, Received), Failure> {
    let opened = match stream.ppdu {
        StreamPpdu::Singles { .. } => None,
        StreamPpdu::Aggregates { window, .. } => Some(agreement(
            cx,
            Agreement::Open {
                tid: stream.category.tid(),
                start: stream.start,
                window,
            },
        )?),
    };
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
        Some(opened) => Some((opened, agreement(cx, Agreement::Close)?)),
    };
    Ok((
        sent,
        Received {
            stream,
            indications: counts.indications,
            entries,
        },
    ))
}

/// The receiver's entry, as `request` answers it.
fn agreement(cx: &mut Cx<'_>, request: Agreement) -> Result<AgreementEntry, Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        Agreed::Entry(entry) => Ok(entry),
        other @ Agreed::Refused(_) => Err(Failure::Fail(format!("receiver: agreement: {other:?}"))),
    }
}

/// A row's verdict: every MSDU laid left the book in one of its ways, no
/// anomaly on either side and no end but an answer or its timeout; nine
/// tenths acknowledged; the aggregates as long as the row says; every
/// acknowledged open frame given by the receiver, octet by octet, and no
/// protected one: the receiver holds no key; and each BlockAck's window where the receiver's scoreboard has it.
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
                && closed.current != last.start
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

/// The first BlockAck whose window does not start where a full-state
/// recipient's does (IEEE Std 802.11-2020, 10.25.6.3): at the agreement's
/// `start` until a frame past the window's end came, then as far behind the
/// newest received as the `window` is wide. What came is what the BlockAcks
/// named so far, none of it newer than what was laid.
fn starts(start: u16, window: u8, seen: &[BlockAckSeen]) -> Option<String> {
    let from = |sequence: u16| {
        sequence
            .wrapping_sub(start)
            .checked_rem(SEQUENCES)
            .unwrap_or(0)
    };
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
